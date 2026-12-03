"""Exercise the two shipped binaries, real TLS, and incremental MCP streaming."""

import argparse
import base64
import hmac
from concurrent.futures import ThreadPoolExecutor
import contextlib
import http.client
import http.server
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlencode, urlsplit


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


class Upstream(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.headers["Authorization"] == "Bearer upstream-token"
        size = int(self.headers["Content-Length"])
        request = json.loads(self.rfile.read(size))
        if self.path == "/meta-http":
            self.meta_http(request)
            return
        assert request["method"] == "initialize"
        body = json.dumps({"id": request["id"], "path": self.path}).encode()
        self.send_response(200)
        self.send_header("Mcp-Session-Id", "session")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def meta_http(self, request):
        method = request["method"]
        if method == "notifications/initialized":
            assert self.headers["Mcp-Session-Id"] == "meta-http"
            assert self.headers["MCP-Protocol-Version"] == "2025-06-18"
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if method == "initialize":
            result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}}
        elif method == "tools/list":
            assert self.headers["Mcp-Session-Id"] == "meta-http"
            result = {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
        else:
            assert method == "tools/call" and request["params"]["name"] == "echo"
            result = {"content": [{"type": "text", "text": request["params"]["arguments"]["text"]}]}
        reply = json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result})
        self.send_response(200)
        if method == "initialize":
            self.send_header("Mcp-Session-Id", "meta-http")
        framed = method == "tools/list"
        if framed:
            reply = (
                ': heartbeat\r\n\r\n'
                'data: {"jsonrpc":"2.0","method":"notifications/message"}\r\n\r\n'
                f'data: {reply}\r\n\r\n'
            )
        body = reply.encode()
        self.send_header("Content-Type", "text/event-stream" if framed else "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_DELETE(self):
        assert self.path == "/meta-http"
        assert self.headers["Mcp-Session-Id"] == "meta-http"
        self.send_response(204)
        self.end_headers()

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

class Meta:
    def __init__(self, connect, token, endpoint="/mcp"):
        self.connect = connect
        self.endpoint = endpoint
        self.headers = {
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        self.next_id = 0
        status, headers, payload = self.request("initialize", {"protocolVersion": "2025-11-25"})
        assert status == 200 and payload["result"]["serverInfo"]["name"] == "ssmcp-meta", payload
        self.headers["Mcp-Session-Id"] = headers["Mcp-Session-Id"]
        self.headers["MCP-Protocol-Version"] = payload["result"]["protocolVersion"]
        assert self.request("notifications/initialized", notification=True)[0] == 202
        assert [tool["name"] for tool in self.request("tools/list")[2]["result"]["tools"]] == ["shell"]

    def request(self, method, params=None, notification=False):
        self.next_id += 1
        message = {"jsonrpc": "2.0", "method": method, "params": params or {}}
        if not notification:
            message["id"] = self.next_id
        with contextlib.closing(self.connect()) as connection:
            connection.request("POST", self.endpoint, json.dumps(message), self.headers)
            with connection.getresponse() as response:
                body = response.read()
                return response.status, response.headers, json.loads(body) if body else None

    def shell(self, command):
        status, _, message = self.request("tools/call", {"name": "shell", "arguments": {"command": command}})
        assert status == 200, status
        return message["result"]

    def structured(self, command):
        return self.shell(command)["structuredContent"]

    def close(self):
        with contextlib.closing(self.connect()) as connection:
            connection.request("DELETE", self.endpoint, headers=self.headers)
            with connection.getresponse() as response:
                assert response.status == 204, response.status


def verify_meta(connect, token, started):
    shell = Meta(connect, token)
    assert "chroot" in shell.shell("help")["content"][0]["text"]
    assert "cat" not in [entry["name"] for entry in shell.structured("ls")["entries"]]
    parent = shell.structured("ls /meta")["entries"]
    assert [(entry["name"], entry["kind"]) for entry in parent] == [("cat", "directory"), ("empty", "directory")]
    assert Meta(connect, token, "/mcp/meta/empty/").structured("ls")["entries"] == []
    nested = Meta(connect, token, "/mcp/meta/cat")
    assert [entry["name"] for entry in nested.structured("ls")["entries"]] == ["http", "stdio"]
    with contextlib.closing(connect()) as connection:
        connection.request("POST", "/mcp", '{"jsonrpc":"2.0","id":1,"method":"ping"}', nested.headers)
        with connection.getresponse() as response:
            assert response.status == 404
    assert shell.structured("cd /meta/cat")["cwd"] == "/meta/cat"
    assert shell.structured("cd ..")["cwd"] == "/meta"
    assert shell.structured("cd")["cwd"] == "/"
    assert shell.structured("chroot /meta/cat")["cwd"] == "/"
    assert shell.structured("cd ../..")["cwd"] == "/"
    assert shell.structured("ls ../../")["entries"][0]["endpoint"] == "/mcp/meta/cat/http"
    assert shell.shell("exec /notes")["isError"]
    assert shell.structured("exec stdio")["tools"][1]["name"] == "code_mode"
    expect = {"content": [{"type": "text", "text": "nested input"}]}
    for _ in range(65):
        assert shell.shell('call code_mode {"code":"nested input"}') == expect
    pid = int(started.read_text())
    assert shell.shell("exec unknown")["isError"]
    assert shell.shell('call code_mode {"code":"nested input"}') == expect
    assert shell.structured("exec http")["tools"][0]["name"] == "echo"
    assert shell.shell('call echo {"text":"HTTP tool"}')["content"][0]["text"] == "HTTP tool"
    deadline = time.monotonic() + 3
    while True:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            break
        assert time.monotonic() < deadline, "stdio process survived exec switch"
        time.sleep(0.02)
    assert shell.structured("exec")["active"] is None
    assert shell.shell("call echo")["isError"]
    shell.close()
    nested.close()


def verify_meter(binary, client, daemon, scratch, server, config, env, connect, tls_port):
    meter_port, = reserve_ports(1)
    meter_settings = scratch / "meter.toml"
    meter_settings.write_text(f"""
listen = "127.0.0.1:{meter_port}"
public_url = "https://localhost:{tls_port}"
state_dir = {json.dumps(str((scratch / "meter-data").resolve()))}
session_key_env = "METER_SESSION_KEY"
receiver_key_env = "SSMCP_TOKEN_KEY"
metering_key_env = "METER_INTERNAL_KEY"
banned_github_ids = [456]
admin_github_ids = [123]

[oauth.github]
client_id = "test-client-id"
client_secret_env = "METER_GITHUB_SECRET"
redirect_uri = "https://localhost:{tls_port}/oauth/callback/github"
""")
    settings = scratch / "metered.toml"
    settings.write_text(server.read_text() + f"""
[meter]
listen = "127.0.0.1:{meter_port}"
key_env = "METER_INTERNAL_KEY"
public_url = "https://localhost:{tls_port}"
""")
    token_key = os.urandom(32).hex()
    session_key = os.urandom(32).hex()
    usage_key = os.urandom(32).hex()
    metered_env = dict(os.environ, SSMCP_TOKEN_KEY=token_key, METER_SESSION_KEY=session_key,
                       METER_INTERNAL_KEY=usage_key, METER_GITHUB_SECRET="test-secret")

    def fresh_token(kind, account, secret):
        payload = f"{kind}.{account}.{int(time.time()) + 600}"
        tag = hmac.digest(secret.encode(), payload.encode(), "sha256")
        return f"{payload}.{base64.urlsafe_b64encode(tag).decode().rstrip('=')}"

    def request(connection, method, path, headers=None, body=None):
        with contextlib.closing(connection) as conn:
            conn.request(method, path, headers=headers or {}, body=body)
            with conn.getresponse() as response:
                return response.status, response.read()

    def local():
        return http.client.HTTPConnection("127.0.0.1", meter_port, timeout=7)

    account = "github-123"
    browser = fresh_token("gh-web1", account, session_key)
    with running([binary, meter_settings], metered_env) as (billing, _):
        wait_for_listener(billing, meter_port)
        origin = f"https://localhost:{tls_port}"
        web = {"Cookie": f"__Host-meter={browser}", "Origin": origin}
        normal_session = fresh_token("gh-web1", "github-789", session_key)
        normal = {"Cookie": f"__Host-meter={normal_session}", "Origin": origin}

        def submit(path, fields, headers=web):
            return request(local(), "POST", path,
                           dict(headers, **{"Content-Type": "application/x-www-form-urlencoded"}),
                           urlencode(fields))

        assert request(local(), "GET", "/account/admin", normal)[0] == 403
        assert request(local(), "GET", "/account/admin")[0] == 401
        assert request(local(), "GET", "/account", normal)[0] == 200
        assert request(local(), "GET", "/account", web)[0] == 200
        assert request(local(), "GET", "/account/admin", web)[0] == 200
        assert submit("/account/settings/name", {"name": "fixture-admin"})[0] == 303
        assert submit("/account/settings/name", {"name": "fixture-admin"}, normal)[0] == 409
        assert submit("/account/settings/name", {"name": "fixture-user"}, normal)[0] == 303
        assert submit("/account/settings/name", {"name": "fixture-rename"}, normal)[0] == 303
        assert submit("/account/settings/name", {"name": "fixture-again"}, normal)[0] == 409
        assert submit("/account/settings/name", {"name": "fixture-user"})[0] == 409
        assert submit("/account/admin/announcement", {"text": "<global-notice>"})[0] == 303
        assert submit("/account/admin/announcement", {"text": "deny"}, normal)[0] == 403
        assert submit("/account/settings/welcome", {"text": "<private-welcome>"})[0] == 303
        _, root = request(local(), "GET", "/")
        assert b"&lt;global-notice&gt;" in root and b"private-welcome" not in root
        _, own = request(local(), "GET", "/account", web)
        assert b"&lt;private-welcome&gt;" in own
        assert b"private-welcome" not in request(local(), "GET", "/account", normal)[1]
        assert submit("/account/admin/users/789/quota", {"bytes": "2048"})[0] == 303
        assert b"2048" in request(local(), "GET", "/account", normal)[1]
        assert submit("/account/admin/users/789/ban", {"banned": "yes"})[0] == 303
        assert request(local(), "POST", "/account/token", normal)[0] == 401
        assert submit("/account/admin/users/789/ban", {"banned": "no"})[0] == 303

        status, body = request(local(), "POST", "/account/token", web)
        assert status == 200 and b"gh1.github-123." in body
        token = body.split(b"</textarea>")[0].rsplit(b">", 1)[1].decode()
        bearer = {"Authorization": f"Bearer {token}"}
        reserve_headers = dict(bearer, **{"X-Meter-Key": usage_key, "Content-Type": "application/json"})
        assert request(local(), "POST", "/internal/reserve", bearer, b"{}")[0] in (401, 415)
        authorized = json.dumps({"uploaded": True, "bytes": 0})
        assert request(local(), "POST", "/internal/reserve", reserve_headers, authorized)[0] == 204
        denied = dict(reserve_headers, Authorization=f"Bearer {fresh_token('gh1', 'github-456', token_key)}")
        assert request(local(), "POST", "/internal/reserve", denied, authorized)[0] == 401
        assert request(local(), "POST", "/account/token", dict(web, Origin="https://foreign.test"))[0] == 403
        publisher_file = scratch / "github-publisher.toml"
        publisher_file.write_text(config.read_text().replace("alice@localhost", "fixture-admin@localhost"))
        publisher_env = dict(env, ALICE_TOKEN=token)
        with running([daemon, "-F", settings], metered_env) as (process, _):
            wait_for_listener(process, tls_port)
            assert request(connect(), "GET", "/mcp")[0] == 401
            offline = Meta(connect, token)
            assert offline.structured("ls")["entries"] == []
            offline.close()
            verify_mcp_oauth(connect, local, origin, web)
            foreign_headers = dict(reserve_headers, Authorization=f"Bearer {fresh_token('gh1', 'github-789', token_key)}")
            ownership = json.dumps({"uploaded": True, "bytes": 0, "username": "fixture-admin"})
            assert request(local(), "POST", "/internal/reserve", foreign_headers, ownership)[0] == 403
            foreign = dict(publisher_env, ALICE_TOKEN=fresh_token("gh1", "github-789", token_key))
            rejected = subprocess.run([client, "-F", publisher_file, "dev"], env=foreign, timeout=6, capture_output=True)
            assert rejected.returncode and b"403" in rejected.stderr
            with running([client, "-F", publisher_file, "dev"], publisher_env) as (publisher, _):
                wait_for_publisher(connect, publisher, token)
                verify_mount(connect, token, "/mcp/notes", 128)
                traffic=(scratch / "meter-data" / "traffic.jsonl").read_text()
                assert '"uploaded_bytes":' in traffic and '"downloaded_bytes":' in traffic
                assert request(connect(), "GET", "/account")[0] == 404
                billing.terminate()
                billing.wait(timeout=5)
                assert request(connect(), "GET", "/mcp/notes", bearer)[0] == 503
    with running([binary, meter_settings], metered_env) as (reopened, _):
        wait_for_listener(reopened, meter_port)
        response, body = request(local(), "GET", "/account/settings", web)
        assert response == 200 and b"fixture-admin" in body and b"&lt;private-welcome&gt;" in body
        assert b"&lt;global-notice&gt;" in request(local(), "GET", "/")[1]
        assert b"2048" in request(local(), "GET", "/account", normal)[1]
    print("PASS Meter settings, account administration, announcements, publisher alias, and metering")


def verify_mcp_oauth(connect, local, origin, web):
    def exchange(connection, method, path, body=None, headers=None):
        with contextlib.closing(connection) as client:
            client.request(method, path, body, headers or {})
            with client.getresponse() as response:
                return response.status, response.headers, response.read()

    def form(path, fields):
        return exchange(local(), "POST", path, urlencode(fields), {"Content-Type": "application/x-www-form-urlencoded"})

    resource = origin + "/mcp"
    resource_metadata = "/.well-known/oauth-protected-resource/mcp"
    status, headers, _ = exchange(connect(), "GET", "/mcp")
    assert status == 401
    assert headers["WWW-Authenticate"] == f'Bearer resource_metadata="{origin}{resource_metadata}", scope="mcp"'
    status, _, body = exchange(local(), "GET", resource_metadata)
    assert status == 200 and json.loads(body)["authorization_servers"] == [origin]
    status, _, body = exchange(local(), "GET", "/.well-known/oauth-authorization-server")
    assert status == 200 and json.loads(body)["code_challenge_methods_supported"] == ["S256"]

    callback = "https://client.example/callback"
    status, _, body = exchange(local(), "POST", "/oauth/register",
                              json.dumps({"redirect_uris": [callback]}), {"Content-Type": "application/json"})
    assert status == 201, body
    client_id = json.loads(body)["client_id"]
    verifier = "v" * 64
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
    auth_query = urlencode({
        "client_id": client_id, "redirect_uri": callback, "response_type": "code", "state": "oauth-test",
        "code_challenge": challenge, "code_challenge_method": "S256", "resource": resource, "scope": "mcp",
    })
    status, headers, _ = exchange(local(), "GET", f"/oauth/authorize?{auth_query}")
    assert status == 303 and headers["Location"] == "/oauth/github"
    status, headers, _ = exchange(local(), "GET", f"/oauth/authorize?{auth_query}", headers=web)
    assert status == 303 and headers["Location"] == "/oauth/consent"
    flow = headers["Set-Cookie"].split(";", 1)[0]
    browser = dict(web, Cookie=f"{web['Cookie']}; {flow}")
    status, headers, _ = exchange(local(), "GET", "/oauth/consent", headers=browser)
    assert status == 200 and headers["Referrer-Policy"] == "same-origin"
    assert "form-action 'self' https://client.example;" in headers["Content-Security-Policy"]
    browser["Content-Type"] = "application/x-www-form-urlencoded"
    status, headers, body = exchange(local(), "POST", "/oauth/consent",
                                     urlencode({"flow": flow.split("=", 1)[1]}), browser)
    assert status == 303, (status, body)
    query = parse_qs(urlsplit(headers["Location"]).query)
    assert query["state"] == ["oauth-test"]

    values = {"grant_type": "authorization_code", "client_id": client_id, "code": query["code"][0],
              "redirect_uri": callback, "code_verifier": verifier, "resource": resource}
    assert form("/oauth/token", dict(values, code_verifier="x" * 64))[0] == 400
    status, _, body = form("/oauth/token", values)
    assert status == 200, body
    issued = json.loads(body)
    assert form("/oauth/token", values)[0] == 400
    with_token = {"Authorization": f"Bearer {issued['access_token']}"}
    assert exchange(connect(), "GET", "/mcp/other", headers=with_token)[0] == 401
    assert exchange(connect(), "GET", "/tunnel/fixture-admin", headers=with_token)[0] == 401
    current = Meta(connect, issued["access_token"])
    assert current.structured("ls")["entries"] == []
    current.close()

    values = {"grant_type": "refresh_token", "client_id": client_id,
              "refresh_token": issued["refresh_token"], "resource": resource}
    status, _, body = form("/oauth/token", values)
    assert status == 200, body
    assert json.loads(body)["refresh_token"] != issued["refresh_token"]
    assert form("/oauth/token", values)[0] == 400
    refreshed = Meta(connect, json.loads(body)["access_token"])
    assert refreshed.structured("ls")["entries"] == []
    refreshed.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--meter", type=Path)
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
        result = {"tools": [{"name": name, "inputSchema": {"type": "object"}} for name in ("read_note", "code_mode")]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "reading"}}), flush=True)
        params = request.get("params", {})
        text = params["arguments"]["code"] if params.get("name") == "code_mode" else "stdio note"
        result = {"content": [{"type": "text", "text": text}]}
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
[background]
target = "dev"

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
[resources."/local/meta-http"]
url = "http://127.0.0.1:{upstream.server_port}/meta-http"
headers = {{ Authorization = "Bearer upstream-token" }}
[mounts]
"/" = "resource:/local/notes"
"/notes" = "resource:/local/notes"
"/codex" = "resource:/codex/codex"
"/shared" = "resource:/cc/shared"
"/stdio" = "resource:/codex/stdio"
"/meta/cat/stdio" = "resource:/codex/stdio"
"/meta/cat/http" = "resource:/local/meta-http"
"/meta/empty/" = "meta"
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
        )

        def issue(username):
            return subprocess.check_output(
                [daemon, "-F", server, "token", username], env=server_env, text=True,
            ).strip()

        alice, bob = issue("alice"), issue("bob")
        env = dict(os.environ, ALICE_TOKEN=alice, BOB_TOKEN=bob,
                   MCP_UPSTREAM_TOKEN="upstream-token", PATH="", XDG_RUNTIME_DIR=str(scratch / "missing-runtime"))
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
        missing_target = scratch / "foreground-only.toml"
        missing_target.write_text(config.read_text().replace('[background]\ntarget = "dev"\n', ""))
        denied(["-F", missing_target, "--background"], env, "[background]")

        if sys.platform.startswith("linux"):
            editor_env = dict(env, XDG_CONFIG_HOME=str(scratch / "editor"))
            read = [client, "config", "read"]
            save = [client, "config", "save"]
            assert json.loads(subprocess.check_output(read, env=editor_env)) is None
            contents = config.read_text()
            update = json.dumps({"original": None, "contents": contents}) + "\n"
            subprocess.run(save, input=update, text=True, env=editor_env, check=True)
            assert json.loads(subprocess.check_output(read, env=editor_env)) == contents
            stale = subprocess.run(save, input=update, text=True, env=editor_env, capture_output=True)
            assert stale.returncode != 0 and "changed on disk" in stale.stderr
            invalid = json.dumps({"original": contents, "contents": "[background]\ntarget = 7"}) + "\n"
            rejected = subprocess.run(save, input=invalid, text=True, env=editor_env, capture_output=True)
            assert rejected.returncode != 0
            assert json.loads(subprocess.check_output(read, env=editor_env)) == contents

        client_only = scratch / "client-only"
        client_only.mkdir()
        shutil.copy2(client, client_only / "ssmcp")
        client = client_only / "ssmcp"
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
            offline = Meta(connect, alice)
            assert offline.structured("ls")["entries"] == []
            with contextlib.closing(connect()) as connection:
                stolen = {**offline.headers, "Authorization": f"Bearer {bob}"}
                connection.request("POST", "/mcp", '{"jsonrpc":"2.0","id":1,"method":"ping"}', stolen)
                with connection.getresponse() as response:
                    assert response.status == 404

            wrong_token = scratch / "wrong-token.toml"
            wrong_token.write_text(config.read_text().replace('token_env = "ALICE_TOKEN"', 'token_env = "BOB_TOKEN"'))
            denied(["-F", wrong_token, "dev"], env, "HTTP 401")
            untrusted = scratch / "untrusted.toml"
            untrusted.write_text(config.read_text().replace(f"ca_file = {ca_file}\n", ""))
            denied(["-F", untrusted, "dev"], env, "certificate")
            wrong_name = scratch / "wrong-name.toml"
            wrong_name.write_text(config.read_text().replace("alice@localhost", "alice@127.0.0.1"))
            denied(["-F", wrong_name, "dev"], env, "certificate")

            with running([client, "-F", config, "--background"], env) as (publisher, diagnostics):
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

                assert request("GET", "/healthz")[2] == b"ok\n"
                assert request("GET", "/")[0] == 404
                assert request("GET", "/oauth/github")[0] == 404
                assert request("POST", "/login")[0] == 404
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
            meta_config = scratch / "meta-config.toml"
            meta_config.write_text(config.read_text().replace('"/" = "resource:/local/notes"\n', ""))
            with running([client, "-F", meta_config, "alice@localhost"], env) as (publisher, _):
                wait_for_publisher(connect, publisher, alice)
                assert offline.structured("ls")["entries"] == []
                offline.close()
                verify_meta(connect, alice, started)
                verify_mount(connect, alice, "/mcp/notes")
        if args.meter:
            verify_meter(args.meter.resolve(), client, daemon, scratch, server, config, env, connect, tls_port)
        upstream.shutdown()
        thread.join()
    print("PASS HTTPS publication, account isolation, imports, streaming, Meta shell, and initialization without a publisher")


if __name__ == "__main__":
    main()
