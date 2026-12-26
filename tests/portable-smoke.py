"""Run native publisher, receiver, and MCP checks on Linux, macOS, and Windows."""

import argparse
import hashlib
import shutil
import tarfile
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import platform
import re
import runpy
import ssl
import socket
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parent.parent
FIXTURE = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
Meta = FIXTURE["Meta"]


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))


def verify_cli(client, scratch):
    config_home = scratch / "cli-config"
    malformed = config_home / "ssmcp/config.toml"
    missing = scratch / "missing.toml"
    write(malformed, "[broken\n")
    env = dict(os.environ, XDG_CONFIG_HOME=str(config_home))
    version = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]

    def run(arguments, **options):
        return subprocess.run(
            [client, *arguments], env=env, capture_output=True, text=True, encoding="utf-8",
            timeout=5, **options,
        )

    for prefix in ([], ["-F", missing], ["-F", malformed]):
        for flag in ("-h", "--help", "-V", "--version"):
            result = run([*prefix, flag])
            assert result.returncode == 0 and not result.stderr, result
            if flag in ("-h", "--help"):
                assert result.stdout.startswith("Usage: ssmcp "), result.stdout
            else:
                assert result.stdout == f"ssmcp {version}\n", result.stdout

    for command in ("setup", "--interactive"):
        result = run(["-F", malformed, command, "--help"])
        assert result.returncode == 0 and "--lang en|zh-CN" in result.stdout
        result = run(["-F", missing, command, "--lang", "en"], stdin=subprocess.DEVNULL)
        assert result.returncode != 0 and not missing.exists()

    invalid = [
        ["--set"], ["--set", "missing-value", "--check-config"],
        ["-F", "-", "--config-toml", "", "--check-config"],
        ["--set", "/abc/~3=bad", "--check-config"],
        ["--set", "publisher_name=\"unfinished", "--check-config"],
        [], ["-F"], ["-F", missing], ["--unknown"],
        ["--background", "--unknown"], ["dev", "extra"],
        ["-F", missing, "--unknown"], ["-F", malformed, "--unknown"],
    ]
    if sys.platform.startswith("linux"):
        invalid.extend([
            ["config"], ["config", "unknown"], ["config", "read", "--unknown"],
            ["--system-background", "--unknown"],
            ["-F", missing, "--system-background"],
        ])
        for flag in ("-h", "--help"):
            result = run(["config", flag])
            assert result.returncode == 0 and not result.stderr, result
            assert result.stdout.startswith("Usage: ssmcp config "), result.stdout
        result = run(["config", "read"])
        assert result.returncode == 0 and not result.stderr, result
        assert json.loads(result.stdout) == "[broken\n"

    for arguments in invalid:
        result = run(arguments)
        assert result.returncode == 2 and not result.stdout, result
        assert result.stderr.startswith("Usage: ssmcp "), result.stderr

    for config in (missing, malformed):
        result = run(["-F", config, "dev"])
        assert result.returncode == 1 and not result.stdout, result
        assert str(config) in result.stderr, result.stderr

    if sys.platform.startswith("linux"):
        result = run(["config", "save"], input="{\n")
        assert result.returncode == 1 and not result.stdout and result.stderr, result

    # A complete memory source must not consult the broken default, files
    # next to the process, or a companion environment in the current directory.
    runtime = scratch / "launch"
    write(runtime / "ssmcp.env", "invalid environment\n")
    write(runtime / "a.txt", "first")
    write(runtime / "b=2.txt", "replacement")
    text = '[mounts]\n"/note" = "a.txt"\n'
    for flags, data in ((["-F", "-"], text), (["--config-toml", text], None)):
        result = run([*flags, "--set", "/mounts/~1note=b=2.txt", "shell", "read /note"],
                     cwd=runtime, input=data)
        assert result.returncode == 0 and json.loads(result.stdout)["text"] == "replacement", result
        result = run([*flags, "--check-config"], cwd=runtime, input=data)
        assert result.returncode == 0 and "Configuration valid" in result.stdout, result
        invalid = 'publisher_name = ["private-marker"]'
        result = run([*flags, "--check-config"] if data else ["--config-toml", invalid, "--check-config"],
                     cwd=runtime, input=invalid if data else None)
        assert result.returncode == 1 and "private-marker" not in result.stderr, result
        assert "line 1" in result.stderr, result
    result = run(["-F", "-", "--set", "publisher_name=desk", "--check-config"],
                 input='private-marker = [')
    assert result.returncode == 1 and "private-marker" not in result.stderr, result
    result = run(["-F", "-", "--check-config"], input="[" + " " * (1024 * 1024))
    assert result.returncode == 1 and "1 MiB" in result.stderr, result
    write(runtime / "config.d/10-test.toml", "[broken")
    result = run(["--config-toml", text, "--check-config"], cwd=runtime)
    assert result.returncode == 0, result

    # Override an inline table in a fragment and a field in the main file.
    main = scratch / "local.toml"
    fragment = scratch / "local.d/20-paths.toml"
    write(main, 'publisher_name = "original"\n')
    write(fragment, '[mounts]\n"/note" = { source = "launch/a.txt", mode = "0400" }\n')
    originals = [main.read_bytes(), fragment.read_bytes()]
    result = run(["--set", "/publisher_name=default", "-F", main,
                  "--set", "publisher_name=light", "--set", "/mounts/~1note/source=launch/b=2.txt",
                  "--set", "/hosts/alice@server/server_port=8443", "shell", "read /note"])
    assert result.returncode == 0 and json.loads(result.stdout)["text"] == "replacement", result
    result = run(["-F", main, "shell", "read /note"])
    assert result.returncode == 0 and json.loads(result.stdout)["text"] == "first", result
    result = run(["-F", main, "--set", "publisher_name=default", "--check-config"])
    assert result.returncode == 1 and "publisher_name" in result.stderr, result
    result = run(["-F", main, "--set", "publisher_name=light", "config", "set",
                  "publisher_name", '"persistent"'])
    assert result.returncode != 0, result
    assert originals == [main.read_bytes(), fragment.read_bytes()]
    assert malformed.read_text() == "[broken\n"
    print("PASS stdin, inline TOML and temporary overrides preserve original files")


def verify_live_update(programs, scratch, env):
    """Patch actual executable images with a valid trailing marker; only transport is mocked."""
    fixture = scratch / "update-fixture"
    fixture.mkdir()
    curl = fixture / "curl"
    curl.write_text("""#!/bin/sh
asset=archive
while [ "$#" -gt 0 ]; do
    case "$1" in
        */SHA256SUMS) asset=SHA256SUMS ;;
        --output) shift; output=$1 ;;
    esac
    shift
done
cp "$UPDATE_FIXTURE/$asset" "$output"
""")
    curl.chmod(0o755)
    fixture_env = dict(env, PATH=str(fixture) + os.pathsep + os.environ["PATH"],
                       UPDATE_FIXTURE=str(fixture))
    import platform
    arch = {"x86_64": "x86_64", "amd64": "x86_64",
            "aarch64": "aarch64", "arm64": "aarch64"}[platform.machine().lower()]
    target = arch + ("-apple-darwin" if sys.platform == "darwin" else "-unknown-linux-gnu")
    before = {program: program.read_bytes() for program in programs}
    for program in programs:
        candidate = fixture / program.name
        candidate.write_bytes(before[program] + b"SSMCP_TEST_UPDATE")
        candidate.chmod(0o755)
    archive = fixture / "archive"
    with tarfile.open(archive, "w:gz") as tar:
        for program in programs:
            tar.add(fixture / program.name, arcname=program.name)
    checksum = fixture / "SHA256SUMS"
    good = hashlib.sha256(archive.read_bytes()).hexdigest() + f"  ssmcp-{target}.tar.gz\n"
    checksum.write_text(good)
    for program in programs:
        backup = program.with_name("." + program.name + "-previous")
        def run(*args, check=True):
            result = subprocess.run([program, "update", *args], env=fixture_env,
                                    capture_output=True, text=True, timeout=60)
            if check and result.returncode != 0:
                raise AssertionError(
                    f"{program.name} update {' '.join(args)} failed (rc={result.returncode}, "
                    f"archive={archive.stat().st_size} bytes):\n"
                    f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
                )
            return result
        run("--check")
        assert program.read_bytes() == before[program] and not backup.exists()
        checksum.write_text("0" * 64 + f"  ssmcp-{target}.tar.gz\n")
        assert run(check=False).returncode != 0
        assert program.read_bytes() == before[program] and not backup.exists()
        checksum.write_text(good)
        run()
        assert program.read_bytes() == (fixture / program.name).read_bytes()
        assert backup.read_bytes() == before[program]
        run()
        assert backup.read_bytes() == before[program]
        run("--rollback")
        assert program.read_bytes() == before[program]
        assert not list(program.parent.glob("." + program.name + "-update-*"))
    print("PASS verified check, checksum rejection, live executable replacement, no-op and offline rollback for both programs")


def verify_shell_scripts(connect, token, shell):
    script = """for word in one two; do
    if [ "$word" = two ]; then printf '%s' "$word"; fi
done | tr a-z A-Z"""
    for path in ("/sh", "/_users/me/default/sh"):
        result = shell.structured(f"exec {path} -- {script}")
        assert result == {"stdout": "TWO", "stderr": "", "exitCode": 0}, result

    status, _, response = shell.request("tools/call", {
        "name": "shell",
        "arguments": {"interpreter": "/sh", "command": "printf 'a | b' && printf err >&2; exit 7"},
    })
    assert status == 200 and response["result"]["isError"], response
    assert response["result"]["structuredContent"] == {"stdout": "a | b", "stderr": "err", "exitCode": 7}

    piped = shell.structured("read /note | exec /sh -- tr a-z A-Z")
    assert piped["stdout"] == "NATIVE NOTE\n" and piped["exitCode"] == 0, piped
    qualified = shell.structured("read /_users/me/default/note | exec /_users/me/default/sh -- tr a-z A-Z")
    assert qualified == piped, qualified
    assert shell.structured("ls /_users/me | exec /sh -- grep -c default")["stdout"] == "1\n"
    assert shell.structured("ls / | exec /sh -- grep -c _users")["stdout"] == "1\n"
    fallback = shell.shell("stat /missing || read /note")
    assert not fallback.get("isError") and fallback["structuredContent"]["stdout"] == "native note\n", fallback

    before = shell.structured("pwd")
    assert shell.structured("cd /files && read note.txt")["stdout"] == "native note\n"
    assert shell.structured("pwd") == before
    # A simple filter may stop reading before the entire producer buffer is written.
    source = "exec /sh " + json.dumps({"args": ["-c", "printf '%0196608d' 1"]})
    assert shell.structured(source + " | exec /sh -- head -c 1")["stdout"] == "0"
    with contextlib.closing(Meta(connect, token)) as other:
        saved = other.structured("cd /_users/me/default/files")["context"]
        failed = shell.shell(f"resume {saved} stat missing && read note.txt")
        assert failed["isError"] and failed["structuredContent"]["exitCode"] != 0, failed
        context = other.structured("cd /files")["context"]
    with contextlib.closing(Meta(connect, token, "/mcp/files")) as confined:
        assert confined.shell("read note.txt | exec /sh -- cat")["isError"]
        assert confined.shell("read note.txt | exec /_users/me/default/sh -- cat")["isError"]
    resumed = shell.structured(f"resume {context} exec /sh -- cat note.txt")
    assert resumed["stdout"] == "native note\n" and resumed["exitCode"] == 0, resumed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    suffix = ".exe" if os.name == "nt" else ""
    client = args.bin_dir.resolve() / ("ssmcp" + suffix)
    daemon = args.bin_dir.resolve() / ("ssmcpd" + suffix)
    expected = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    for program in (client, daemon):
        reported = subprocess.check_output([program, "--version"], text=True, timeout=10).strip()
        assert reported == f"{program.stem} {expected}", f"stale executable: {program}: {reported}"
        print(reported, flush=True)
        subprocess.run([program, "--help"], check=True, timeout=10, capture_output=True)

    temporary = Path(".ssmcp/tmp")
    temporary.mkdir(parents=True, exist_ok=True)
    with contextlib.ExitStack() as stack:
        scratch = Path(stack.enter_context(tempfile.TemporaryDirectory(
            prefix="native smoke ", dir=temporary,
        ))).resolve()
        verify_cli(client, scratch)
        if sys.platform.startswith("linux") or os.name == "nt":
            isolated = scratch / "update installation"
            isolated.mkdir()
            client, daemon = [Path(shutil.copy2(program, isolated / program.name))
                              for program in (client, daemon)]
        home = scratch / "home with spaces"
        folder = home / "work files"
        write(folder / "note.txt", "native note\n")
        write(home / "skills/demo/SKILL.md", "# Native skill\n")
        write(home / "skills/demo/notes.txt", "skill detail\n")

        upstream = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FIXTURE["Upstream"])
        stack.callback(upstream.server_close)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        stack.callback(upstream.shutdown)

        cert, key = scratch / "cert.pem", scratch / "key.pem"
        certificate_config = scratch / "openssl.cnf"
        write(certificate_config, """
[req]
prompt = no
distinguished_name = dn
x509_extensions = server
[dn]
CN = localhost
[server]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:localhost
""")
        subprocess.run(["openssl", "version"], check=True, timeout=10)
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
            "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-sha256",
            "-config", certificate_config,
            "-keyout", key, "-out", cert,
        ], check=True, capture_output=True, timeout=20)
        port, = FIXTURE["reserve_ports"](1)
        origin = f"https://localhost:{port}"
        secret = os.urandom(32).hex()
        tls = ssl.create_default_context(cafile=cert)

        def connect():
            connection = http.client.HTTPSConnection("localhost", port, timeout=10, context=tls)
            return FIXTURE["oauth_fixture_connection"](connection, secret, origin)

        server = scratch / "server.toml"
        write(server, f"""
[server]
listen = "127.0.0.1:{port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
public_url = "{origin}"
""")
        stdio = home / "stdio server.py"
        write(stdio, '''
import json
import os
import sys

calls = 0
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "native-fixture", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
    else:
        assert method == "tools/call"
        calls += 1
        result = {"content": [{"type": "text", "text": request["params"]["arguments"]["text"]}],
                  "structuredContent": {"pid": os.getpid(), "calls": calls,
                                        "environment": os.environ["SSMCP_NATIVE_VALUE"]}}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
''')
        config = home / ".config/ssmcp/config.toml"
        write(config.with_name("demo-hello.txt"), "Hello from SSMCP\n")
        write(config.parent / "demo-shared/note.txt", "A shared note\n")
        contents = (ROOT / "examples/quickstart.toml").read_text(encoding="utf-8")
        assert 'publisher_name = "${HOSTNAME}"' in contents
        # The original fixture deliberately exercises the legacy unnamed
        # route and automatic additional publishers; the hostname is exercised
        # separately below with a real named tunnel.
        contents = contents.replace('publisher_name = "${HOSTNAME}"\n', '', 1)
        if sys.platform.startswith("linux"):
            contents += f'\n"/sh" = {{ source = {json.dumps(str(Path("/bin/sh").resolve()))}, mode = "0500" }}\n'
        contents += f"""
"/http" = "resource:/local/http"
"/stdio" = "resource:/local/stdio"
"/cli" = {json.dumps(str(Path(sys.executable).resolve()))}
"/note" = "~/work files/note.txt"
"/files" = "~/work files"
"/demo-skill" = "~/skills/demo"
"/skills" = "~/skills"

[background]
target = "native"
[hosts."github-1@localhost"]
alias = "native"
server_port = {port}
ca_file = {json.dumps(str(cert))}
[resources."/local/http"]
url = "http://127.0.0.1:{upstream.server_port}/meta-http"
headers = {{ Authorization = "Bearer upstream-token" }}
[resources."/local/stdio"]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(stdio))}]
env = {{ SSMCP_NATIVE_VALUE = "${{NATIVE_VALUE}}" }}
"""
        write(config, contents)
        write(config.with_name("ssmcp.env"), "NATIVE_VALUE='companion environment'\n")
        env = dict(os.environ, PYTHONIOENCODING="utf-8", PYTHONUTF8="1")
        for name in ("XDG_CONFIG_HOME", "XDG_STATE_HOME", "SSMCP_ENV_LOADED",
                     "SSMCP_TOKEN_KEY", "NATIVE_VALUE"):
            env.pop(name, None)
        if os.name == "nt":
            env.pop("HOME", None)
            env["USERPROFILE"] = str(home)
            state = home / "AppData/Local"
        else:
            env["HOME"] = str(home)
            state = home / ".local/state"
        FIXTURE["seed_publisher"](state, secret, "1", origin, "github-1", cert)

        receiver, _ = stack.enter_context(FIXTURE["running"](
            [daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret),
        ))
        FIXTURE["wait_for_listener"](receiver, port)
        publisher, diagnostics = stack.enter_context(FIXTURE["running"](
            [client, "--background"], env,
        ))
        token = "fixture-oauth:1"
        FIXTURE["wait_for_publisher"](connect, publisher, token)
        literal = "native spaces 中文 ;$HOME &|"
        echo = "exec echo " + json.dumps({"text": literal})
        with contextlib.closing(Meta(connect, token)) as root:
            entries = {entry["name"] for entry in root.structured("ls")["entries"]}
            assert {"http", "stdio", "cli", "note", "files", "demo-skill", "skills", "demo", "empty"} <= entries
            assert root.structured("read /demo/hello.txt")["text"] == "Hello from SSMCP\n"
            assert root.structured("read /demo/shared/note.txt")["text"] == "A shared note\n"
            assert root.structured("ls /empty")["entries"] == []
            assert root.shell('write {"path":"/demo/hello.txt","text":"denied"}')["isError"]
            assert root.shell('create {"path":"/demo/shared/denied.txt","text":"denied"}')["isError"]
            root.structured("cd /http")
            assert root.shell(echo)["content"][0]["text"] == literal
            context = root.structured("cd /stdio")["context"]
            first = root.shell(echo)
            assert first["content"][0]["text"] == literal
            assert first["structuredContent"]["environment"] == "companion environment"
            assert first["structuredContent"]["calls"] == 1

        with contextlib.closing(Meta(connect, token)) as resumed:
            second = resumed.structured(f"resume {context} {echo}")
            assert second["pid"] == first["structuredContent"]["pid"] and second["calls"] == 2
            diagnostics.seek(0)
            previous = diagnostics.read().count(b"reloaded mounts from")
            write(config, contents + "\n# Native reload check.\n")
            deadline = time.monotonic() + 8
            while True:
                diagnostics.seek(0)
                if diagnostics.read().count(b"reloaded mounts from") > previous:
                    break
                assert publisher.poll() is None and time.monotonic() < deadline
                time.sleep(0.05)
            third = resumed.structured(f"resume {context} {echo}")
            assert third["pid"] == second["pid"] and third["calls"] == 3

            if sys.platform.startswith("linux"):
                verify_live_update((client, daemon), scratch, env)
                after = resumed.structured(f"resume {context} {echo}")
                assert after["pid"] == third["pid"] and after["calls"] == 4
                assert publisher.poll() is None and receiver.poll() is None

            if os.name == "nt":
                for program in (client, daemon):
                    before = program.read_bytes()
                    backup = program.with_name("." + program.stem + "-previous.exe")
                    backup.write_bytes(before + b"SSMCP_TEST_UPDATE")
                    subprocess.run([program, "update", "--rollback"], env=env,
                                   check=True, capture_output=True, timeout=30)
                    assert program.read_bytes() == backup.read_bytes()
                after = resumed.structured(f"resume {context} {echo}")
                assert after["pid"] == third["pid"] and after["calls"] == 4
                assert publisher.poll() is None and receiver.poll() is None
                print("PASS offline Windows executable replacement while the publisher and receiver remain active")

            native = resumed.structured("stat /cli")
            if sys.platform.startswith("linux"):
                verify_shell_scripts(connect, token, resumed)
                script = "import json,sys; print(json.dumps(sys.argv[1:])); sys.stderr.write('native stderr\\n')"
                arguments = {"args": ["-c", script, literal, ""]}
                result = resumed.shell(f"exec /cli {json.dumps(arguments)}")["structuredContent"]
                assert json.loads(result["stdout"]) == [literal, ""]
                assert result["stderr"].replace("\r\n", "\n") == "native stderr\n"
                assert result["exitCode"] == 0
                failed = resumed.shell("exec /cli " + json.dumps({"args": ["-c", "raise SystemExit(7)"]}))
                assert failed["isError"] and failed["structuredContent"]["exitCode"] == 7
            else:
                assert int(native["mode"], 8) & 0o111 == 0
                assert resumed.shell("exec /cli {}")["isError"]

            assert resumed.structured("read /note")["text"] == "native note\n"
            assert {entry["name"] for entry in resumed.structured("ls /files")["entries"]} == {"note.txt"}
            for verb, parameters, status in (
                ("create", {"path": "/files/新 文件.txt", "text": "first"}, "created"),
                ("edit", {"path": "/files/新 文件.txt", "old_text": "first", "new_text": "second"}, "edited"),
                ("write", {"path": "/files/新 文件.txt", "text": "final"}, "written"),
            ):
                assert resumed.structured(verb + " " + json.dumps(parameters))["status"] == status
            assert (folder / "新 文件.txt").read_text(encoding="utf-8") == "final"
            receipt = resumed.structured("append " + json.dumps({"path": "/files/新 文件.txt", "text": "你好🙂"}))
            assert receipt["status"] == "appended" and receipt["bytes_written"] == 10
            page = resumed.structured("read " + json.dumps({"path": "/files/新 文件.txt", "offset": 5, "limit": 4}))
            assert page["text"] == "你" and page["next_offset"] == 8 and not page["eof"]
            page = resumed.structured("read " + json.dumps({"path": "/files/新 文件.txt", "offset": 8, "limit": 16}))
            assert page["text"] == "好🙂" and page["next_offset"] == 15 and page["eof"]
            assert resumed.shell("read /files/../cert.pem")["isError"]
            assert resumed.structured("read /demo-skill/SKILL.md")["text"] == "# Native skill\n"
            assert resumed.structured("read /skills/demo/notes.txt")["text"] == "skill detail\n"
            assert publisher.poll() is None and receiver.poll() is None

        with FIXTURE["running"]([client, "-F", config, "native"], env) as (explicit, _):
            endpoint = FIXTURE["automatic_endpoint"](connect, explicit, token)
            with contextlib.closing(Meta(connect, token, endpoint)) as demo:
                assert demo.structured("read /demo/hello.txt")["text"] == "Hello from SSMCP\n"

        # Publish full TOML without consulting the saved config or inheriting
        # its mounts. Use both the foreground and configured background paths.
        direct = f"""
[background]
target = "native"
[hosts."github-1@localhost"]
alias = "native"
server_port = {port}
ca_file = "cert.pem"
[mounts]
"/sample" = "launch/a.txt"
"""
        for name, flags in (("from-pipe", ["-F", "-"]), ("from-text", ["--config-toml", direct])):
            args = [client, *flags, "--set", "publisher_name=" + name,
                    "--background" if name == "from-pipe" else "native"]
            with subprocess.Popen(args, env=env, stdin=subprocess.PIPE, cwd=scratch) as launched:
                try:
                    if name == "from-pipe":
                        launched.stdin.write(direct.encode())
                    launched.stdin.close()
                    endpoint = "/mcp/_users/me/" + name
                    FIXTURE["wait_for_publisher"](connect, launched, token, endpoint)
                    with contextlib.closing(Meta(connect, token)) as device:
                        assert device.structured(f"read /_users/me/{name}/sample")["text"] == "first"
                        assert device.shell(f"stat /_users/me/{name}/demo")["isError"]
                finally:
                    if launched.poll() is None:
                        launched.terminate()
                    try:
                        launched.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        launched.kill()
        # The portable placeholder never becomes a literal route or takes the
        # value from an untrusted process environment. Explicit names above
        # remain independent; the same config publishes consistently on restart.
        portable = 'publisher_name = "${HOSTNAME}"\n' + direct.replace('ca_file = "cert.pem"', 'ca_file = ' + json.dumps(str(cert))).replace('"launch/a.txt"', json.dumps(str(scratch / 'launch/a.txt')))
        portable_env = dict(env, HOSTNAME="untrusted-environment-marker")
        reported = None
        for _ in range(2):
            with FIXTURE["running"]([client, "--config-toml", portable, "native"], portable_env) as (local, diagnostics):
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    assert local.poll() is None
                    with contextlib.closing(Meta(connect, token)) as catalog:
                        names = {entry["name"] for entry in catalog.structured("ls /_users/me")["entries"]}
                        candidates = {n for n in names if n.lower() == socket.gethostname().lower() or re.fullmatch(r"device-[0-9a-f]{32}", n)}
                        if len(candidates) == 1:
                            name = candidates.pop()
                            assert name != "untrusted-environment-marker"
                            if reported is not None:
                                assert name == reported
                            reported = name
                            assert catalog.structured(f"read /_users/me/{name}/sample")["text"] == "first"
                            break
                    time.sleep(0.1)
                else:
                    raise AssertionError("hostname publisher did not connect")
        assert config.read_bytes() == (contents + "\n# Native reload check.\n").encode()

    print(json.dumps({
        "platform": sys.platform, "architecture": platform.machine(), "status": "passed",
        "checks": ["versions", "help", "quickstart config", "explicit config", "default config",
                   "default credentials", "companion env", "stdin", "inline TOML", "temporary overrides",
                   "TLS", "HTTP MCP", "stdio MCP", "CLI argv and exit status", "file operations",
                   "home paths", "skill collection", "context resume", "mount reload"],
    }))


if __name__ == "__main__":
    main()
