"""Exercise the two shipped binaries, real TLS, and incremental MCP streaming."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

ALICE = "a" * 40
BOB = "b" * 40


@contextlib.contextmanager
def running(command, env):
    with tempfile.TemporaryFile() as diagnostics:
        with subprocess.Popen(command, env=env, stderr=diagnostics) as process:
            try:
                yield process
            except Exception:
                diagnostics.seek(0)
                print(diagnostics.read().decode())
                raise
            finally:
                if process.poll() is None:
                    process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def reserve_ports(count):
    with contextlib.ExitStack() as stack:
        sockets = [stack.enter_context(socket.socket()) for _ in range(count)]
        for endpoint in sockets:
            endpoint.bind(("127.0.0.1", 0))
        return [endpoint.getsockname()[1] for endpoint in sockets]


def wait_for_listener(process, port):
    deadline = time.monotonic() + 5
    while process.poll() is None and time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                return
        except OSError:
            time.sleep(0.03)
    raise AssertionError(f"listener {port} unavailable")


class Upstream(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.headers["Authorization"] == "Bearer upstream-token"
        size = int(self.headers["Content-Length"])
        request = json.loads(self.rfile.read(size))
        assert request["method"] == "initialize"
        body = json.dumps({"id": request["id"], "path": self.path}).encode()
        self.send_response(200)
        self.send_header("Mcp-Session-Id", "session")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        assert self.headers["Mcp-Session-Id"] == "session"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        event = b"data: ready\n\n"
        self.wfile.write(f"{len(event):x}\r\n".encode() + event + b"\r\n")
        self.wfile.flush()
        assert self.server.first_event.wait(3), "the proxy buffered the event"
        self.wfile.write(b"0\r\n\r\n")


def verify_mount(port, mount, payload_size=0, upstream_path="/upstream", authorize=True):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
    try:
        body = json.dumps({"method": "initialize", "id": 1, "payload": "x" * payload_size})
        headers = {"Authorization": "Bearer upstream-token"} if authorize else {}
        connection.request("POST", f"{mount}?a=%2F", body, headers)
        with connection.getresponse() as response:
            assert response.status == 200, response.status
            assert response.headers["Mcp-Session-Id"] == "session"
            assert json.load(response) == {"id": 1, "path": f"{upstream_path}?a=%2F"}
    finally:
        connection.close()


def verify_stdio(port, started, unused):
    assert not started.exists()
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
    headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}

    def post(method, request_id=None):
        request = {"jsonrpc": "2.0", "method": method}
        if request_id is not None:
            request["id"] = request_id
        connection.request("POST", "/mcp/stdio", json.dumps(request), headers)
        return connection.getresponse()

    try:
        connection.request("GET", "/codex/unused")
        with connection.getresponse() as response:
            assert response.status == 404
        with post("tools/list", 1) as response:
            assert response.status == 400
        assert not started.exists()
        with post("initialize", 2) as response:
            assert response.status == 200, response.status
            headers["Mcp-Session-Id"] = response.headers["Mcp-Session-Id"]
            assert json.load(response)["result"]["serverInfo"]["name"] == "notes"
        assert started.exists()
        with post("notifications/initialized") as response:
            assert response.status == 202
        with post("tools/list", "list") as response:
            assert json.load(response)["result"]["tools"][0]["name"] == "read_note"
        events = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
        try:
            events.request("GET", "/mcp/stdio", headers={
                "Accept": "text/event-stream",
                "Mcp-Session-Id": headers["Mcp-Session-Id"],
            })
            with events.getresponse() as stream:
                assert stream.status == 200
                with post("tools/call", 3) as response:
                    assert json.load(response)["result"]["content"][0]["text"] == "stdio note"
                assert b"notifications/message" in stream.readline()
        finally:
            events.close()
        connection.request("DELETE", "/mcp/stdio", headers=headers)
        with connection.getresponse() as response:
            assert response.status == 204
        with post("tools/list", 4) as response:
            assert response.status == 404
        pid = int(started.read_text())
        deadline = time.monotonic() + 3
        while True:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                break
            assert time.monotonic() < deadline, "stdio process survived session deletion"
            time.sleep(0.02)
        assert not unused.exists()
    finally:
        connection.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", type=Path, required=True)
    args = parser.parse_args()
    client = args.bin_dir.resolve() / "ssmcp"
    daemon = args.bin_dir.resolve() / "ssmcpd"
    temporary = Path(".ssmcp/tmp")
    temporary.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=temporary) as name, http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), Upstream
    ) as upstream:
        scratch = Path(name)
        upstream.first_event = threading.Event()
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        cert, key = scratch / "cert.pem", scratch / "key.pem"
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", key, "-out", cert,
        ], check=True, capture_output=True)
        tls_port, alice_port, bob_port = reserve_ports(3)
        server = scratch / "server.toml"
        server.write_text(f"""
[server]
listen = "127.0.0.1:{tls_port}"
cert = "cert.pem"
key = "key.pem"
[users.alice]
port = {alice_port}
token_env = "ALICE_TOKEN"
[users.bob]
port = {bob_port}
token_env = "BOB_TOKEN"
""")
        config = scratch / "client.toml"
        ca_file = json.dumps(cert.name)
        started = scratch / "stdio-started"
        unused = scratch / "unused-started"
        program = scratch / "stdio-server.py"
        program.write_text('''
import json
import os
from pathlib import Path
import sys

Path(sys.argv[1]).write_text(str(os.getpid()))
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    if request["method"] == "initialize":
        result = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "notes", "version": "1"}, "capabilities": {"tools": {}}}
    elif request["method"] == "tools/list":
        result = {"tools": [{"name": "read_note", "inputSchema": {"type": "object"}}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "reading"}}), flush=True)
        result = {"content": [{"type": "text", "text": "stdio note"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
''')
        (scratch / "codex.toml").write_text(f"""
[mcp_servers.codex]
url = "http://localhost:{upstream.server_port}/codex"
bearer_token_env_var = "MCP_UPSTREAM_TOKEN"
[mcp_servers.shared]
url = "http://localhost:{upstream.server_port}/overridden"
[mcp_servers.stdio]
command = {json.dumps(sys.executable)}
args = [{json.dumps(program.name)}, {json.dumps(started.name)}]
[mcp_servers.unused]
command = {json.dumps(sys.executable)}
args = [{json.dumps(program.name)}, {json.dumps(unused.name)}]
""")
        (scratch / ".mcp.json").write_text(json.dumps({"mcpServers": {
            "shared": {
                "type": "http",
                "url": "${UPSTREAM_HTTP:-http://127.0.0.1:%d}/claude" % upstream.server_port,
                "headers": {"Authorization": "Bearer ${MCP_UPSTREAM_TOKEN}"},
            },
        }}))
        config.write_text(f"""
[[imports]]
path = "codex.toml"
prefix = "/codex"
[[imports]]
path = ".mcp.json"
prefix = "/cc"
[resources."/local/notes"]
url = "http://127.0.0.1:{upstream.server_port}/upstream"
[resources."/local/bob-notes"]
url = "http://127.0.0.1:{upstream.server_port}/bob-notes"
[mounts]
"/notes" = "/local/notes"
"/mcp/codex" = "/codex/codex"
"/mcp/shared" = "/cc/shared"
"/mcp/stdio" = "/codex/stdio"
[hosts."alice@localhost"]
alias = "dev"
port = {alice_port}
server_port = {tls_port}
token_env = "ALICE_TOKEN"
ca_file = {ca_file}
[hosts."bob@localhost"]
port = {bob_port}
server_port = {tls_port}
token_env = "BOB_TOKEN"
ca_file = {ca_file}
[hosts."bob@localhost".mounts]
"/search" = "/local/notes"
"/notes" = "/local/bob-notes"
""")
        env = dict(os.environ, ALICE_TOKEN=ALICE, BOB_TOKEN=BOB,
                   MCP_UPSTREAM_TOKEN="upstream-token", PATH="")
        env.pop("UPSTREAM_HTTP", None)
        def denied(args, settings, message):
            report = subprocess.run(
                [client, *args], env=settings,
                timeout=5, capture_output=True, text=True,
            )
            assert report.returncode != 0 and message in report.stderr, report.stderr

        denied([], env, "<user@host | alias>")
        denied(["-F", config], env, "<user@host | alias>")
        legacy = scratch / "legacy.toml"
        legacy.write_text(config.read_text() + "\n[local]\nport = 8080\n")
        denied(["-F", legacy, "dev"], env, "unknown field")
        inline = scratch / "inline.toml"
        inline.write_text(config.read_text().replace(
            '"/notes" = "/local/notes"',
            f'"/notes" = "http://127.0.0.1:{upstream.server_port}/upstream"',
        ))
        denied(["-F", inline, "dev"], env, "must reference a resource path")

        missing_daemon = scratch / "client-only"
        missing_daemon.mkdir()
        shutil.copy2(client, missing_daemon / "ssmcp")
        rejected = subprocess.run(
            [missing_daemon / "ssmcp", "-F", config, "dev"],
            env=env, timeout=5, capture_output=True, text=True,
        )
        assert rejected.returncode != 0 and "cannot start local ssmcpd" in rejected.stderr
        denied(["-F", config, "dev"], env, "Connection refused")

        with running([daemon, "-F", server], env) as process:
            wait_for_listener(process, tls_port)

            denied(["-F", config, "dev"], dict(env, ALICE_TOKEN=BOB), "HTTP 401")
            untrusted = scratch / "untrusted.toml"
            untrusted.write_text(config.read_text().replace(f"ca_file = {ca_file}\n", ""))
            denied(["-F", untrusted, "dev"], env, "certificate")
            wrong_name = scratch / "wrong-name.toml"
            wrong_name.write_text(config.read_text().replace("alice@localhost", "alice@127.0.0.1"))
            denied(["-F", wrong_name, "dev"], env, "certificate")

            with running([client, "-F", config, "dev"], env) as publisher:
                with ThreadPoolExecutor(max_workers=6) as requests:
                    calls = [
                        requests.submit(verify_mount, alice_port, "/notes", 64 * 1024)
                        for _ in range(6)
                    ]
                    for call in calls:
                        call.result()
                verify_mount(alice_port, "/mcp/codex", upstream_path="/codex", authorize=False)
                verify_mount(alice_port, "/mcp/shared", upstream_path="/claude", authorize=False)
                verify_stdio(alice_port, started, unused)
                denied(["-F", config, "alice@localhost"], env, "HTTP 409")
                with running([client, "-F", config, "bob@localhost"], env):
                    verify_mount(bob_port, "/search")
                    verify_mount(bob_port, "/notes", upstream_path="/bob-notes")
                    verify_mount(alice_port, "/notes")
                    wrong = http.client.HTTPConnection("127.0.0.1", alice_port, timeout=7)
                    wrong.request("GET", "/search")
                    with wrong.getresponse() as response:
                        assert response.status == 404
                    wrong.close()

                    stream = http.client.HTTPConnection("127.0.0.1", alice_port, timeout=7)
                    stream.request("GET", "/notes", headers={"Mcp-Session-Id": "session"})
                    with stream.getresponse() as response:
                        assert response.status == 200
                        assert response.read(len(b"data: ready\n\n")) == b"data: ready\n\n"
                        upstream.first_event.set()
                        assert response.read() == b""
                    stream.close()
                publisher.kill()
                publisher.wait(timeout=5)
            offline = http.client.HTTPConnection("127.0.0.1", alice_port, timeout=7)
            offline.request("GET", "/notes")
            with offline.getresponse() as response:
                assert response.status == 503
            offline.close()
            with running([client, "-F", config, "alice@localhost"], env):
                verify_mount(alice_port, "/notes")
        upstream.shutdown()
        thread.join()
    print("PASS explicit resource mounts, Codex/Claude Code imports, lazy stdio, TLS, and streaming")


if __name__ == "__main__":
    main()
