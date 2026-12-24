#!/usr/bin/env python3
"""Verify one file tree through offline FUSE, publisher FUSE, and a remote shell.

All files, credentials, listeners, and mounts belong to this temporary fixture.
The remote mount uses a consumer-scoped token, never a publisher credential.
Its loopback HTTP relay forwards unchanged requests to the real TLS receiver;
only the fixture relay trusts the temporary test certificate.
"""
import argparse
import contextlib
import errno
import http.client
import http.server
import json
import multiprocessing
import os
from pathlib import Path
import runpy
import shutil
import signal
import ssl
import stat
import subprocess
import sys
import tempfile
import threading
import time


MAX_WRITE = 256 * 1024


def fixture():
    for line in sys.stdin:
        message = json.loads(line)
        if "id" not in message:
            continue
        method, params = message["method"], message.get("params", {})
        retire = False
        if method == "initialize":
            result = {"protocolVersion": "2025-11-25", "serverInfo": {"name": "mcpfs-fixture", "version": "2"}, "capabilities": {"tools": {}, "resources": {}}}
        elif method == "tools/list":
            result = {"tools": [{"name": name, "description": name, "inputSchema": {"type": "object", "properties": {"message": {"type": "string"}}}} for name in ["echo", "slow", "fail", "retire", "pid"]]}
        elif method == "resources/list":
            # An omitted size exercises streaming files, like /proc files.
            result = {"resources": [{"uri": "test://hello", "name": "hello", "mimeType": "text/plain"}]}
        elif method == "resources/templates/list":
            result = {"resourceTemplates": []}
        elif method == "resources/read":
            result = {"contents": [{"uri": params["uri"], "mimeType": "text/plain", "text": "hello mcpfs\n"}]}
        elif method == "ping":
            result = {}
        elif method == "tools/call":
            name = params["name"]
            if name == "slow":
                time.sleep(6)
            retire = name == "retire"
            text = str(os.getpid()) if name == "pid" else params.get("arguments", {}).get("message", name)
            result = {"content": [{"type": "text", "text": text}]}
            if name == "fail":
                result["isError"] = True
        else:
            print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "unsupported method"}}), flush=True)
            continue
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
        if retire:
            return


def wait_for(predicate, description, process, seconds=25):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        if process.poll() is not None:
            raise AssertionError(f"process exited while waiting for {description}")
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for {description}")


def atomic_text(path, text):
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(text)
    os.replace(temporary, path)


def stop_mount(process, directory):
    process.send_signal(signal.SIGTERM)
    process.wait(timeout=15)
    assert process.returncode == 0, process.returncode
    assert not os.path.ismount(directory), f"mount remained at {directory}"


def invoke(directory, name, *args, success=True):
    if not args:
        args = ("{}",)
    result = subprocess.run([directory / "fixture" / name, *args], text=True, capture_output=True, timeout=25)
    assert (result.returncode == 0) == success, (name, result.returncode, result.stdout, result.stderr)
    return result.stdout


def verify_tree(directory, files, program):
    entries = set(os.listdir(directory / "fixture"))
    assert {"echo", "slow", "fail", "retire", "pid", "hello"} <= entries, entries
    assert not {"tools", "resources", "skills"} & entries, entries
    assert (directory / "fixture/hello").read_text() == "hello mcpfs\n"
    assert (directory / "team/tools/hello").read_text() == "hello mcpfs\n"
    assert not (directory / "team%3Atools").exists()
    schema = json.loads(os.getxattr(directory / "fixture/echo", "user.mcp.input_schema"))
    assert schema["properties"]["message"]["type"] == "string", schema
    assert "message" in invoke(directory, "echo", "--help")
    assert invoke(directory, "echo", "--message", "file execution").strip() == "file execution"
    assert stat.S_IMODE((directory / "fixture/echo").stat().st_mode) & 0o100
    assert (directory / "files/nested/SKILL.md").read_text() == "ordinary file in an ordinary directory\n"
    assert (directory / "program").read_bytes() == program.read_bytes()
    native = subprocess.run([directory / "program"], text=True, capture_output=True, timeout=10)
    assert native.returncode == 0 and native.stdout == "native local execution\n", native
    binary = subprocess.run([directory / "native-true"], capture_output=True, timeout=10)
    assert binary.returncode == 0, binary.stderr
    assert (directory / "files/large.bin").read_bytes() == (files / "large.bin").read_bytes()

    # Directory x controls traversal independently of the executable files inside.
    assert stat.S_IMODE((directory / "blocked").stat().st_mode) & 0o100 == 0
    try:
        subprocess.run([directory / "blocked/echo", "{}"], capture_output=True, timeout=10)
    except PermissionError:
        pass
    else:
        raise AssertionError("a directory without x permitted execution below it")


def verify_writes(directory, files):
    payload = bytes(range(256)) * 257 + b"\0binary\xff"
    target = directory / "files/roundtrip.bin"
    with target.open("wb") as stream:
        stream.write(payload)
        stream.flush()
        os.fsync(stream.fileno())
        os.fsync(stream.fileno())
    assert (files / "roundtrip.bin").read_bytes() == payload
    assert target.read_bytes() == payload
    with target.open("ab") as stream:
        stream.write(b"-append-once")
        stream.flush()
        os.fsync(stream.fileno())
        os.fsync(stream.fileno())
    assert (files / "roundtrip.bin").read_bytes() == payload + b"-append-once"
    with target.open("r+b") as stream:
        stream.seek(2)
        stream.write(b"PATCH")
        stream.flush()
        os.fsync(stream.fileno())
    assert (files / "roundtrip.bin").read_bytes() == payload[:2] + b"PATCH" + payload[7:] + b"-append-once"

    # Truncation of an existing file must reset the writable buffer, not only
    # its backing file. Otherwise a shorter replacement restores the old tail.
    with target.open("wb") as stream:
        assert (files / "roundtrip.bin").read_bytes() == b""
        stream.write(b"short")
        stream.flush()
        os.fsync(stream.fileno())
        os.fsync(stream.fileno())
    assert (files / "roundtrip.bin").read_bytes() == b"short"
    assert target.read_bytes() == b"short"

    try:
        (directory / "read-only.txt").write_bytes(b"must not replace")
    except OSError as error:
        assert error.errno in (errno.EACCES, errno.EPERM, errno.EROFS), error
    else:
        raise AssertionError("a file without w was writable")
    assert (files / "note.txt").read_text() == "native file\n"

    # The shell's atomic write limit is also enforced by FUSE. The failed
    # buffered update must be visible to its caller, including on close.
    try:
        with (directory / "files/oversized.bin").open("wb", buffering=0) as stream:
            stream.write(b"x" * (MAX_WRITE + 1))
            os.fsync(stream.fileno())
    except OSError as error:
        assert error.errno == errno.EFBIG, error
    else:
        raise AssertionError("an oversized FUSE write silently succeeded")


@contextlib.contextmanager
def tls_relay(connection):
    """Test-only certificate-aware relay; no credentials are added or replaced."""
    class Relay(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def forward(self):
            length = int(self.headers.get("Content-Length", "0"))
            body = self.rfile.read(length) if length else None
            headers = {name: value for name, value in self.headers.items()
                       if name.lower() not in {"host", "connection", "content-length", "transfer-encoding"}}
            with contextlib.closing(connection()) as upstream:
                upstream.request(self.command, self.path, body, headers)
                with upstream.getresponse() as response:
                    payload = response.read()
                    self.send_response(response.status)
                    for name, value in response.getheaders():
                        if name.lower() not in {"connection", "content-length", "transfer-encoding", "server", "date"}:
                            self.send_header(name, value)
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    if payload:
                        self.wfile.write(payload)

        do_POST = do_GET = do_DELETE = forward

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Relay)
    server.daemon_threads = True
    # execve must read the executable through FUSE, which calls this relay.
    # Keep it outside the spawning Python process: posix_spawn/vfork can hold
    # that process's interpreter while the kernel waits for the FUSE read.
    process = multiprocessing.get_context("fork").Process(target=server.serve_forever, daemon=True)
    process.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}/mcp"
    finally:
        process.terminate()
        process.join(timeout=5)
        if process.is_alive():
            process.kill()
            process.join(timeout=5)
        server.server_close()


def verify(client, daemon, root):
    shared = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
    base = runpy.run_path(str(Path(__file__).with_name("file-transfer.py")))
    env = base["isolated_environment"](root)
    files = root / "files"
    (files / "nested").mkdir(parents=True)
    (files / "note.txt").write_text("native file\n")
    (files / "nested/SKILL.md").write_text("ordinary file in an ordinary directory\n")
    (files / "large.bin").write_bytes(bytes(range(256)) * 2049)
    program = root / "native-program"
    program.write_text("#!/bin/sh\nprintf 'native local execution\\n'\n")
    program.chmod(0o700)
    native_binary = shutil.which("true", path=env["PATH"])
    assert native_binary is not None

    def mount_config():
        return f'''
[resources."/local/fixture"]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(Path(__file__).resolve()))}, "--fixture"]
[mounts]
"/fixture" = {{ source = "resource:/local/fixture", mode = "0555" }}
"/team/tools" = "resource:/local/fixture"
"/blocked" = {{ source = "resource:/local/fixture", mode = "0400" }}
"/files" = {json.dumps(str(files))}
"/program" = {json.dumps(str(program))}
"/native-true" = {json.dumps(native_binary)}
"/read-only.txt" = {{ source = {json.dumps(str(files / "note.txt"))}, mode = "0400" }}
'''

    # No receiver, login, OAuth state, host, or background publisher is involved.
    offline_config = root / "offline.toml"
    offline_config.write_text(mount_config())
    offline_mount = root / "offline mount"
    with shared["running"]([client, "-F", offline_config, "mount", offline_mount], env) as (offline, _):
        wait_for(lambda: os.path.ismount(offline_mount), "offline FUSE mount", offline)
        verify_tree(offline_mount, files, program)
        verify_writes(offline_mount, files)
        local = subprocess.run([client, "-F", offline_config, "shell", 'exec /fixture/echo {"message":"offline shell"}'], env=env, text=True, capture_output=True, timeout=20)
        assert local.returncode == 0, local.stderr
        assert json.loads(local.stdout)["content"][0]["text"] == "offline shell", local.stdout
        listing = subprocess.run([client, "-F", offline_config, "shell", "ls /"], env=env, text=True, capture_output=True, timeout=20)
        assert listing.returncode == 0, listing.stderr
        entries = json.loads(listing.stdout)["entries"]
        assert all(entry["kind"] in {"file", "directory"} and len(entry["mode"]) == 4 for entry in entries), entries
        assert all("resourceType" not in entry and "endpoint" not in entry for entry in entries), entries
        assert not (Path(env["XDG_STATE_HOME"]) / "ssmcp/oauth").exists()
        stop_mount(offline, offline_mount)

    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                    "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert],
                   check=True, capture_output=True)
    port, = shared["reserve_ports"](1)
    origin = f"https://localhost:{port}"
    tls = ssl.create_default_context(cafile=cert)
    secret = "mcpfs-loopback-" + os.urandom(16).hex()
    for subject in ("1", "2"):
        shared["seed_publisher"](Path(env["XDG_STATE_HOME"]), secret, subject, origin, "github-" + subject, cert)
    consumer = shared["oauth_fixture"](secret, "1", "mcp", origin + "/mcp")
    publishing = shared["oauth_fixture"](secret, "1", "publish", origin + "/tunnel/github-1")
    assert consumer != publishing
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten="127.0.0.1:{port}"\ncert={json.dumps(str(cert))}\nkey={json.dumps(str(key))}\n'
                      f'token_key_env="SSMCP_TOKEN_KEY"\npublic_url={json.dumps(origin)}\n')
    config = root / "publisher.toml"
    mount = root / "mcp mount"

    def configure(directory, target=None):
        local = "" if directory is None else f'[mcpfs]\ndirectory = {json.dumps(directory)}\n'
        if directory is not None and target is not None:
            local += f'target = {json.dumps(target)}\n'
        background = 'targets = ["tester", "alternate"]' if target else 'target = "tester"'
        hosts = f'''
[hosts."github-1@localhost"]
alias = "tester"
server_port = {port}
ca_file = {json.dumps(str(cert))}
[hosts."github-1@localhost".mounts]
"/primary" = {json.dumps(str(program))}
[hosts."github-2@localhost"]
alias = "alternate"
server_port = {port}
ca_file = {json.dumps(str(cert))}
[hosts."github-2@localhost".mounts]
"/secondary" = {json.dumps(str(program))}
'''
        atomic_text(config, 'publisher_name = "mcpfs-device"\n' + local + f'\n[background]\n{background}\n' + mount_config() + hosts)

    def connect():
        return http.client.HTTPSConnection("localhost", port, timeout=20, context=tls)

    def remote_echo(message):
        with contextlib.closing(shared["Meta"](connect, consumer)) as meta:
            result = meta.shell("exec /fixture/echo " + json.dumps({"message": message}))
            assert result["content"][0]["text"] == message, result

    configure(mount.name)
    with shared["running"]([daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret)) as (receiver, _):
        shared["wait_for_listener"](receiver, port)
        with shared["running"]([client, "-F", config, "--background"], env) as (publisher, diagnostics):
            wait_for(lambda: os.path.ismount(mount), "publisher FUSE mount", publisher)
            verify_tree(mount, files, program)
            verify_writes(mount, files)
            assert invoke(mount, "slow", "--message", "long call").strip() == "long call"
            assert "fail" in invoke(mount, "fail", success=False)
            remote_echo("remote channel")
            with contextlib.closing(shared["Meta"](connect, consumer)) as meta:
                tools = meta.request("tools/list")[2]["result"]["tools"]
                assert [tool["name"] for tool in tools] == ["shell", "receive_file", "wait_event"], tools
            child_token = shared["oauth_fixture"](secret, "1", "mcp", origin + "/mcp/fixture")
            with contextlib.closing(connect()) as connection:
                connection.request("POST", "/mcp/fixture", json.dumps({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2025-11-25"}}), {
                    "Authorization": "Bearer " + child_token, "Content-Type": "application/json", "Accept": "application/json, text/event-stream",
                })
                with connection.getresponse() as response:
                    body = response.read()
                    assert response.status == 404, (response.status, body)

            old_pid = int(invoke(mount, "pid").strip())
            invoke(mount, "retire")
            wait_for(lambda: not Path(f"/proc/{old_pid}").exists(), "stdio session exit", publisher)

            def recovered():
                try:
                    return "echo" in os.listdir(mount / "fixture")
                except OSError:
                    return False
            # Only repeat a directory read. A tool execution is never replayed.
            wait_for(recovered, "retired provider rediscovery", publisher)
            assert invoke(mount, "echo", "--message", "session recovered").strip() == "session recovered"
            assert int(invoke(mount, "pid").strip()) != old_pid

            with tls_relay(connect) as endpoint:
                remote_env = dict(env, SSMCP_TEST_CONSUMER=consumer)
                remote_mount = root / "remote original tree"
                with shared["running"]([client, "mount", remote_mount, "--remote", endpoint, "--token-env", "SSMCP_TEST_CONSUMER"], remote_env) as (remote, _):
                    wait_for(lambda: os.path.ismount(remote_mount), "remote FUSE mount", remote)
                    verify_tree(remote_mount, files, program)
                    verify_writes(remote_mount, files)
                    assert invoke(remote_mount, "echo", "--message", "remote mounted execution").strip() == "remote mounted execution"
                    remote_echo("parallel online shell")
                    result = subprocess.run([client, "shell", "--remote", endpoint, "--token-env", "SSMCP_TEST_CONSUMER", 'exec /fixture/echo {"message":"remote CLI"}'], env=remote_env, text=True, capture_output=True, timeout=25)
                    assert result.returncode == 0, result.stderr
                    assert json.loads(result.stdout)["content"][0]["text"] == "remote CLI", result.stdout
                    stop_mount(remote, remote_mount)

                denied = subprocess.run([client, "shell", "--remote", endpoint, "--token-env", "SSMCP_TEST_CONSUMER", "ls /"], env=dict(env, SSMCP_TEST_CONSUMER=publishing), text=True, capture_output=True, timeout=20)
                assert denied.returncode != 0, "publish credential was accepted as a consumer credential"
                assert publishing not in denied.stdout + denied.stderr
                missing = subprocess.run([client, "mount", remote_mount, "--remote", endpoint, "--token-env", "SSMCP_MISSING_TOKEN"], env=env, text=True, capture_output=True, timeout=20)
                assert missing.returncode != 0 and not os.path.ismount(remote_mount)

            moved = root / "moved"
            configure(moved.name)
            wait_for(lambda: not os.path.ismount(mount) and os.path.ismount(moved), "directory reload", publisher)
            assert invoke(moved, "echo", "--message", "remounted").strip() == "remounted"
            configure(None)
            wait_for(lambda: not os.path.ismount(moved), "disabled mount", publisher)
            remote_echo("remote survives")
            occupied = root / "occupied"
            occupied.mkdir()
            sentinel = occupied / "keep.txt"
            sentinel.write_text("keep")
            configure(occupied.name)

            def rejected():
                diagnostics.seek(0)
                return b"mount directory must be empty" in diagnostics.read()
            wait_for(rejected, "occupied directory rejection", publisher)
            assert not os.path.ismount(occupied) and sentinel.read_text() == "keep"
            configure(mount.name)
            wait_for(lambda: os.path.ismount(mount), "reenabled mount", publisher)
            stop_mount(publisher, mount)

        configure(mount.name, target="tester")
        with shared["running"]([client, "-F", config, "--background"], env) as (publisher, _):
            def selected(present, absent):
                try:
                    entries = set(os.listdir(mount)) if os.path.ismount(mount) else set()
                    return present in entries and absent not in entries
                except OSError:
                    return False

            for index, (target, present, absent) in enumerate((
                ("tester", "primary", "secondary"),
                ("alternate", "secondary", "primary"),
                ("tester", "primary", "secondary"),
            )):
                if index:
                    configure(mount.name, target=target)
                wait_for(lambda: selected(present, absent), f"{target} target handoff", publisher, seconds=35)
                message = f"local {target} selection {index}"
                assert invoke(mount, "echo", "--message", message).strip() == message
                remote_echo(f"remote with {target} selected")
            stop_mount(publisher, mount)

    print(json.dumps({"checks": [
        "offline FUSE and offline shell without login or receiver",
        "same paths through local FUSE, TLS shell, remote FUSE and remote CLI",
        "one directory with executable tools and resource files; no category subtrees",
        "native bytes, ordinary skill directory, nested paths and large ranged reads",
        "schema xattrs, typed flags, six-second execution and failure status",
        "atomic binary replace/create, append once, fsync and explicit size-limit errors",
        "file w and directory x enforced separately",
        "consumer token accepted; publisher token and missing token rejected",
        "stdio rediscovery without replaying execution",
        "reload, disable, occupied-directory preservation, target handoff and exit cleanup",
    ]}, indent=2))


def main():
    if sys.argv[1:] == ["--fixture"]:
        fixture()
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    directory = parser.parse_args().bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="mcpfs-test-", dir=scratch) as root:
        verify(directory / "ssmcp", directory / "ssmcpd", Path(root).resolve())


if __name__ == "__main__":
    main()
