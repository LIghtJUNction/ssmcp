"""Exercise the two shipped binaries, real TLS, and incremental MCP streaming."""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import contextlib
import hmac
import http.client
import http.server
import json
import os
import re
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlsplit


@contextlib.contextmanager
def running(command, env):
    with tempfile.TemporaryFile() as diagnostics:
        with subprocess.Popen(command, env=env, stderr=diagnostics) as process:
            try:
                yield process, diagnostics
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


def wait_for_control(process, path):
    deadline = time.monotonic() + 5
    while process.poll() is None and time.monotonic() < deadline:
        with socket.socket(socket.AF_UNIX) as stream:
            try:
                stream.connect(str(path))
                return
            except OSError:
                time.sleep(0.03)
    raise AssertionError("local publishing daemon unavailable")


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


def wait_for_publisher(connect, process, token):
    deadline = time.monotonic() + 5
    while process.poll() is None and time.monotonic() < deadline:
        with contextlib.closing(connect()) as connection:
            connection.request("GET", "/mcp/unknown", headers={"Authorization": f"Bearer {token}"})
            with connection.getresponse() as response:
                if response.status == 404:
                    return
                assert response.status == 503, response.status
        time.sleep(0.03)
    raise AssertionError("publisher unavailable")


def verify_mount(connect, token, mount, payload_size=0, upstream_path="/upstream"):
    connection = connect()
    try:
        body = json.dumps({"method": "initialize", "id": 1, "payload": "x" * payload_size})
        headers = {"Authorization": f"Bearer {token}"}
        connection.request("POST", f"{mount}?a=%2F", body, headers)
        with connection.getresponse() as response:
            assert response.status == 200, response.status
            assert response.headers["Mcp-Session-Id"] == "session"
            assert json.load(response) == {"id": 1, "path": f"{upstream_path}?a=%2F"}
    finally:
        connection.close()


def verify_stdio(connect, token, started, unused):
    assert not started.exists()
    connection = connect()
    headers = {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }

    def post(method, request_id=None):
        request = {"jsonrpc": "2.0", "method": method}
        if request_id is not None:
            request["id"] = request_id
        connection.request("POST", "/mcp/stdio", json.dumps(request), headers)
        return connection.getresponse()

    try:
        connection.request("GET", "/mcp/codex/unused", headers=headers)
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
        events = connect()
        try:
            events.request("GET", "/mcp/stdio", headers={
                "Accept": "text/event-stream",
                "Authorization": f"Bearer {token}",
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
        tls_port, = reserve_ports(1)
        tls = ssl.create_default_context(cafile=cert)

        def connect():
            return http.client.HTTPSConnection("localhost", tls_port, timeout=7, context=tls)

        server = scratch / "server.toml"
        server.write_text(f"""
[server]
listen = "127.0.0.1:{tls_port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
[oauth.github]
client_id = "test-client-id"
client_secret_env = "SSMCP_GITHUB_CLIENT_SECRET"
redirect_uri = "https://localhost:{tls_port}/oauth/github/callback"
allowed_user_ids = [123456]
""")
        config = scratch / "client.toml"
        ca_file = json.dumps(cert.name)
        started = scratch / "stdio-started"
        unused = scratch / "unused-started"
        program = scratch / "stdio-server.py"
        program.write_text('''
import json
import os
import re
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
headers = {{ Authorization = "Bearer upstream-token" }}
[resources."/local/bob-notes"]
url = "http://127.0.0.1:{upstream.server_port}/bob-notes"
headers = {{ Authorization = "Bearer upstream-token" }}
[mounts]
"/" = "resource:/local/notes"
"/notes" = "resource:/local/notes"
"/codex" = "resource:/codex/codex"
"/shared" = "resource:/cc/shared"
"/stdio" = "resource:/codex/stdio"
[hosts."alice@localhost"]
alias = "dev"
server_port = {tls_port}
token_env = "ALICE_TOKEN"
ca_file = {ca_file}
[hosts."bob@localhost"]
server_port = {tls_port}
token_env = "BOB_TOKEN"
ca_file = {ca_file}
[hosts."bob@localhost".mounts]
"/search" = "/local/notes"
"/notes" = "resource:/local/bob-notes"
""")
        server_env = dict(
            os.environ,
            SSMCP_TOKEN_KEY=os.urandom(32).hex(),
            SSMCP_GITHUB_CLIENT_SECRET="test-client-secret",
        )

        def issue(username):
            return subprocess.check_output(
                [daemon, "-F", server, "token", username], env=server_env, text=True,
            ).strip()

        alice, bob = issue("alice"), issue("bob")
        runtime = scratch.resolve() / "runtime"
        runtime.mkdir()
        control = runtime / "ssmcp" / "publisher.sock"
        env = dict(os.environ, ALICE_TOKEN=alice, BOB_TOKEN=bob,
                   MCP_UPSTREAM_TOKEN="upstream-token", PATH="", XDG_RUNTIME_DIR=str(runtime))
        env.pop("SSMCP_TOKEN_KEY", None)
        env.pop("UPSTREAM_HTTP", None)
        def denied(args, settings, message):
            report = subprocess.run(
                [client, *args], env=settings,
                timeout=5, capture_output=True, text=True,
            )
            assert report.returncode != 0 and message in report.stderr, report.stderr

        denied([], env, "<user@host | alias>")
        denied(["-F", config], env, "<user@host | alias>")
        denied(["-F", config, "dev"], env, "Start it with ssmcpd publish")
        assert not control.exists()

        client_only = scratch / "client-only"
        client_only.mkdir()
        shutil.copy2(client, client_only / "ssmcp")
        client = client_only / "ssmcp"
        with running([daemon, "publish"], env) as (local_daemon, _):
            wait_for_control(local_daemon, control)
            duplicate = subprocess.run(
                [daemon, "publish"], env=env, capture_output=True, text=True, timeout=5,
            )
            assert duplicate.returncode != 0 and "already running" in duplicate.stderr
            assert control.exists()
            legacy = scratch / "legacy.toml"
            legacy.write_text(config.read_text() + "\n[local]\nport = 8080\n")
            denied(["-F", legacy, "dev"], env, "unknown field")
            inline = scratch / "inline.toml"
            inline.write_text(config.read_text().replace(
                '"/notes" = "resource:/local/notes"',
                f'"/notes" = "http://127.0.0.1:{upstream.server_port}/upstream"',
            ))
            denied(["-F", inline, "dev"], env, "must reference a resource path")

            denied(["-F", config, "dev"], env, "Connection refused")

            with running([daemon, "-F", server], server_env) as (process, _):
                wait_for_listener(process, tls_port)

                wrong_token = scratch / "wrong-token.toml"
                wrong_token.write_text(config.read_text().replace('token_env = "ALICE_TOKEN"', 'token_env = "BOB_TOKEN"'))
                denied(["-F", wrong_token, "dev"], env, "HTTP 401")
                untrusted = scratch / "untrusted.toml"
                untrusted.write_text(config.read_text().replace(f"ca_file = {ca_file}\n", ""))
                denied(["-F", untrusted, "dev"], env, "certificate")
                wrong_name = scratch / "wrong-name.toml"
                wrong_name.write_text(config.read_text().replace("alice@localhost", "alice@127.0.0.1"))
                denied(["-F", wrong_name, "dev"], env, "certificate")

                with running([client, "-F", config, "dev"], env) as (publisher, diagnostics):
                    wait_for_publisher(connect, publisher, alice)
                    with ThreadPoolExecutor(max_workers=6) as requests:
                        calls = [
                            requests.submit(verify_mount, connect, alice, "/mcp/notes", 64 * 1024)
                            for _ in range(6)
                        ]
                        for call in calls:
                            call.result()
                    verify_mount(connect, alice, "/mcp")
                    verify_mount(connect, alice, "/mcp/codex", upstream_path="/codex")
                    verify_mount(connect, alice, "/mcp/shared", upstream_path="/claude")
                    verify_stdio(connect, alice, started, unused)
                    denied(["-F", config, "alice@localhost"], env, "HTTP 409")

                    def request(method, path, *, headers=None, body=None):
                        with contextlib.closing(connect()) as connection:
                            connection.request(method, path, headers=headers or {}, body=body)
                            with connection.getresponse() as response:
                                return response.status, response.headers, response.read()

                    def bearer(token):
                        return {"Authorization": f"Bearer {token}"}

                    def login(token):
                        status, headers, _ = request(
                            "POST", "/login",
                            headers={
                                "Content-Type": "application/x-www-form-urlencoded",
                                "Origin": f"https://localhost:{tls_port}",
                            },
                            body=f"token={token}",
                        )
                        assert status == 303 and headers["Location"] == "/"
                        assert "HttpOnly" in headers["Set-Cookie"] and "Secure" in headers["Set-Cookie"]
                        return {"Cookie": headers["Set-Cookie"].split(";", 1)[0]}

                    assert b"Sign in with GitHub" in request("GET", "/")[2]
                    status, headers, _ = request("GET", "/oauth/github")
                    assert status == 303 and headers["Referrer-Policy"] == "no-referrer"
                    location = urlsplit(headers["Location"])
                    assert (location.scheme, location.netloc, location.path) == (
                        "https", "github.com", "/login/oauth/authorize",
                    )
                    query = parse_qs(location.query)
                    assert query["redirect_uri"] == [f"https://localhost:{tls_port}/oauth/github/callback"]
                    assert query["code_challenge_method"] == ["S256"] and "client_secret" not in query
                    assert "SameSite=Lax" in headers["Set-Cookie"]
                    callback = f'/oauth/github/callback?code=test-code&state={query["state"][0]}'
                    assert request("GET", callback)[0] == 400
                    assert request("GET", "/oauth/github", headers={"Host": "foreign.test"})[0] == 421

                    # Simulate the signed browser session produced by the GitHub callback test.
                    session = f"gh-web1.github-123456.{int(time.time()) + 60}"
                    signature = hmac.digest(server_env["SSMCP_TOKEN_KEY"].encode(), session.encode(), "sha256")
                    session += "." + base64.urlsafe_b64encode(signature).decode().rstrip("=")
                    github_web = {"Cookie": f"__Host-ssmcp={session}"}
                    assert b"<strong>github-123456</strong>" in request("GET", "/", headers=github_web)[2]
                    assert request("POST", "/token", headers={
                        **github_web, "Origin": "https://foreign.test",
                    })[0] == 403
                    status, headers, body = request("POST", "/token", headers={
                        **github_web, "Origin": f"https://localhost:{tls_port}",
                    })
                    assert status == 200 and headers["Cache-Control"] == "no-store"
                    issued_token = re.search(rb"<textarea[^>]*>([^<]+)</textarea>", body)[1].decode()
                    assert issued_token.startswith("gh1.github-123456.")
                    assert request("GET", "/mcp/notes", headers=bearer(issued_token))[0] == 503
                    assert request("GET", "/mcp/notes", headers=bearer(session))[0] == 401
                    assert request("GET", "/mcp/notes")[0] == 401
                    assert request("GET", "/mcp/notes", headers=bearer("invalid-token"))[0] == 401
                    assert request("GET", "/mcp/mcp/notes", headers=bearer(alice))[0] == 404
                    assert request("GET", "/notes", headers=bearer(alice))[0] == 404
                    assert request("GET", "/mcp/notes", headers={
                        **bearer(alice), "Origin": "https://foreign.test",
                    })[0] == 403

                    with running([client, "-F", config, "bob@localhost"], env) as (bob_publisher, _):
                        wait_for_publisher(connect, bob_publisher, bob)
                        verify_mount(connect, bob, "/mcp/search")
                        verify_mount(connect, bob, "/mcp/notes", upstream_path="/bob-notes")
                        verify_mount(connect, alice, "/mcp/notes")
                        assert request("GET", "/mcp/search", headers=bearer(alice))[0] == 404
                        alice_web, bob_web = login(alice), login(bob)
                        alice_home = request("GET", "/", headers=alice_web)[2]
                        bob_home = request("GET", "/", headers=bob_web)[2]
                        assert b"<strong>alice</strong>" in alice_home and b"/mcp/notes" in alice_home
                        assert b"/mcp/search" not in alice_home
                        assert request("POST", "/token", headers={
                            **alice_web, "Origin": f"https://localhost:{tls_port}",
                        })[0] == 401
                        assert b"<strong>bob</strong>" in bob_home and b"/mcp/search" in bob_home
                        assert request("GET", "/mcp/notes", headers=alice_web)[0] == 401
                        status, headers, _ = request("POST", "/logout", headers=alice_web)
                        assert status == 303 and "Max-Age=0" in headers["Set-Cookie"]

                        with contextlib.closing(connect()) as stream:
                            stream.request("GET", "/mcp/notes", headers={
                                **bearer(alice), "Mcp-Session-Id": "session",
                            })
                            with stream.getresponse() as response:
                                assert response.status == 200
                                assert response.read(len(b"data: ready\n\n")) == b"data: ready\n\n"
                                upstream.first_event.set()
                                assert response.read() == b""
                    publisher.kill()
                    publisher.wait(timeout=5)
                    diagnostics.seek(0)
                    line = (
                        f"{socket.gethostname()} resource /local/notes "
                        f"-> https://localhost:{tls_port}/mcp/notes (alice)"
                    )
                    assert line in diagnostics.read().decode().splitlines()
                assert request("GET", "/mcp/notes", headers=bearer(alice))[0] == 503
                with running([client, "-F", config, "alice@localhost"], env) as (publisher, _):
                    wait_for_publisher(connect, publisher, alice)
                    verify_mount(connect, alice, "/mcp/notes")
            assert local_daemon.poll() is None
        assert not control.exists()
        upstream.shutdown()
        thread.join()
    print("PASS GitHub OAuth routes, independent local daemon, account isolation, imports, stdio, and streaming")


if __name__ == "__main__":
    main()
