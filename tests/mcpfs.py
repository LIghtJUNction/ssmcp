#!/usr/bin/env python3
"""Verify native FUSE mounts alongside an isolated real TLS receiver."""
import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import runpy
import socket
import ssl
import subprocess
import sys
import tempfile
import time


def fixture():
    for line in sys.stdin:
        message = json.loads(line)
        if "id" not in message:
            continue
        method, params = message["method"], message.get("params", {})
        retire = False
        if method == "initialize":
            result = {"protocolVersion": "2025-11-25", "serverInfo": {"name": "mcpfs-fixture", "version": "1"}, "capabilities": {"tools": {}, "resources": {}}}
        elif method == "tools/list":
            result = {"tools": [{"name": name, "description": name, "inputSchema": {"type": "object", "properties": {"message": {"type": "string"}}}} for name in ["echo", "slow", "fail", "retire", "pid"]]}
        elif method == "resources/list":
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


def wait_for(predicate, description, process, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        if process.poll() is not None:
            raise AssertionError(f"publisher exited while waiting for {description}")
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for {description}")


def verify(client, daemon, root):
    shared = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
    trust = runpy.run_path(str(Path(__file__).with_name("server-trust.py")))
    ca, ca_key = root / "ca.pem", root / "ca.key"
    trust["openssl"]("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj", "/CN=SSMCP mcpfs test", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", ca_key, "-out", ca)
    host = socket.gethostname().split(".", 1)[0].lower() + ".local"
    cert, key = trust["certificate"](root, "receiver", ca, ca_key, dns=host)
    port, = shared["reserve_ports"](1)
    tls = ssl.create_default_context(cafile=ca)
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten = "127.0.0.1:{port}"\ncert = "{cert.name}"\nkey = "{key.name}"\n[lan]\naccounts_dir = "accounts"\n')
    env = dict(os.environ, XDG_STATE_HOME=str(root / "state"))
    env.pop("SSMCP_TOKEN_KEY", None)
    tokens = {}
    for account in ("tester", "alternate"):
        tokens[account] = subprocess.run([daemon, "-F", server, "accounts", "add", account], env=env, text=True, capture_output=True, check=True).stdout.strip()
        token_file = root / f"{account}.token"
        token_file.write_text(tokens[account] + "\n")
        token_file.chmod(0o600)
    token = tokens["tester"]
    subprocess.run([client, "trust", "add", f"{host}:{port}", trust["public_key"](cert)], env=env, text=True, capture_output=True, check=True)
    config = root / "publisher.toml"
    mount = root / "mcp mount"

    def configure(directory, target=None):
        local = "" if directory is None else f'[mcpfs]\ndirectory = {json.dumps(directory)}\n'
        background = f'target = "tester@{host}"'
        extra_hosts = ""
        if target is not None:
            if directory is not None:
                local += f'target = "{target}@{host}"\n'
            background = f'targets = ["tester@{host}", "alternate@{host}"]'
            extra_hosts = f'''
[hosts."tester@{host}".mounts]
"/primary" = "!/bin/bash"
[hosts."alternate@{host}"]
server_port = {port}
ca_file = {json.dumps(str(ca))}
lan_token_file = "alternate.token"
tunnel_connect = {{ address = "127.0.0.1:{port}" }}
[hosts."alternate@{host}".mounts]
"/secondary" = "!/bin/bash"
'''
        config.write_text(local + f'''
[background]
{background}
[resources."/local/fixture"]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(Path(__file__).resolve()))}, "--fixture"]
[mounts]
"/fixture" = "resource:/local/fixture"
"/blocked" = {{ resource = "resource:/local/fixture", read_only = true }}
"/bash" = "!bash"
[hosts."tester@{host}"]
server_port = {port}
ca_file = {json.dumps(str(ca))}
lan_token_file = "tester.token"
tunnel_connect = {{ address = "127.0.0.1:{port}" }}
''' + extra_hosts)

    def connect():
        connection = http.client.HTTPSConnection(host, port, timeout=10, context=tls)
        connection._create_connection = lambda address, timeout, source_address: socket.create_connection(("127.0.0.1", address[1]), timeout, source_address)
        return connection

    session = None
    def remote(method, params=None):
        nonlocal session
        headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json", "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-11-25"}
        if session:
            headers["Mcp-Session-Id"] = session
        message = {"jsonrpc": "2.0", "id": 1, "method": method}
        if params is not None:
            message["params"] = params
        with contextlib.closing(connect()) as connection:
            connection.request("POST", "/mcp/fixture", json.dumps(message), headers)
            response = connection.getresponse()
            session = response.getheader("Mcp-Session-Id") or session
            payload = response.read()
            assert response.status == 200, (response.status, payload)
            return json.loads(payload)

    def remote_echo(message):
        nonlocal session
        for attempt in range(3):
            session = None
            try:
                remote("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "mcpfs-e2e", "version": "1"}, "capabilities": {}})
                result = remote("tools/call", {"name": "echo", "arguments": {"message": message}})
            except AssertionError as error:
                # Reload may retire a session between initialize and tools/call.
                if attempt == 2 or not error.args or not isinstance(error.args[0], tuple) or error.args[0][0] != 404:
                    raise
                time.sleep(0.05)
                continue
            assert result["result"]["content"][0]["text"] == message, result
            return

    def invoke(directory, name, *args, success=True):
        if not args:
            args = ("{}",)
        result = subprocess.run([directory / "fixture/tools" / name, *args], text=True, capture_output=True, timeout=20)
        assert (result.returncode == 0) == success, (name, result.returncode, result.stdout, result.stderr)
        return result.stdout

    configure(mount.name)
    with shared["running"]([daemon, "-F", server], env) as (receiver, _):
        shared["wait_for_listener"](receiver, port)
        with shared["running"]([client, "-F", config, "--background"], env) as (publisher, diagnostics):
            wait_for(lambda: os.path.ismount(mount), "initial FUSE mount", publisher)
            assert (mount / "fixture/resources/test/hello").read_text() == "hello mcpfs\n"
            assert "message" in invoke(mount, "echo", "--help")
            assert invoke(mount, "echo", "--message", "local channel").strip() == "local channel"
            assert invoke(mount, "slow", "--message", "long call").strip() == "long call"
            assert "fail" in invoke(mount, "fail", success=False)
            readonly = subprocess.run([mount / "blocked/tools/echo", "--message", "blocked"], text=True, capture_output=True, timeout=10)
            assert readonly.returncode != 0 and "read-only" in readonly.stdout, readonly
            remote("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "mcpfs-e2e", "version": "1"}, "capabilities": {}})
            assert remote("tools/call", {"name": "echo", "arguments": {"message": "remote channel"}})["result"]["content"][0]["text"] == "remote channel"
            old_pid = int(invoke(mount, "pid").strip())
            invoke(mount, "retire")
            wait_for(lambda: not Path(f"/proc/{old_pid}").exists(), "stdio session exit", publisher)
            assert invoke(mount, "echo", "--message", "session recovered").strip() == "session recovered"
            assert int(invoke(mount, "pid").strip()) != old_pid
            moved = root / "moved"
            configure(moved.name)
            wait_for(lambda: not os.path.ismount(mount) and os.path.ismount(moved), "directory reload", publisher)
            assert invoke(moved, "echo", "--message", "remounted").strip() == "remounted"
            configure(None)
            wait_for(lambda: not os.path.ismount(moved), "disabled mount", publisher)
            assert remote("tools/call", {"name": "echo", "arguments": {"message": "remote survives"}})["result"]["content"][0]["text"] == "remote survives"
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
            publisher.terminate()
            publisher.wait(timeout=10)
            assert publisher.returncode == 0, publisher.returncode
            assert not os.path.ismount(mount), "FUSE mount remained after publisher exit"
        configure(mount.name, target="tester")
        with shared["running"]([client, "-F", config, "--background"], env) as (publisher, _):
            def selected(present, absent):
                try:
                    entries = set(os.listdir(mount)) if os.path.ismount(mount) else set()
                    return present in entries and absent not in entries
                except OSError:
                    return False

            # Both directions cover either watcher observing the new target first.
            for index, (target, present, absent) in enumerate((
                ("tester", "primary", "secondary"),
                ("alternate", "secondary", "primary"),
                ("tester", "primary", "secondary"),
            )):
                if index:
                    configure(mount.name, target=target)
                    remote_echo(f"remote while switching to {target}")
                wait_for(lambda: selected(present, absent), f"{target} target handoff", publisher, seconds=30)
                message = f"local {target} selection {index}"
                assert invoke(mount, "echo", "--message", message).strip() == message
                remote_echo(f"remote with {target} selected")
            publisher.terminate()
            publisher.wait(timeout=10)
            assert publisher.returncode == 0, publisher.returncode
            assert not os.path.ismount(mount), "FUSE mount remained after multi-target publisher exit"
    print("Verified FUSE resources, tools, tool help, 6-second calls, tool errors, read-only permissions, parallel TLS forwarding, expired-session recovery, directory reload, disable, nonempty-directory preservation, tester/alternate target handoff and exit cleanup")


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
