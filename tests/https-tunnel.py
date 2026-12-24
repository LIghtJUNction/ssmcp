"""Exercise the two shipped binaries, real TLS, and incremental MCP streaming."""

import argparse
import base64
import hashlib
import hmac
from concurrent.futures import ThreadPoolExecutor
import contextlib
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
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import urlopen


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


MODERN = "2026-07-28"
VERSION = "io.modelcontextprotocol/protocolVersion"
CAPABILITIES = "io.modelcontextprotocol/clientCapabilities"


def verify_brand(info, branded):
    assert info["name"] == "ssmcp-filesystem"
    if not branded:
        assert set(info) == {"name", "version"}, info.keys()
        return
    assert info["title"] == "SSMCP"
    assert info["websiteUrl"] == "https://github.com/LIghtJUNction/ssmcp"
    icon, = info["icons"]
    assert icon["mimeType"] == "image/png" and icon["sizes"] == ["256x256"]
    assert icon["src"].startswith("data:image/png;base64,")
    png = base64.b64decode(icon["src"].split(",", 1)[1], validate=True)
    assert png == (Path(__file__).resolve().parents[1] / "website/ssmcp-icon.png").read_bytes()


def verify_modern(connect, token):
    def request(method, params=None, version=MODERN, status=200, headers=None, code=None):
        data = {"_meta": {VERSION: version, CAPABILITIES: {}}, **(params or {})}
        msg = {"jsonrpc": "2.0", "method": method, "params": data, "id": "probe"}
        routing = {"Authorization": "Bearer " + token, "Content-Type": "application/json",
                   "Accept": "application/json, text/event-stream",
                   "Mcp-Method": method, "MCP-Protocol-Version": version}
        if method == "tools/call":
            routing["Mcp-Name"] = "shell"
        with contextlib.closing(connect()) as connection:
            connection.request("POST", "/mcp", json.dumps(msg), {**routing, **(headers or {})})
            with connection.getresponse() as response:
                body = response.read()
                assert response.status == status and "Mcp-Session-Id" not in response.headers, (status, response.status, body)
                result = json.loads(body)
        assert result["jsonrpc"] == "2.0" and result["id"] == "probe"
        if code is not None:
            assert result["error"]["code"] == code, result
            return result["error"]
        data = result["result"]
        assert data["resultType"] == "complete" and "io.modelcontextprotocol/serverInfo" in data["_meta"], data
        verify_brand(data["_meta"]["io.modelcontextprotocol/serverInfo"], method in ("server/discover", "tools/list"))
        if method != "tools/call":
            assert data["cacheScope"] == "private" and data["ttlMs"] == 0
        return data

    local = {VERSION: MODERN, CAPABILITIES: {}, "ssmcp/agentId": os.urandom(16).hex()}
    catalog = request("tools/call", {"name": "shell", "_meta": {**local, "ssmcp/agentHost": "default"},
                                     "arguments": {"command": "ls /_hosts"}})
    notice = {"type": "text", "text": "你当前所处环境就是这台主机。"}
    assert notice not in catalog["content"]
    call = {"name": "shell", "_meta": local, "arguments": {"command": "ls /_hosts/default"}}
    first = request("tools/call", call)
    again = request("tools/call", call)
    assert first["structuredContent"] == again["structuredContent"]
    assert first["content"] == again["content"] + [notice] and notice not in again["content"]

    # Stateless callers sharing a bearer need distinct, repeatable mailbox identities.
    private = "fixture-private-agent-01"
    agent = request("tools/call", {"name": "shell", "arguments": {"command": "agent whoami", "agent_id": private}})
    address = agent["structuredContent"]["address"]
    assert private not in json.dumps(agent)
    meta = {VERSION: MODERN, CAPABILITIES: {}, "ssmcp/agentId": private}
    same = request("tools/call", {"name": "shell", "arguments": {"command": "agent whoami"}, "_meta": meta})
    assert same["structuredContent"]["address"] == address
    other = {VERSION: MODERN, CAPABILITIES: {}, "openai/session": "fixture-conversation-02"}
    send = "agent send " + json.dumps({"to": address, "text": "ready"})
    sent = request("tools/call", {"name": "shell", "arguments": {"command": send}, "_meta": other})
    assert sent["structuredContent"]["queued"]
    args = {"name": "shell", "arguments": {"command": "ls /_hosts"}}
    assert request("tools/call", args)["structuredContent"]["entries"]
    received = request("tools/call", {**args, "_meta": {**meta, "ssmcp.dev/terminal": "text"}})
    assert "structuredContent" not in received and len(received["content"]) == 2, received
    inbox = json.loads(received["content"][1]["text"])["agent_inbox"]
    assert inbox["address"] == address and inbox["messages"][0]["id"] == sent["structuredContent"]["id"]
    sender = request("tools/call", {"name": "shell", "arguments": {"command": "agent whoami"}, "_meta": other})
    assert address != inbox["messages"][0]["from"] == sender["structuredContent"]["address"]
    for cmd in ["ls /_hosts", "ls /", "ls /_hosts/default"]:
        call = {"name": "shell", "arguments": {"command": cmd}}
        entries = request("tools/call", call)["structuredContent"]["entries"]
        lines = "\n".join(e["name"] + ("/" if e["kind"] == "directory" else "") for e in entries)
        call["_meta"] = {VERSION: MODERN, CAPABILITIES: {}, "ssmcp.dev/terminal": "text"}
        compact = request("tools/call", call)
        assert "structuredContent" not in compact and compact["content"] == [{"type":"text", "text":lines}], compact
    assert request("tools/call", args)["structuredContent"]["entries"]
    discovery = request("server/discover")
    assert discovery["supportedVersions"] == [MODERN, "2025-11-25", "2025-06-18", "2025-03-26"]
    assert [tool["name"] for tool in request("tools/list")["tools"]] == ["shell", "receive_file"]
    direct = {"name": "receive_file", "arguments": {}}
    bad = request("tools/call", direct, headers={"Mcp-Name": "receive_file"})
    assert bad.get("isError") and "Missing file input" in json.dumps(bad), bad
    request("tools/call", direct, status=400, code=-32020)
    err = request("tools/list", version="2099-01-01", status=400, code=-32022)
    assert err["data"] == {"requested": "2099-01-01", "supported": discovery["supportedVersions"]}
    request("tools/call", args, headers={"Mcp-Name": "other"}, status=400, code=-32020)
    request("tools/list", headers={"Mcp-Method": "server/discover"}, status=400, code=-32020)
    request("tools/list", headers={"MCP-Protocol-Version": "2025-11-25"}, status=400, code=-32020)
    request("tools/list", {"_meta": {VERSION: MODERN}}, status=400, code=-32602)
    request("ping", status=404, code=-32601)
    for cmd in ["ls /", "ls /_hosts/default", "ls /_hosts && ls /_hosts/default"]:
        result = request("tools/call", {"name": "shell", "arguments": {"command": cmd}})
        assert not result.get("isError"), result


class Upstream(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_POST(self):
        token = getattr(self.server, "meta_token", "upstream-token") if self.path == "/meta-http" else "upstream-token"
        assert self.headers["Authorization"] == f"Bearer {token}"
        size = int(self.headers["Content-Length"])
        request = json.loads(self.rfile.read(size))
        self.meta_http(request)

    def meta_http(self, request):
        method = request["method"]
        modern = self.path == "/codex"
        if modern or method == "server/discover":
            assert self.headers["MCP-Protocol-Version"] == MODERN
            assert self.headers["Mcp-Method"] == method and "Mcp-Session-Id" not in self.headers
            meta = request["params"]["_meta"]
            assert meta[VERSION] == MODERN and meta[CAPABILITIES] == {}
            if method == "tools/call":
                assert self.headers["Mcp-Name"] == "echo" and self.headers["Mcp-Param-Hold"] == "false"
        if not modern and method == "server/discover":
            self.send_response(400)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if method == "notifications/initialized":
            assert self.headers["Mcp-Session-Id"] == "meta-http"
            assert self.headers["MCP-Protocol-Version"] == "2025-06-18"
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if method == "server/discover":
            result = {"supportedVersions": [MODERN], "capabilities": {"tools": {}}}
        elif method == "initialize":
            result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}}
        elif method == "tools/list":
            if not modern:
                assert self.headers["Mcp-Session-Id"] == "meta-http"
            schema = {"type": "object"}
            if modern:
                schema["properties"] = {"hold": {"type": "boolean", "x-mcp-header": "Hold"}}
            result = {"tools": [{"name": "echo", "inputSchema": schema}]}
        else:
            assert method == "tools/call" and request["params"]["name"] in ("echo", "/echo")
            arguments = request["params"]["arguments"]
            if arguments.get("hold"):
                self.server.first_event.set()
                assert self.server.release_event.wait(5), "in-flight call was not released"
            result = arguments["result"] if "result" in arguments else (
                {"content": [{"type": "text", "text": "probe"}],
                 "structuredContent": {"path": self.path, "size": len(arguments["probe"])}}
                if "probe" in arguments else
                {"content": [{"type": "text", "text": arguments.get("text", "")}]}
            )
        if modern:
            result.update(resultType="complete")
            if method != "tools/call":
                result.update(ttlMs=0, cacheScope="private")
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
        if self.path == "/upstream?reload=1":
            event = b"data: finished\n\n"
            self.wfile.write(f"{len(event):x}\r\n".encode() + event + b"\r\n")
        self.wfile.write(b"0\r\n\r\n")


def oauth_fixture(secret, subject, scope, resource):
    def encode(value):
        return base64.urlsafe_b64encode(value).decode().rstrip("=")
    audience = encode(hashlib.sha256(resource.encode()).digest())
    payload = f"gh-oauth1.{subject}~{scope}~{audience}.{int(time.time()) + 600}"
    signature = encode(hmac.digest(secret.encode(), payload.encode(), "sha256"))
    return f"{payload}.{signature}"


_oauth_fixture_tokens = {}
_oauth_fixture_lock = threading.Lock()


def oauth_fixture_connection(connection, secret, origin):
    original = connection.request

    def request(method, url, body=None, headers=None, *, encode_chunked=False):
        headers = dict(headers or {})
        token = headers.get("Authorization", "")
        if token.startswith("Bearer fixture-oauth:"):
            subject = token.removeprefix("Bearer fixture-oauth:")
            path = url.split("?", 1)[0].rstrip("/")
            identity = (secret, subject, origin + path)
            # A client reuses its access token for the whole MCP session. Signing
            # each request again would change the receiver's client identity.
            with _oauth_fixture_lock:
                access_token = _oauth_fixture_tokens.get(identity)
                if access_token is None or int(access_token.rsplit(".", 2)[1]) <= int(time.time()):
                    access_token = oauth_fixture(secret, subject, "mcp", origin + path)
                    _oauth_fixture_tokens[identity] = access_token
            headers["Authorization"] = "Bearer " + access_token
        return original(method, url, body, headers, encode_chunked=encode_chunked)

    connection.request = request
    return connection


def seed_server_trust(state, origin, cert):
    # This fixture explicitly owns the certificate; do not add an accept-any mode
    # to production clients or infer trust from the seeded OAuth credentials.
    public = subprocess.run(["openssl", "x509", "-in", cert, "-pubkey", "-noout"],
                            check=True, capture_output=True).stdout
    der = subprocess.run(["openssl", "pkey", "-pubin", "-outform", "DER"],
                         input=public, check=True, capture_output=True).stdout
    fingerprint = "SHA256:" + base64.b64encode(hashlib.sha256(der).digest()).decode().rstrip("=")
    url = urlsplit(origin)
    authority = f"{url.hostname}:{url.port or 443}"
    directory = state / "ssmcp"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = directory / "known_servers.json"
    known = json.loads(path.read_text()) if path.exists() else {"version": 1, "servers": {}}
    previous = known["servers"].get(authority)
    assert previous is None or previous == fingerprint
    known["servers"][authority] = fingerprint
    path.write_text(json.dumps(known))
    path.chmod(0o600)


def seed_publisher(state, secret, subject, origin, username, cert):
    seed_server_trust(state, origin, cert)
    resource = f"{origin}/tunnel/{username}"
    key = base64.urlsafe_b64encode(hashlib.sha256(resource.encode()).digest()).decode().rstrip("=")
    directory = state / "ssmcp" / "oauth"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = directory / f"{key}.json"
    path.write_text(json.dumps({
        "client_id": "fixture",
        "refresh_token": "fixture",
        "access_token": oauth_fixture(secret, subject, "publish", resource),
        "expires": int(time.time()) + 600,
    }))
    path.chmod(0o600)


def automatic_endpoint(connect, process, token):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        assert process.poll() is None
        catalog = Meta(connect, token)
        try:
            entries = catalog.structured("ls /_hosts")["entries"]
            for entry in entries:
                if entry["name"].startswith("_auto-"):
                    return entry["path"]
        finally:
            catalog.close()
        time.sleep(0.1)
    raise AssertionError("additional publisher did not receive an internal endpoint")


def wait_for_publisher(connect, process, token, prefix="/mcp", wait_seconds=5):
    deadline = time.monotonic() + wait_seconds
    expected = prefix.removeprefix("/mcp").rstrip("/")
    last = None
    while process.poll() is None and time.monotonic() < deadline:
        try:
            with contextlib.closing(Meta(connect, token)) as shell:
                last = shell.structured("ls /_hosts")["entries"]
                if last and (not expected or any(entry["path"] == expected for entry in last)):
                    return
        except (AssertionError, OSError) as error:
            last = repr(error)
        time.sleep(0.03)
    raise AssertionError(("publisher unavailable", expected, last))


def verify_reconnect(client, daemon, server, server_env, env, connect, tls_port):
    received = threading.Event()
    release = threading.Event()
    counts = {}
    count_lock = threading.Lock()

    class ReconnectUpstream(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            assert self.headers["Authorization"] == "Bearer upstream-token"
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method = request["method"]
            if method == "server/discover":
                self.send_response(400)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if method == "notifications/initialized":
                self.send_response(202)
                self.send_header("Content-Length","0")
                self.end_headers()
                return
            if method == "initialize":
                result = {"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}
            elif method == "tools/list":
                result = {"tools":[{"name":"record","inputSchema":{"type":"object"}}]}
            else:
                assert method == "tools/call" and request["params"]["name"] == "record"
                request_id = request["params"]["arguments"]["id"]
                with count_lock:
                    counts[request_id] = counts.get(request_id, 0) + 1
                if request_id == "interrupted":
                    received.set()
                    assert release.wait(20), "reconnect fixture did not release the response"
                result = {"content":[{"type":"text","text":request_id}],
                          "structuredContent":{"id":request_id}}
            body = json.dumps({"jsonrpc":"2.0","id":request["id"],"result":result}).encode()
            try:
                self.send_response(200)
                self.send_header("Content-Type","application/json")
                self.send_header("Content-Length",str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass

    def request(request_id):
        with contextlib.closing(Meta(connect, "fixture-oauth:1")) as shell:
            return shell.shell("exec /notes/record " + json.dumps({"id":request_id}))

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), ReconnectUpstream) as upstream:
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        config = server.parent / "reconnect.toml"
        config.write_text(f'''[resources."/local/reconnect"]
url = "http://127.0.0.1:{upstream.server_port}/"
headers = {{ Authorization = "Bearer upstream-token" }}
[mounts]
"/notes" = "resource:/local/reconnect"
[hosts."github-1@localhost"]
alias = "dev"
server_port = {tls_port}
ca_file = "cert.pem"
''')
        try:
            with running([daemon, "-F", server], server_env) as (receiver, _):
                wait_for_listener(receiver, tls_port)
                with running([client, "-F", config, "dev"], env) as (publisher, _):
                    wait_for_publisher(connect, publisher, "fixture-oauth:1")
                    assert request("before")["structuredContent"] == {"id":"before"}
                    with ThreadPoolExecutor(max_workers=1) as pool:
                        pending = pool.submit(request, "interrupted")
                        assert received.wait(5), "request never reached the publisher"
                        receiver.terminate()
                        receiver.wait(timeout=3)
                        try:
                            outcome = pending.result(timeout=8)
                        except (OSError, http.client.HTTPException, AssertionError):
                            outcome = {"isError":True}
                        assert outcome.get("isError"), outcome
                        assert publisher.poll() is None, "publisher exited during relay outage"
                        with running([daemon, "-F", server], server_env) as (replacement, _):
                            wait_for_listener(replacement, tls_port)
                            wait_for_publisher(connect, publisher, "fixture-oauth:1", wait_seconds=20)
                            release.set()
                            assert request("after")["structuredContent"] == {"id":"after"}
                            assert publisher.poll() is None
                            with count_lock:
                                assert counts == {"before":1,"interrupted":1,"after":1}, counts
        finally:
            release.set()
            upstream.shutdown()
            thread.join()


def verify_mount(connect, token, mount, payload_size=0, upstream_path="/upstream", hold=False):
    path = mount.removeprefix("/mcp").rstrip("/") + "/echo"
    with contextlib.closing(Meta(connect, token)) as shell:
        result = shell.shell("exec " + path + " " + json.dumps({"probe": "x" * payload_size, "hold": hold}))
        if result.get("structuredContent") != {"path": upstream_path, "size": payload_size}:
            raise AssertionError({"mount": mount, "result": result,
                                  "root": shell.shell("ls /"),
                                  "parent": shell.shell("ls " + (path.rsplit("/", 1)[0] or "/"))})


def verify_stdio(connect, token, started, unused):
    assert not started.exists()
    shell = Meta(connect, token)
    try:
        assert not started.exists(), "initializing shell must not start a provider"
        listing = shell.structured("ls /stdio")["entries"]
        assert {entry["name"] for entry in listing} == {"read_note", "code_mode"}
        assert all(entry["kind"] == "file" and int(entry["mode"], 8) & 0o100 for entry in listing)
        assert started.exists()
        descriptor = json.loads(shell.structured("read /stdio/read_note")["text"])
        assert descriptor["inputSchema"]["type"] == "object"
        for _ in range(65):
            assert shell.shell("exec /stdio/read_note")["content"][0]["text"] == "stdio note"
        # Direct provider JSON-RPC is unavailable even though the directory exists.
        status, _, reply = shell.request("tools/call", {"name":"read_note", "arguments":{}})
        assert status != 200 or "error" in reply
        pid = int(started.read_text())
    finally:
        shell.close()
    assert shell.request("tools/list")[0] == 404
    deadline = time.monotonic() + 3
    while True:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            break
        assert time.monotonic() < deadline, "stdio process survived shell deletion"
        time.sleep(0.02)
    assert not unused.exists()


class Meta:
    def __init__(self, connect, token, endpoint="/mcp"):
        self.connect = connect
        # Public MCP has one endpoint. Scoped test sessions enter a directory
        # through shell chroot; a mount path is never a second MCP transport.
        self.endpoint = "/mcp"
        self.headers = {
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        self.next_id = 0
        status, headers, payload = self.request("initialize", {"protocolVersion": "2025-11-25"})
        assert status == 200 and payload["result"]["serverInfo"]["name"] == "ssmcp-filesystem", payload
        verify_brand(payload["result"]["serverInfo"], True)
        self.headers["Mcp-Session-Id"] = headers["Mcp-Session-Id"]
        self.headers["MCP-Protocol-Version"] = payload["result"]["protocolVersion"]
        assert self.request("notifications/initialized", notification=True)[0] == 202
        assert [tool["name"] for tool in self.request("tools/list")[2]["result"]["tools"]] == ["shell", "receive_file"]
        scope = endpoint.removeprefix("/mcp").rstrip("/") or "/"
        if scope != "/":
            self.structured("chroot " + json.dumps({"path": scope}))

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
        result = self.shell(command)
        assert "structuredContent" in result, (command, result)
        return result["structuredContent"]

    def close(self):
        with contextlib.closing(self.connect()) as connection:
            connection.request("DELETE", self.endpoint, headers=self.headers)
            with connection.getresponse() as response:
                assert response.status == 204, response.status


def verify_agent_mail(connect, token, scope, foreign=None):
    with contextlib.closing(Meta(connect, token)) as sender, contextlib.closing(Meta(connect, token)) as peer:
        source = sender.structured("agent whoami")["address"]
        target = peer.structured('agent name {"name":"builder"}')["address"]
        assert source != target and all(re.fullmatch("ag-[0-9a-f]{32}", addr) for addr in (source, target))
        listing = sender.structured("agent list")
        assert listing["address"] == source
        assert any(a["name"] == "builder" and a["address"] == target for a in listing["agents"])
        assert peer.headers["Mcp-Session-Id"] not in json.dumps(listing)
        text = "构建完成 | A && B; read /notes"
        send = "agent send " + json.dumps({"to": target, "text": text})
        if foreign:
            with contextlib.closing(Meta(connect, foreign)) as outsider:
                assert target not in json.dumps(outsider.structured("agent list"))
                assert outsider.shell(send)["isError"]

        receipt = sender.structured(send)
        assert receipt["queued"] and receipt["to"] == target
        for method in ("ping", "tools/list"):
            status, _, reply = peer.request(method)
            assert status == 200 and "result" in reply and receipt["id"] not in json.dumps(reply) and "content" not in reply["result"]
        delivered = peer.shell("ls /_hosts")
        assert delivered["structuredContent"]["entries"] and len(delivered["content"]) == 2, delivered
        inbox = json.loads(delivered["content"][1]["text"])["agent_inbox"]
        assert inbox["address"] == target and inbox["remaining"] == 0 and inbox["untrusted"] is True
        message, = inbox["messages"]
        assert message["from"] == source and message["id"] == receipt["id"] and message["text"] == text
        assert isinstance(message["sent_at"], int)
        assert peer.structured("agent inbox")["agent_inbox"]["messages"] == []

        # Deliver once per outer tool call, never to a pipeline stage or its stdout.
        sender.structured(send)
        program = peer.shell("ls /_hosts && ls /_hosts/default")
        assert not program.get("isError") and "agent_inbox" not in program["structuredContent"]["stdout"]
        assert json.loads(program["content"][1]["text"])["agent_inbox"]["messages"][0]["text"] == text
        sender.structured(send)
        status, _, failed = peer.request("tools/call", {"name": "receive_file", "arguments": {}})
        assert status == 200 and failed["result"]["isError"], failed
        assert json.loads(failed["result"]["content"][1]["text"])["agent_inbox"]["address"] == target

        sent = peer.shell(send)
        assert len(sent["content"]) == 1, sent
        manual = peer.shell("agent inbox")
        assert len(manual["content"]) == 1
        item, = manual["structuredContent"]["agent_inbox"]["messages"]
        assert item["from"] == target and item["id"] == sent["structuredContent"]["id"]
        peer.structured("chroot " + scope)
        assert peer.shell("agent list")["isError"]


def verify_meta_reload(connect, token, config, diagnostics, started, request, upstream):
    original = config.read_text()

    def wait_for_exit(pid):
        deadline = time.monotonic() + 3
        while True:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return
            assert time.monotonic() < deadline, f"stdio process {pid} survived mount removal"
            time.sleep(0.02)

    def reload(contents):
        diagnostics.seek(0)
        previous = diagnostics.read().count(b"reloaded mounts from")
        config.write_text(contents)
        deadline = time.monotonic() + 5
        while True:
            diagnostics.seek(0)
            output = diagnostics.read()
            if output.count(b"reloaded mounts from") > previous:
                return
            assert time.monotonic() < deadline, output.decode()
            time.sleep(0.05)

    shell = Meta(connect, token)
    context = shell.structured("cd /meta/cat/stdio")["context"]
    assert shell.shell("exec read_note")["content"][0]["text"] == "stdio note"
    pid = int(started.read_text())
    http = Meta(connect, token)
    assert http.shell('exec /meta/cat/http/echo {"text":"before reload"}')["content"][0]["text"] == "before reload"
    reload(original + "\n# Preserve filesystem sessions across a comment-only save.\n")
    assert shell.shell("exec read_note")["content"][0]["text"] == "stdio note"
    assert int(started.read_text()) == pid
    caller = Meta(connect, token)
    assert caller.shell(f"resume {context} exec read_note")["content"][0]["text"] == "stdio note"

    added = original.replace("[mounts]\n", '[mounts]\n"/reload-added" = ""\n', 1)
    reload(added)
    assert "reload-added" in {entry["name"] for entry in shell.structured("ls /")["entries"]}
    assert caller.shell(f"resume {context} exec read_note")["content"][0]["text"] == "stdio note"
    assert int(started.read_text()) == pid

    replacement_started = config.parent / "reload-started"
    changed = added.replace('"resource:/codex/stdio"', '"resource:/local/reload-stdio"')
    changed += (f'\n[resources."/local/reload-stdio"]\ncommand = {json.dumps(sys.executable)}\n'
                'args = ["stdio-server.py", "reload-started"]\n')
    reload(changed)
    wait_for_exit(pid)
    assert caller.shell(f"resume {context} exec read_note")["content"][0]["text"] == "stdio note"
    replacement_pid = int(replacement_started.read_text())
    assert replacement_pid != pid

    rotated = changed.replace(
        '/meta-http"\nheaders = { Authorization = "Bearer upstream-token" }',
        '/meta-http"\nheaders = { Authorization = "Bearer rotated-token" }',
    )
    assert rotated != changed
    upstream.meta_token = "rotated-token"
    reload(rotated)
    assert http.shell('exec /meta/cat/http/echo {"text":"rotated"}')["content"][0]["text"] == "rotated"
    upstream.meta_token = "upstream-token"
    reload(changed)
    assert http.shell('exec /meta/cat/http/echo {"text":"restored"}')["content"][0]["text"] == "restored"

    removed = changed.replace('"/meta/cat/http" = "resource:/local/meta-http"\n', "")
    reload(removed)
    assert http.shell('exec /meta/cat/http/echo {"text":"removed"}')["isError"]
    assert caller.shell(f"resume {context} exec read_note")["content"][0]["text"] == "stdio note"
    reload(original)
    wait_for_exit(replacement_pid)
    shell.close()
    caller.close()
    http.close()


def verify_usage_guide(shell, path="/SKILLS.md"):
    expected_bytes = (Path(__file__).resolve().parent.parent / "SKILLS.md").read_bytes()
    expected = expected_bytes.decode("utf-8")
    entry, = shell.structured("ls " + json.dumps({"path": path}))["entries"]
    assert entry["path"] == path and entry["kind"] == "file"
    assert entry["mode"] == "0444"
    assert entry["size"] == len(expected_bytes), (entry["size"], len(expected_bytes))
    result = shell.shell(f"read {path}")
    assert result["content"] == [{"type": "text", "text": expected}]
    assert result["structuredContent"] == {"path": path, "text": expected}, result
    encoded = shell.structured("read " + json.dumps({"path": path, "encoding": "base64"}))
    assert base64.b64decode(encoded["base64"]) == expected_bytes
    page = shell.structured("read " + json.dumps({"path": path, "offset": 1, "limit": 16, "encoding": "base64"}))
    assert base64.b64decode(page["base64"]) == expected_bytes[1:17]
    assert page["next_offset"] == 17 and not page["eof"]
    for verb, fields in (
        ("write", {"text": "changed"}),
        ("append", {"text": "changed"}),
        ("create", {"text": "changed"}),
        ("edit", {"old_text": "SSMCP usage", "new_text": "changed"}),
    ):
        result = shell.shell(verb + " " + json.dumps({"path": path, **fields}))
        assert result["isError"] and any(word in result["content"][0]["text"] for word in ("permission denied", "read-only", "not writable")), result


def verify_embedded_skill_bundle(shell, base="/_skills/ssmcp"):
    directory = Path(__file__).resolve().parent.parent / "skills" / "ssmcp"
    entries = shell.structured("ls " + base)["entries"]
    by_name = {entry["name"]: entry for entry in entries}
    assert set(by_name) == {file.name for file in directory.glob("*.md")}
    for file in directory.glob("*.md"):
        path = base + "/" + file.name
        expected = file.read_bytes()
        entry = by_name[file.name]
        assert entry["path"] == path and entry["mode"] == "0444" and entry["size"] == len(expected)
        assert shell.structured("stat " + path)["size"] == len(expected)
        assert shell.structured("read " + path)["text"] == expected.decode()
        page = shell.structured("read " + json.dumps({"path": path, "encoding": "base64", "offset": 1, "limit": 16}))
        assert base64.b64decode(page["base64"]) == expected[1:17]
        assert page["next_offset"] == 17 and not page["eof"]
        assert shell.shell("write " + json.dumps({"path": path, "text": "bad"}))["isError"]
        assert shell.shell("exec " + path)["isError"]
    assert shell.shell("read " + base + "/missing.md")["isError"]
    assert shell.shell("read " + base + "/SKILL.md/child")["isError"]


def verify_device_files(connect, token, device):
    with contextlib.closing(Meta(connect, token)) as shell:
        verify_usage_guide(shell, f"{device}/SKILLS.md")
        verify_embedded_skill_bundle(shell, f"{device}/_skills/ssmcp")
        assert shell.structured('ls {"path":"/"}') == shell.structured("ls /")
        assert shell.structured('ls {"path":""}') == shell.structured("ls /")
        assert shell.structured("ls " + json.dumps({"path": device})) == shell.structured(f"ls {device}")
        assert shell.structured('ls {"path":"/_hosts"}') == shell.structured("ls /_hosts")
        status, _, message = shell.request("tools/call", {"name":"shell", "arguments":{"command":"ls /"},
                                                       "_meta":{"ssmcp.dev/terminal":"text"}})
        compact = message["result"]
        assert status == 200 and "structuredContent" not in compact
        assert "_hosts/" in compact["content"][0]["text"].splitlines(), compact
        assert shell.structured("ls /")["entries"]
        assert shell.shell('ls {"path":"/_hosts","unexpected":true}')["isError"]
        note = f"{device}/native-files/device notes.txt"
        for verb, fields, status in (
            ("create", {"text": "first"}, "created"),
            ("edit", {"old_text": "first", "new_text": "second"}, "edited"),
            ("write", {"text": "final"}, "written"),
        ):
            result = shell.structured(verb + " " + json.dumps({"path": note, **fields}))
            assert result == {"path": note, "status": status}, result
        result = shell.shell("read " + json.dumps({"path": note}))
        assert result["content"] == [{"type": "text", "text": "final"}]
        assert result["structuredContent"] == {"path": note, "text": "final"}
        assert shell.shell("read " + json.dumps({"path": note, "unexpected": True}))["isError"]
        assert shell.shell("create " + json.dumps({"path": note, "text": "overwrite"}))["isError"]
        binary = f"{device}/native-files/device binary"
        shell.structured("create " + json.dumps({"path": binary, "base64": "AP8="}))
        assert shell.structured("read " + json.dumps({"path": binary, "encoding": "base64"})) == {
            "path": binary, "base64": "AP8=",
        }
        stream = f"{device}/native-files/incremental.txt"
        shell.structured("create " + json.dumps({"path": stream, "text": "A你"}))
        receipt = shell.structured("append " + json.dumps({"path": stream, "text": "B🙂"}))
        assert receipt["status"] == "appended" and receipt["bytes_written"] == 5
        page = shell.structured("read " + json.dumps({"path": stream, "offset": 0, "limit": 3}))
        assert page["text"] == "A" and page["next_offset"] == 1 and not page["eof"]
        page = shell.structured("read " + json.dumps({"path": stream, "offset": 1, "limit": 16}))
        assert page["text"] == "你B🙂" and page["next_offset"] == 9 and page["eof"]
        readonly = f"{device}/read-only/text notes.txt"
        assert shell.shell("append " + json.dumps({"path": readonly, "text": "denied"}))["isError"]
        assert shell.shell("write " + json.dumps({"path": readonly, "text": "denied"}))["isError"]

    for verb in ("cd", "chroot"):
        with contextlib.closing(Meta(connect, token)) as constructor:
            selected = constructor.structured(verb + " " + json.dumps({"path": f"{device}/native-files"}))
            context = selected["context"]
            assert context.startswith(device.rsplit("/", 1)[-1] + ":")
        with contextlib.closing(Meta(connect, token)) as caller:
            result = caller.shell(f"resume {context} read " + json.dumps({"path": "device notes.txt"}))
            local = "/device notes.txt" if verb == "chroot" else "/native-files/device notes.txt"
            assert result["structuredContent"] == {"path": local, "text": "final"}
            assert result["content"] == [{"type": "text", "text": "final"}]
            assert caller.structured(f"resume {context} cd .")["context"] == context
            if verb == "chroot":
                assert caller.structured(f"resume {context} ls ..")["path"] == "/"
                assert caller.shell(f"resume {context} read ../SKILLS.md")["isError"]


def verify_native_files(connect, token, folder, outside):
    shell = Meta(connect, token)
    entries = {item["name"]: item for item in shell.structured("ls")["entries"]}
    assert entries["native-files"]["kind"] == "directory"
    assert entries["native-note"]["kind"] == "file"
    assert entries["meta"]["kind"] == "directory"
    assert entries["$$skills"]["kind"] == "directory"
    assert entries["$x-skill"]["kind"] == "directory"
    assert all(entry["kind"] in ("file", "directory") and "resourceType" not in entry for entry in entries.values())
    files = {item["name"]: item for item in shell.structured("ls /native-files")["entries"]}
    assert files["nested"]["kind"] == "directory"
    assert "outside-link" not in files
    assert len(files["text notes.txt"]["mode"]) == 4
    assert files["text notes.txt"]["modifiedAt"] > 0
    assert files["text notes.txt"]["size"] == len("original")
    assert shell.structured('read {"path":"/native-files/text notes.txt"}')["text"] == "original"
    assert shell.structured('edit {"path":"/native-note","old_text":"gin","new_text":"XYZ"}')["status"] == "edited"
    assert (folder / "text notes.txt").read_text() == "oriXYZal"
    assert shell.structured("read /native-note")["text"] == "oriXYZal"
    assert shell.structured('write {"path":"/native-note","text":"top / aaaa / bottom"}')["status"] == "written"
    for old_text in ("missing", "aaa", ""):
        command = "edit " + json.dumps({"path": "/native-note", "old_text": old_text, "new_text": "bad"})
        assert shell.shell(command)["isError"], command
    assert shell.shell('edit {"path":"/native-note","text":"old write syntax"}')["isError"]
    assert shell.structured("read /native-note")["text"] == "top / aaaa / bottom"
    assert shell.structured('edit {"path":"/native-note","old_text":" / aaaa","new_text":""}')["status"] == "edited"
    assert shell.structured("read /native-note")["text"] == "top / bottom"
    assert shell.structured('create {"path":"/native-files/nested/新文件.txt","text":"new"}')["status"] == "created"
    assert (folder / "nested" / "新文件.txt").read_text() == "new"
    assert shell.structured('create {"path":"/native-files/binary","base64":"AP8="}')["status"] == "created"
    assert shell.structured('read {"path":"/native-files/binary","encoding":"base64"}')["base64"] == "AP8="
    assert (folder / "binary").read_bytes() == b"\x00\xff"
    for command in (
        'create {"path":"/native-files/nested/新文件.txt","text":"overwrite"}',
        'edit {"path":"/native-files/does-not-exist","old_text":"original","new_text":"new"}',
        'create {"path":"/native-files/outside-dir/escape.txt","text":"new"}',
        'edit {"path":"/read-only/text notes.txt","old_text":"original","new_text":"overwrite"}',
        'edit {"path":"/native-files/outside-link","old_text":"original","new_text":"overwrite"}',
        'edit {"path":"/native-files/binary","old_text":"x","new_text":"y"}',
        'append {"path":"/native-files/outside-link","text":"bad"}',
        'append {"path":"/read-only/text notes.txt","text":"bad"}',
        'append {"path":"/native-files/missing","text":"bad"}',
        'read {"path":"/native-files/outside-link","offset":0,"limit":16}',
        'read /native-files/outside-link',
        'read /native-files/../outside.txt',
    ):
        assert shell.shell(command)["isError"], command
    assert (folder / "nested" / "新文件.txt").read_text() == "new"
    assert outside.read_text() == "Outside the skill directory\n"
    assert not (outside.parent / "escape.txt").exists()

    direct = Meta(connect, token, "/mcp/native-files")
    assert direct.structured("cd /nested")["cwd"] == "/nested"
    assert direct.structured('read {"path":"新文件.txt"}')["text"] == "new"
    assert direct.structured("cd ../..")["cwd"] == "/"
    direct.close()
    shell.close()


def verify_meta(connect, token, started):
    shell = Meta(connect, token)
    assert "chroot" in shell.shell("help")["content"][0]["text"]
    parent = shell.structured("ls /meta")["entries"]
    assert [(entry["name"], entry["kind"]) for entry in parent] == [("cat", "directory"), ("empty", "directory")]
    with contextlib.closing(Meta(connect, token, "/mcp/meta/empty/")) as empty:
        assert empty.structured("ls")["entries"] == []
    nested = Meta(connect, token, "/mcp/meta/cat")
    assert [entry["name"] for entry in nested.structured("ls")["entries"]] == ["http", "stdio"]
    with contextlib.closing(connect()) as connection:
        connection.request("POST", "/mcp/meta/cat", '{"jsonrpc":"2.0","id":1,"method":"ping"}', nested.headers)
        with connection.getresponse() as response:
            assert response.status == 404
    assert shell.structured("cd /meta/cat")["cwd"] == "/meta/cat"
    assert shell.structured("cd ..")["cwd"] == "/meta"
    assert shell.structured("cd")["cwd"] == "/"
    assert shell.structured("chroot /meta/cat")["cwd"] == "/"
    assert shell.structured("cd ../..")["cwd"] == "/"
    assert shell.structured("ls ../../")["entries"][0]["path"] == "/http"
    assert shell.shell("exec /notes")["isError"]
    tools = shell.structured("ls stdio")["entries"]
    assert {entry["name"] for entry in tools} == {"read_note", "code_mode"}
    assert all(entry["kind"] == "file" for entry in tools)
    expect = {"content": [{"type":"text", "text":"nested input"}]}
    for _ in range(65):
        assert shell.shell('exec stdio/code_mode {"code":"nested input"}') == expect
    pid = int(started.read_text())
    assert shell.shell("exec unknown")["isError"]
    assert shell.shell('exec stdio/code_mode {"code":"nested input"}') == expect
    assert shell.shell('exec http/echo {"text":"HTTP tool"}')["content"][0]["text"] == "HTTP tool"
    os.kill(pid, 0)  # Accessing another file does not implicitly discard this provider.
    for obsolete in ("exec", "enter http", "call echo"):
        assert shell.shell(obsolete)["isError"]
    shell.close()
    nested.close()


def verify_direct_call(connect, token, started):
    for failed in (False, True):
        with contextlib.closing(Meta(connect, token)) as shell:
            expected = {
                "content":[{"type":"text", "text":"fresh direct execution"}],
                "structuredContent":{"path":"/unchanged", "context":"c"*32},
                "isError":failed, "_meta":{"unchanged":True},
            }
            command = "exec /meta/cat/http/echo " + json.dumps({"result":expected})
            assert shell.shell(command) == expected
            assert "active" not in shell.structured("pwd")
            assert shell.shell('exec echo {"text":"no implicit directory"}')["isError"]
    shell = Meta(connect, token)
    nested = Meta(connect, token, "/mcp/meta/cat")
    try:
        empty = {"content":[{"type":"text", "text":""}]}
        assert shell.shell("exec /meta/cat/http/echo") == empty
        assert shell.shell("exec /meta/cat/stdio/read_note") == {"content":[{"type":"text","text":"stdio note"}]}
        for command in (
            "exec /meta/cat/http/echo []", "exec /meta/cat/http/echo {",
            "exec /missing/echo {}", "exec /meta {}", "exec /native-note {}",
            "call /meta/cat/http echo {}", "enter /meta/cat/http",
        ):
            assert shell.shell(command)["isError"], command
        for scoped in (shell, nested):
            if scoped is shell:
                shell.structured("chroot /meta/cat")
            assert scoped.shell('exec /http/echo {"text":"scoped"}') == {"content":[{"type":"text","text":"scoped"}]}
            assert scoped.shell("exec /../../notes/read_note")["isError"]
    finally:
        nested.close()
        shell.close()


def verify_cli(connect, token, request, programs):
    root = Meta(connect, token)
    entries = {entry["name"]:entry for entry in root.structured("ls /bin")["entries"]}
    assert set(programs) <= entries.keys()
    for mount, (program, args) in programs.items():
        assert entries[mount]["kind"] == "file" and int(entries[mount]["mode"],8) & 0o100
        invocation = json.dumps({"args":args})
        result = root.shell(f"exec /bin/{mount} {invocation}")
        assert result.get("structuredContent") == {"stdout":"cli;$HOME","stderr":"","exitCode":0}, (mount,program,result)
        # A file has no public child MCP tool to invoke around its x check.
        status, _, body = request("POST", f"/mcp/bin/{mount}",
            headers={"Authorization":f"Bearer {token}","Content-Type":"application/json"},
            body=json.dumps({"jsonrpc":"2.0","id":1,"method":"tools/call",
                             "params":{"name":Path(program).name,"arguments":{"args":[]}}}))
        assert status != 200 or "error" in json.loads(body), (status,body)
    root.close()

    mount = "bash" if "bash" in programs else next(iter(programs))
    _, args = programs[mount]
    constructor = Meta(connect, token)
    context = constructor.structured("cd /bin")["context"]
    constructor.close()
    assert constructor.request("ping")[0] == 404
    caller = Meta(connect, token)
    command = f"exec {mount} " + json.dumps({"args":args})
    assert caller.shell(command)["isError"]
    assert caller.shell(f"resume {context} {command}")["structuredContent"]["stdout"] == "cli;$HOME"
    child = caller.structured(f"resume {context} cd /meta/empty")
    assert child["cwd"] == "/meta/empty" and "active" not in child
    assert child["context"] == context
    assert caller.structured(f"resume {context} cd /bin")["context"] == context
    assert caller.shell(f"resume {context} {command}")["structuredContent"]["stdout"] == "cli;$HOME"
    assert caller.shell(f"resume {context} exit")["isError"]
    assert caller.shell(f"resume {'0'*32} {command}")["isError"]
    nested = Meta(connect, token, "/mcp/meta/cat")
    assert nested.shell(f"resume {context} {command}")["isError"]
    nested.close()
    caller.close()


def verify_skill(connect, token, request):
    with contextlib.closing(Meta(connect, token)) as root:
        assert root.structured("stat /$x-skill")["kind"] == "directory"
        assert root.structured("read /$x-skill/SKILL.md")["text"] == "# Example skill\n"
        assert root.structured("read /$x-skill/notes.txt")["text"] == "Skill notes\n"
        for command in ("read /$x-skill/../outside.txt", "read /$x-skill/outside-link", "exec /$x-skill"):
            assert root.shell(command)["isError"]
        assert {entry["name"] for entry in root.structured("ls /$$skills")["entries"]} == {
            ".hidden", "collision", "empty", "x-skill",
        }
        assert root.structured("read /$$skills/x-skill/SKILL.md")["text"] == "# Example skill\n"
        assert root.structured("read /$$skills/collision/SKILL.md")["text"] == "# First skill\n"
        assert root.structured("read /$$skills/.hidden/SKILL.md")["text"] == "# Hidden skill\n"


def verify_meter(binary, client, daemon, scratch, server, config, env, connect, tls_port, cert):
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

    default_guide = Path(__file__).resolve().parent.parent / "SKILLS.md"
    metered_env.update(SSMCP_SKILLS_DEFAULT=str(default_guide),
                       SSMCP_SKILLS_FILE=str(scratch / "meter-data" / "SKILLS.md"))

    def fresh_token(kind, account, secret):
        payload = f"{kind}.{account}.{int(time.time()) + 600}"
        tag = hmac.digest(secret.encode(), payload.encode(), "sha256")
        return f"{payload}.{base64.urlsafe_b64encode(tag).decode().rstrip('=')}"

    upstream_connect = connect
    origin = f"https://localhost:{tls_port}"

    def connect():
        return oauth_fixture_connection(upstream_connect(), token_key, origin)

    def wait_for_account_publisher(process, token, prefix="/mcp"):
        expected = "/_hosts/default" if prefix == "/mcp" else prefix.removeprefix("/mcp")
        deadline = time.monotonic() + 5
        catalog = Meta(connect, token)
        try:
            while process.poll() is None and time.monotonic() < deadline:
                if any(entry.get("path") == expected
                       for entry in catalog.structured("ls /_hosts")["entries"]):
                    return
                time.sleep(0.03)
            raise AssertionError("account publisher unavailable")
        finally:
            catalog.close()

    def publisher_credentials(subject, username):
        state = (scratch / f"meter-oauth-{subject}-{username}").resolve()
        seed_publisher(state, token_key, subject, origin, username, cert)
        return dict(env, XDG_STATE_HOME=str(state))

    def request(connection, method, path, headers=None, body=None):
        with contextlib.closing(connection) as conn:
            conn.request(method, path, headers=headers or {}, body=body)
            with conn.getresponse() as response:
                return response.status, response.read()

    def local():
        return http.client.HTTPConnection("127.0.0.1", meter_port, timeout=7)

    account = "github-123"
    browser = fresh_token("gh-web1", account, session_key)
    old_client, old_refresh = stage_legacy_oauth(scratch, f"https://localhost:{tls_port}")
    period = time.strftime("%Y-%m", time.gmtime())
    fixture_ledger = scratch / "meter-data" / "traffic.jsonl"
    fixture_ledger.write_text(
        json.dumps({"type": "snapshot", "version": 2, "state": {"periods": {}, "orders": {}}}) + "\n"
        + json.dumps({"type": "paid", "order_id": "publisher-paid-fixture", "grant": {
            "subject": "321", "period": period, "bytes": 4096,
        }}) + "\n"
    )
    fixture_ledger.chmod(0o600)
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
        status, admin = request(local(), "GET", "/account/admin", web)
        assert status == 200 and b"/account/admin/skills" in admin
        editor_path = "/account/admin/skills"
        status, editor = request(local(), "GET", editor_path, web)
        assert status == 200
        revision = re.search(rb'name="revision" value="([0-9a-f]{64})"', editor)[1].decode()
        guide = "# Site guide\n\nUpdated from the administrator page.\n"
        edit = {"markdown": guide, "revision": revision}
        assert request(local(), "GET", editor_path)[0] == 401
        assert request(local(), "GET", editor_path, normal)[0] == 403
        assert submit(editor_path, edit, normal)[0] == 403
        assert submit(editor_path, edit, dict(web, Origin="https://other.invalid"))[0] == 403
        assert request(local(), "GET", "/SKILLS.md") == (200, default_guide.read_bytes())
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
        free_budget = 16384
        assert submit("/account/admin/users/789/quota", {"bytes": str(free_budget)})[0] == 303
        assert str(free_budget).encode() in request(local(), "GET", "/account", normal)[1]
        assert submit("/account/admin/users/789/ban", {"banned": "yes"})[0] == 303
        assert submit("/account/admin/users/789/ban", {"banned": "no"})[0] == 303

        assert request(local(), "POST", "/account/token", web)[0] == 404
        token = "fixture-oauth:123"
        bearer = {"Authorization": f"Bearer {token}"}
        internal = {"Authorization": "Bearer " + oauth_fixture(token_key, "123", "mcp", origin + "/mcp")}
        reserve_headers = dict(internal, **{"X-Meter-Key": usage_key, "Content-Type": "application/json"})
        assert request(local(), "POST", "/internal/reserve", internal, b"{}")[0] in (401, 415)
        authorized = json.dumps({"uploaded": True, "bytes": 0})
        assert request(local(), "POST", "/internal/reserve", reserve_headers, authorized)[0] == 204
        denied = dict(reserve_headers, Authorization="Bearer " + oauth_fixture(token_key, "456", "mcp", origin + "/mcp"))
        assert request(local(), "POST", "/internal/reserve", denied, authorized)[0] == 401
        publisher_file = scratch / "github-publisher.toml"
        publisher_file.write_text(config.read_text().replace("github-1@localhost", "fixture-admin@localhost"))
        publisher_env = publisher_credentials("123", "fixture-admin")
        with running([daemon, "-F", settings], metered_env) as (process, _):
            wait_for_listener(process, tls_port)
            assert request(connect(), "GET", "/mcp")[0] == 401
            offline = Meta(connect, token)
            assert offline.structured("ls /_hosts")["entries"] == []
            verify_usage_guide(offline)
            verify_usage_guide(offline, "/AGENTS.md")
            assert offline.structured("read /_users/me/AGENTS.md")["text"] == ""
            verify_embedded_skill_bundle(offline)
            # Explicit server override is authoritative; no fallback topic is
            # mixed into it. All files here belong to the disposable test Meter.
            override = scratch / "meter-data" / "contexts" / "server" / "skills" / "ssmcp" / "SKILL.md"
            override.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            override.write_text("# Custom server skill\n")
            try:
                assert offline.structured("read /_skills/ssmcp/SKILL.md")["text"] == "# Custom server skill\n"
                assert [entry["name"] for entry in offline.structured("ls /_skills/ssmcp")["entries"]] == ["SKILL.md"]
                assert offline.shell("read /_skills/ssmcp/shell-basics.md")["isError"]
            finally:
                override.unlink()
                override.parent.rmdir()
            assert offline.structured("read /_skills/ssmcp/SKILL.md")["text"] == (Path(__file__).resolve().parent.parent / "skills/ssmcp/SKILL.md").read_text()
            assert offline.shell("read /_users/me/_skills/ssmcp/shell-basics.md")["isError"]
            assert offline.shell('write {"path":"/_users/me/AGENTS.md","text":"no"}')["isError"]
            assert submit(editor_path, edit)[0] == 303
            assert request(local(), "GET", "/SKILLS.md") == (200, guide.encode())
            assert offline.structured("read /SKILLS.md")["text"] == guide
            assert offline.structured("ls /SKILLS.md")["entries"][0]["size"] == len(guide.encode())
            assert submit(editor_path, dict(edit, markdown="# Stale edit"))[0] == 409
            assert offline.structured("read /SKILLS.md")["text"] == guide
            offline.close()
            verify_mcp_oauth(connect, local, origin, web, old_client, old_refresh)
            foreign_headers = dict(reserve_headers, Authorization="Bearer " + oauth_fixture(token_key, "789", "publish", origin + "/tunnel/fixture-admin"))
            ownership = json.dumps({"uploaded": True, "bytes": 0, "username": "fixture-admin"})
            assert request(local(), "POST", "/internal/reserve", foreign_headers, ownership)[0] == 403
            foreign = publisher_credentials("789", "fixture-admin")
            rejected = subprocess.run([client, "-F", publisher_file, "dev"], env=foreign, timeout=6, capture_output=True)
            assert rejected.returncode and b"403" in rejected.stderr
            with running([client, "-F", publisher_file, "dev"], publisher_env) as (publisher, _):
                wait_for_account_publisher(publisher, token)
                verify_agent_mail(connect, token, "/_hosts/default")
                with contextlib.closing(Meta(connect, token)) as shell:
                    assert shell.structured("read /_hosts/default/SKILLS.md")["text"] == guide
                    assert shell.structured("read /AGENTS.md")["text"] == guide
                    assert shell.structured("read /_hosts/default/AGENTS.md")["text"] == ""
                    assert shell.shell("read /_hosts/missing/AGENTS.md")["isError"]
                    # Live web changes must be visible without reconnecting or mixing scopes.
                    def save_document(path, markdown):
                        route = "/account/context"
                        status, page = request(local(), "GET", route + "?" + urlencode({"path": path}), web)
                        assert status == 200, (path, status)
                        previous = re.search(rb'name="revision" value="([0-9a-f]{64})"', page)[1].decode()
                        fields = dict(path=path, markdown=markdown, revision=previous, action="save")
                        assert submit(route, fields)[0] == 303

                    for base, body in (("/_users/me", "账号"), ("/_hosts/default", "设备")):
                        path = base + "/AGENTS.md"
                        save_document(path, body)
                        assert shell.structured("read " + path)["text"] == body
                        assert shell.structured("read " + base + "/SKILLS.md")["text"] == body
                        assert shell.structured("stat " + path)["size"] == len(body.encode())
                        names = [node["name"] for node in shell.structured("ls " + base)["entries"]]
                        assert names.count("AGENTS.md") == names.count("_skills") == 1
                        assert "SKILLS.md" not in names
                        skill = base + "/_skills/demo/SKILL.md"
                        save_document(skill, body + "技能")
                        assert shell.structured("read " + skill)["text"] == body + "技能"
                        assert shell.structured("ls " + base + "/_skills")["entries"][0]["name"] == "demo"
                        assert shell.shell("exec " + skill)["isError"]
                    assert shell.structured("read /AGENTS.md")["text"] == guide
                    assert shell.structured("read /_users/me/AGENTS.md")["text"] == "账号"
                    assert shell.structured("read /_host/AGENTS.md")["text"] == "设备"
                    assert shell.structured("cd /_users/me/_skills/demo")["cwd"].endswith("/demo")
                    assert shell.structured("read SKILL.md")["text"] == "账号技能"
                    assert shell.structured("chroot /_hosts/default")["root"] == "/_hosts/default"
                    assert shell.structured("read /AGENTS.md")["text"] == "设备"
                    assert shell.shell("read /_users/me/AGENTS.md")["isError"]
                verify_mount(connect, token, "/mcp/notes", 128)
                with running([client, "-F", publisher_file, "dev"], publisher_env) as (secondary, _):
                    edge_endpoint = automatic_endpoint(connect, secondary, token)
                    wait_for_account_publisher(secondary, token, edge_endpoint)
                    verify_mount(connect, token, f"{edge_endpoint}/notes", 128)
                    account_root = Meta(connect, token)
                    try:
                        assert {entry["path"] for entry in account_root.structured("ls /_hosts")["entries"]} == {
                            "/_hosts/default", edge_endpoint.removeprefix("/mcp"),
                        }
                    finally:
                        account_root.close()
                    nested = Meta(connect, token, f"{edge_endpoint}/meta/cat")
                    entries = nested.structured("ls")["entries"]
                    assert any(entry["name"] == "http" and entry["kind"] == "directory" for entry in entries)
                    nested.close()

                manual = fresh_token("gh1", "github-123", token_key)
                assert request(connect(), "GET", "/mcp", {"Authorization": f"Bearer {manual}"})[0] == 401

                for subject, username in (("789", "fixture-rename"), ("321", "github-321")):
                    own_token = "fixture-oauth:" + subject
                    own_env = publisher_credentials(subject, username)
                    one = scratch / f"publisher-{subject}.toml"
                    one.write_text(config.read_text().replace("github-1@localhost", f"{username}@localhost"))
                    with running([client, "-F", one, "dev"], own_env) as (first, _):
                        wait_for_account_publisher(first, own_token)
                        with running([client, "-F", one, "dev"], own_env) as (second, _):
                            endpoint = automatic_endpoint(connect, second, own_token)
                            wait_for_account_publisher(second, own_token, endpoint)
                            verify_mount(connect, own_token, f"{endpoint}/notes", 128)
                            verify_mount(connect, own_token, "/mcp/notes", 128)
                            if subject == "789":
                                with contextlib.ExitStack() as devices:
                                    extras = [
                                        devices.enter_context(running([client, "-F", one, "dev"], own_env))
                                        for _ in range(8)
                                    ]
                                    catalog = Meta(connect, own_token, "/mcp/_hosts")
                                    devices.callback(catalog.close)
                                    deadline = time.monotonic() + 10
                                    for extra, logs in extras:
                                        while True:
                                            assert extra.poll() is None
                                            logs.seek(0)
                                            if b" -> https://" in logs.read():
                                                break
                                            assert time.monotonic() < deadline, "ten free-account devices did not connect"
                                            time.sleep(0.05)
                                    assert len(catalog.structured("ls")["entries"]) == 10
                _, account_page = request(local(), "GET", "/account", normal)
                remaining = re.search("剩余 ([0-9]+) 字节".encode(), account_page)
                assert remaining and 0 < int(remaining[1]) < free_budget
                free_headers = dict(reserve_headers, Authorization="Bearer " + oauth_fixture(
                    token_key, "789", "mcp", origin + "/mcp"))
                over_budget = json.dumps({"uploaded": True, "bytes": free_budget + 1})
                assert request(local(), "POST", "/internal/reserve", free_headers, over_budget)[0] == 402
                traffic = (scratch / "meter-data" / "traffic.jsonl").read_text()
                assert '"uploaded_bytes":' in traffic and '"downloaded_bytes":' in traffic
                assert request(connect(), "GET", "/account")[0] == 404
                billing.terminate()
                billing.wait(timeout=5)
                assert request(connect(), "GET", "/mcp", bearer)[0] == 503
    with running([binary, meter_settings], metered_env) as (reopened, _):
        wait_for_listener(reopened, meter_port)
        response, body = request(local(), "GET", "/account/settings", web)
        assert response == 200 and b"fixture-admin" in body and b"&lt;private-welcome&gt;" in body
        assert b"&lt;global-notice&gt;" in request(local(), "GET", "/")[1]
        assert request(local(), "GET", "/SKILLS.md") == (200, guide.encode())
        assert remaining[0] in request(local(), "GET", "/account", normal)[1]
    print("PASS Meter settings, account administration, announcements, publisher alias, and metering")


def stage_legacy_oauth(scratch, origin):
    state = scratch / "meter-data"
    state.mkdir(mode=0o700)
    lock = state / "accounts.lock"
    lock.touch(mode=0o600)
    registry = scratch / "old-clients.toml"
    client = "client_" + "C" * 43
    refresh = "rt_" + "R" * 43
    expires = int(time.time()) + 400
    registry.write_text(f'version = 1\nissuer = "{origin}"\n[clients."{client}"]\n'
                        f'method = "none"\nrefresh = true\nexpires_unix = {expires}\n')
    registry.chmod(0o600)
    Path(f"{registry}.lock").touch(mode=0o600)
    old = Path(f"{registry}.grants.json")
    family = [2] * 32
    old.write_text(json.dumps({
        "version": 1, "issuer": origin,
        "families": [{"key": family, "resource": origin + "/mcp", "provider": "github",
                      "subject": "123", "client_id": client, "expires_at_ms": expires * 1000,
                      "absolute_expires_at_ms": expires * 1000}],
        "refresh": [{"key": list(hashlib.sha256(refresh.encode()).digest()), "family": family,
                     "used": False, "expires_at_ms": expires * 1000},
                    {"key": [7] * 32, "family": family, "used": True, "expires_at_ms": expires * 1000}],
    }))
    old.chmod(0o600)
    tool = Path(__file__).resolve().parents[1] / "scripts/import-legacy-mcp-oauth.py"
    argv = [sys.executable, tool, "--registry", registry, "--state-dir", state, "--issuer", origin]
    migrated = subprocess.run(argv, check=True, capture_output=True, text=True)
    assert "Imported 1" in migrated.stdout
    assert subprocess.run(argv, capture_output=True).returncode != 0
    return client, refresh


def verify_mcp_oauth(connect, local, origin, web, old_client, old_refresh):
    def exchange(connection, method, path, body=None, headers=None):
        with contextlib.closing(connection) as client:
            client.request(method, path, body, headers or {})
            with client.getresponse() as response:
                return response.status, response.headers, response.read()

    def form(path, fields, headers=None):
        request_headers = {"Content-Type": "application/x-www-form-urlencoded"}
        request_headers.update(headers or {})
        return exchange(local(), "POST", path, urlencode(fields), request_headers)

    def register(metadata):
        return exchange(local(), "POST", "/oauth/register", json.dumps(metadata),
                        {"Content-Type": "application/json"})

    def failed(response, error, status=400):
        assert response[0] == status, response
        assert json.loads(response[2])["error"] == error, response
        if status == 401:
            assert response[1]["WWW-Authenticate"].startswith("Basic ")

    resource = origin + "/mcp"
    resource_metadata = "/.well-known/oauth-protected-resource/mcp"
    status, headers, _ = exchange(connect(), "GET", "/mcp")
    assert status == 401
    assert headers["WWW-Authenticate"] == f'Bearer resource_metadata="{origin}{resource_metadata}", scope="mcp"'
    status, _, body = exchange(local(), "GET", resource_metadata)
    assert status == 200 and json.loads(body)["authorization_servers"] == [origin]
    status, _, body = exchange(local(), "GET", "/.well-known/oauth-authorization-server")
    assert status == 200 and json.loads(body)["code_challenge_methods_supported"] == ["S256"]
    assert set(json.loads(body)["token_endpoint_auth_methods_supported"]) == {
        "none", "client_secret_basic", "client_secret_post"}

    callbacks = [f"https://oauth-redirect{environment}.googleusercontent.com/{path}/fixture-ssmcp"
                 for environment in ("", "-sandbox", "-test") for path in ("r", "a")]
    for metadata, error in [
        ({"redirect_uris": []}, "invalid_client_metadata"),
        ({"redirect_uris": callbacks, "token_endpoint_auth_method": "private_key_jwt"}, "invalid_client_metadata"),
        ({"redirect_uris": ["https://client.example/callback#fragment"]}, "invalid_redirect_uri"),
        ({"redirect_uris": ["http://client.example/callback"]}, "invalid_redirect_uri"),
        ({"redirect_uris": ["https://client.example/" + "x" * 480] * 8}, "invalid_client_metadata"),
        ({"redirect_uris": "https://client.example/callback"}, "invalid_client_metadata"),
        ({}, "invalid_client_metadata"),
    ]:
        failed(register(metadata), error)
    failed(exchange(local(), "POST", "/oauth/register", "{",
                    {"Content-Type": "application/json"}), "invalid_client_metadata")
    failed(exchange(local(), "POST", "/oauth/token",
                    "grant_type=refresh_token&client_id=one&client_id=two",
                    {"Content-Type": "application/x-www-form-urlencoded"}), "invalid_request")

    for requested_method, state_size in (("none", 1112), ("client_secret_basic", 2048),
                                         ("client_secret_post", 4096), (None, 1400)):
        method = requested_method or "client_secret_basic"
        metadata = {"client_name": "Gemini fixture", "redirect_uris": callbacks,
                    "application_type": "web", "x_fixture": {"nested": [1, 2]}}
        if requested_method is not None:
            metadata["token_endpoint_auth_method"] = requested_method
        status, headers, body = register(metadata)
        assert status == 201, body
        registered = json.loads(body)
        client_id, secret = registered["client_id"], registered.get("client_secret")
        assert registered["redirect_uris"] == callbacks
        assert registered["token_endpoint_auth_method"] == method
        assert len(client_id) <= 4096 and headers["Pragma"] == "no-cache"
        assert "no-store" in headers["Cache-Control"]
        record = json.loads(base64.urlsafe_b64decode(client_id.split(".")[1] + "==="))
        if method == "none":
            assert secret is None and "secret_hash" not in record
        else:
            assert len(secret) == 43 and registered["client_secret_expires_at"] > registered["client_id_issued_at"]
            assert secret not in json.dumps(record) and record["secret_hash"]
        status, _, body = register(dict(metadata, client_name="Different fixture client"))
        assert status == 201
        other = json.loads(body)
        assert other["client_id"] != client_id
        if secret:
            assert other["client_secret"] != secret

        def token(fields, auth_method=method, token_secret=secret, token_id=client_id, extra=None):
            values, request_headers = dict(fields), {}
            if auth_method == "client_secret_basic":
                credentials = urlencode({"id": token_id})[3:] + ":" + urlencode({"secret": token_secret})[7:]
                request_headers["Authorization"] = "bAsIc " + base64.b64encode(credentials.encode()).decode()
            else:
                values["client_id"] = token_id
                if auth_method == "client_secret_post":
                    values["client_secret"] = token_secret
            values.update(extra or {})
            return form("/oauth/token", values, request_headers)

        verifier = "v" * 64
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
        state = "s" * (state_size - 8) + "+/&?=% a"
        parameters = {"client_id": client_id, "response_type": "code", "state": state,
                      "code_challenge": challenge, "code_challenge_method": "S256",
                      "resource": resource, "scope": "mcp"}
        for invalid in ({"state": ""}, {"state": "s" * 4097}, {"state": "state\n"},
                        {"state": "state\x00"}, {"code_challenge_method": "plain"},
                        {"code_challenge": "x" * 42}):
            auth_query = urlencode(dict(parameters, redirect_uri=callbacks[0], **invalid))
            failed(exchange(local(), "GET", f"/oauth/authorize?{auth_query}", headers=web),
                   "invalid_request")
        for callback in callbacks:
            auth_query = urlencode(dict(parameters, redirect_uri=callback))
            status, headers, _ = exchange(local(), "GET", f"/oauth/authorize?{auth_query}", headers=web)
            assert status == 303 and headers["Location"] == "/oauth/consent"
        flow = headers["Set-Cookie"].split(";", 1)[0]
        failed(exchange(local(), "GET", "/oauth/authorize?" + urlencode(
            dict(parameters, redirect_uri="https://oauth-redirect-test.googleusercontent.com/a/other")),
            headers=web), "invalid_client")
        status, headers, _ = exchange(local(), "GET", f"/oauth/authorize?{auth_query}")
        assert status == 303 and headers["Location"] == "/oauth/github"
        browser = dict(web, Cookie=f"{web['Cookie']}; {flow}")
        status, headers, _ = exchange(local(), "GET", "/oauth/consent", headers=browser)
        assert status == 200 and headers["Referrer-Policy"] == "same-origin"
        assert f"form-action 'self' https://{urlsplit(callback).netloc};" in headers["Content-Security-Policy"]
        browser["Content-Type"] = "application/x-www-form-urlencoded"
        status, headers, body = exchange(local(), "POST", "/oauth/consent",
                                         urlencode({"flow": flow.split("=", 1)[1]}), browser)
        assert status == 303, (status, body)
        query = parse_qs(urlsplit(headers["Location"]).query)
        assert query["state"] == [state]

        values = {"grant_type": "authorization_code", "code": query["code"][0],
                  "redirect_uri": callback, "code_verifier": verifier, "resource": resource}
        if secret:
            failed(token(values, auth_method="none"), "invalid_client")
            failed(token(values, token_secret="x" * 43), "invalid_client",
                   401 if method == "client_secret_basic" else 400)
            failed(token(values, token_secret=other["client_secret"]), "invalid_client",
                   401 if method == "client_secret_basic" else 400)
            alternate = "client_secret_post" if method == "client_secret_basic" else "client_secret_basic"
            failed(token(values, auth_method=alternate), "invalid_client",
                   401 if alternate == "client_secret_basic" else 400)
        else:
            failed(token(values, auth_method="client_secret_post", token_secret="x" * 43), "invalid_client")
        failed(token(values, auth_method="client_secret_basic", token_secret=secret or "x" * 43,
                     extra={"client_secret": "x" * 43}), "invalid_request")
        failed(token(values, auth_method="client_secret_basic", token_secret=secret or "x" * 43,
                     extra={"client_id": other["client_id"]}), "invalid_request")
        failed(token(values, token_id=other["client_id"], token_secret=other.get("client_secret")), "invalid_grant")
        failed(token(dict(values, code_verifier="x" * 64)), "invalid_grant")
        empty_secret = {"client_secret": ""} if method != "client_secret_post" else {}
        status, headers, body = token(values, extra=empty_secret)
        assert status == 200, body
        assert headers["Pragma"] == "no-cache" and "no-store" in headers["Cache-Control"]
        issued = json.loads(body)
        failed(token(values), "invalid_grant")
        with_token = {"Authorization": f"Bearer {issued['access_token']}"}
        assert exchange(connect(), "GET", "/mcp/other", headers=with_token)[0] == 401
        assert exchange(connect(), "GET", "/tunnel/fixture-admin", headers=with_token)[0] == 401
        current = Meta(connect, issued["access_token"])
        assert current.structured("ls /_hosts")["entries"] == []
        current.close()

        values = {"grant_type": "refresh_token", "refresh_token": issued["refresh_token"], "resource": resource}
        if secret:
            failed(token(values, token_secret="x" * 43), "invalid_client",
                   401 if method == "client_secret_basic" else 400)
            failed(token(values, auth_method="none"), "invalid_client")
        failed(token(values, token_id=other["client_id"], token_secret=other.get("client_secret")), "invalid_grant")
        status, _, body = token(values, extra=dict(empty_secret, client_id=client_id))
        assert status == 200, body
        assert json.loads(body)["refresh_token"] != issued["refresh_token"]
        failed(token(values), "invalid_grant")
        refreshed = Meta(connect, json.loads(body)["access_token"])
        assert refreshed.structured("ls /_hosts")["entries"] == []
        refreshed.close()

    legacy = {"grant_type": "refresh_token", "client_id": old_client,
              "refresh_token": old_refresh, "resource": resource}
    assert form("/oauth/token", dict(legacy, resource=origin + "/mcp/other"))[0] == 400
    assert form("/oauth/token", dict(legacy, client_id="client_" + "X" * 43))[0] == 400
    status, _, body = form("/oauth/token", legacy)
    assert status == 200, body
    migrated = json.loads(body)
    assert 0 < migrated["expires_in"] <= 400
    assert form("/oauth/token", legacy)[0] == 400
    restored = Meta(connect, migrated["access_token"])
    assert restored.structured("ls /_hosts")["entries"] == []
    restored.close()
    assert form("/oauth/token", dict(legacy, refresh_token=migrated["refresh_token"]))[0] == 200


def verify_oauth(meter, client, daemon, scratch, cert, key, upstream_port, codex, ssharness):
    meter_port, receiver_port, port, other_port, alias_port, identity_port = reserve_ports(6)
    origin = f"https://localhost:{port}"
    other_origin = f"https://localhost:{other_port}"
    alias_origin = f"https://localhost:{alias_port}"
    env = dict(os.environ, SSMCP_TOKEN_KEY=os.urandom(32).hex(),
               METER_SESSION_KEY=os.urandom(32).hex(), METER_INTERNAL_KEY=os.urandom(32).hex(),
               METER_GITHUB_SECRET="fixture")
    settings = scratch / "oauth-meter.toml"
    settings.write_text(f"""
listen = "127.0.0.1:{meter_port}"
public_url = "{origin}"
state_dir = "{scratch / 'oauth-meter'}"
session_key_env = "METER_SESSION_KEY"
receiver_key_env = "SSMCP_TOKEN_KEY"
metering_key_env = "METER_INTERNAL_KEY"
[oauth.github]
client_id = "fixture"
client_secret_env = "METER_GITHUB_SECRET"
redirect_uri = "{origin}/oauth/callback/github"
[publisher_frontend]
origin = "{alias_origin}"
[publisher_frontend.oidc]
issuer = "{alias_origin}"
client_id = "fixture-frontend"
authorization_endpoint = "{alias_origin}/fixture-idp/authorize"
token_endpoint = "{alias_origin}/fixture-idp/token"
userinfo_endpoint = "{alias_origin}/fixture-idp/userinfo"
jwks_uri = "{alias_origin}/fixture-idp/jwks"
resource = "{alias_origin}/fixture-idp"
require_issuer = true
ca_file = "{cert}"
""")
    receiver = scratch / "oauth-receiver.toml"
    receiver.write_text(f"""
[server]
listen = "127.0.0.1:{receiver_port}"
cert = "{cert}"
key = "{key}"
token_key_env = "SSMCP_TOKEN_KEY"
[meter]
listen = "127.0.0.1:{meter_port}"
key_env = "METER_INTERNAL_KEY"
public_url = "{origin}"
""")
    proxy = scratch / "oauth-nginx.conf"
    temp_paths = "\n".join(f"{name}_temp_path {scratch / name};"
                           for name in ("client_body", "proxy", "fastcgi", "uwsgi", "scgi"))
    proxy.write_text(f"""
pid {scratch / "nginx.pid"};
error_log stderr;
events {{}}
http {{
    access_log off;
    {temp_paths}
    map $http_upgrade $upgrade {{ default upgrade; '' close; }}
    server {{
        listen 127.0.0.1:{port} ssl;
        ssl_certificate {cert};
        ssl_certificate_key {key};
        location ~ ^/(mcp(?:/|$)|tunnel/) {{
            proxy_pass https://127.0.0.1:{receiver_port};
            proxy_http_version 1.1;
            proxy_set_header Host $http_host;
            proxy_set_header Upgrade $http_upgrade;
            proxy_set_header Connection $upgrade;
            proxy_buffering off;
        }}
        location / {{ proxy_pass http://127.0.0.1:{meter_port}; }}
    }}
    server {{
        listen 127.0.0.1:{other_port} ssl;
        ssl_certificate {cert};
        ssl_certificate_key {key};
        location = /.well-known/oauth-authorization-server {{
            default_type application/json;
            return 200 '{{"issuer":"{other_origin}","authorization_endpoint":"{other_origin}/authorize","token_endpoint":"{other_origin}/token"}}';
        }}
        location / {{ return 404; }}
    }}
    server {{
        listen 127.0.0.1:{alias_port} ssl;
        ssl_certificate {cert};
        ssl_certificate_key {key};
        location ^~ /fixture-idp/ {{
            proxy_pass http://127.0.0.1:{identity_port};
        }}
        location = /.well-known/oauth-protected-resource/tunnel/wrong-redirect {{
            return 307 {origin}/.well-known/oauth-protected-resource/tunnel/my-new-connection;
        }}
        location / {{
            proxy_set_header Host $http_host;
            proxy_pass http://127.0.0.1:{meter_port};
        }}
    }}
}}
""")
    secret = scratch / "upstream.token"
    secret.touch(mode=0o600)
    secret.write_text("upstream-token\n")
    config = scratch / "oauth-publisher.toml"
    mount = "/mcp/notes"
    upstream = f"http://127.0.0.1:{upstream_port}/upstream"
    if ssharness:
        harness_port, = reserve_ports(1)
        harness_runtime = scratch / "run"
        harness_config = scratch / "harness-config"
        harness_state = scratch / "harness-state"
        harness_runtime.mkdir(mode=0o700)
        (harness_config / "ssharness").mkdir(parents=True)
        (harness_config / "ssharness/config.toml").write_text(f'listen = "127.0.0.1:{harness_port}"\n')
        harness_env = dict(os.environ, XDG_RUNTIME_DIR=str(harness_runtime),
                           XDG_CONFIG_HOME=str(harness_config), XDG_STATE_HOME=str(harness_state))
        secret = harness_state / "ssharness/mcp.token"
        upstream = f"http://127.0.0.1:{harness_port}/mcp"
    config.write_text(f"""
[hosts."my-new-connection@localhost"]
alias = "work"
server_port = {port}
ca_file = "{cert}"
[hosts."my-new-connection@localhost".mounts]
"/notes" = "resource:/local/notes"
[resources."/local/notes"]
url = "{upstream}"
bearer_token_file = "{secret.relative_to(scratch)}"
""")
    state = scratch / "oauth-state"
    state.mkdir(mode=0o700)
    for endpoint in (origin, other_origin, alias_origin):
        seed_server_trust(state, endpoint, cert)
    publisher_env = dict(os.environ, PATH="", XDG_STATE_HOME=str(state))
    tls = ssl.create_default_context(cafile=cert)

    def connect(frontend=port):
        return http.client.HTTPSConnection("localhost", frontend, timeout=5, context=tls)

    def request(method, target, body=None, headers=None, frontend=port):
        with contextlib.closing(connect(frontend)) as conn:
            conn.request(method, target, body, headers or {})
            with conn.getresponse() as response:
                return response.status, response.headers, response.read()

    def form(path, fields, headers=None):
        return request("POST", path, urlencode(fields),
                       dict(headers or {}, **{"Content-Type": "application/x-www-form-urlencoded"}))

    def encode(data):
        return base64.urlsafe_b64encode(data).decode().rstrip("=")

    identity_subject = "existing-lmm-account"
    account_token = "fixture-oauth:oidc-" + hashlib.sha256(
        (alias_origin + "\0" + identity_subject).encode()).hexdigest()
    pending_challenges = {}
    identity_key = scratch / "fixture-oidc-signing.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048",
                    "-pkeyopt", "rsa_keygen_pubexp:65537", "-out", identity_key],
                   check=True, capture_output=True)
    modulus = subprocess.check_output(
        ["openssl", "rsa", "-in", identity_key, "-noout", "-modulus"], text=True
    ).strip().split("=", 1)[1]

    def id_token(nonce):
        now = int(time.time())
        parts = [encode(json.dumps(value).encode()) for value in (
            {"alg": "RS256", "kid": "fixture"},
            {"iss": alias_origin, "sub": identity_subject, "aud": "fixture-frontend",
             "iat": now, "exp": now + 60, "nonce": nonce},
        )]
        unsigned = ".".join(parts)
        signature = subprocess.run(
            ["openssl", "dgst", "-sha256", "-sign", identity_key],
            input=unsigned.encode(), capture_output=True, check=True,
        ).stdout
        return unsigned + "." + encode(signature)

    class IdentityProvider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def reply(self, data):
            payload = json.dumps(data).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def do_POST(self):
            assert self.path == "/fixture-idp/token"
            query = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
            code = query["code"][0]
            challenge = encode(hashlib.sha256(query["code_verifier"][0].encode()).digest())
            expected_challenge, nonce = pending_challenges.pop(code)
            assert expected_challenge == challenge
            assert query["client_id"] == ["fixture-frontend"]
            assert query["resource"] == [alias_origin + "/fixture-idp"]
            assert query["redirect_uri"] == [alias_origin + "/ssmcp/oauth/identity/callback"]
            self.reply({"access_token": "fixture-identity-token", "token_type": "Bearer",
                        "id_token": id_token(nonce)})

        def do_GET(self):
            if self.path == "/fixture-idp/jwks":
                self.reply({"keys": [{"kty": "RSA", "kid": "fixture", "use": "sig", "alg": "RS256",
                                      "n": encode(bytes.fromhex(modulus)), "e": "AQAB"}]})
                return
            assert self.path == "/fixture-idp/userinfo"
            assert self.headers["Authorization"] == "Bearer fixture-identity-token"
            self.reply({"sub": identity_subject})

    def consent(url, user=123, register=False):
        parsed = urlsplit(url)
        frontend = parsed.port
        hosted = frontend == alias_port
        session = None
        if not hosted:
            # Canonical GitHub OAuth is covered by the legacy fixture. Give
            # this browser the same signed session it would receive.
            payload = f"gh-web1.github-{user}.{int(time.time()) + 60}"
            signature = encode(hmac.digest(env["METER_SESSION_KEY"].encode(), payload.encode(), "sha256"))
            session = f"__Host-meter={payload}.{signature}"
        status, headers, _ = request(
            "GET", parsed.path + "?" + parsed.query,
            headers={"Cookie": session} if session else {}, frontend=frontend,
        )
        assert status == 303, (status, parsed.path)
        path = headers["Location"]
        if path.startswith("http://127.0.0.1:"):
            return path
        flow_cookie = headers["Set-Cookie"].split(";", 1)[0]
        if hosted:
            assert path == "/ssmcp/oauth/identity"
            status, headers, _ = request("GET", path, headers={"Cookie": flow_cookie}, frontend=frontend)
            assert status == 303
            auth = urlsplit(headers["Location"])
            assert auth.netloc == urlsplit(alias_origin).netloc and auth.path == "/fixture-idp/authorize"
            fields = parse_qs(auth.query)
            assert fields["scope"] == ["openid"] and fields["code_challenge_method"] == ["S256"]
            assert fields["resource"] == [alias_origin + "/fixture-idp"]
            cookie = headers["Set-Cookie"].split(";", 1)[0]
            path = urlsplit(fields["redirect_uri"][0]).path
            code = encode(os.urandom(16))
            pending_challenges[code] = fields["code_challenge"][0], fields["nonce"][0]
            callback = {"code": code, "state": fields["state"][0], "iss": alias_origin}
            browser = {"Cookie": flow_cookie + "; " + cookie}
            rejected = dict(callback, iss="https://other.example")
            assert request("GET", path + "?" + urlencode(rejected), headers=browser, frontend=frontend)[0] == 401
            status, headers, _ = request(
                "GET", path + "?" + urlencode(callback), headers=browser, frontend=frontend,
            )
            assert status == 303
            session = headers["Set-Cookie"].split(";", 1)[0]
            path = headers["Location"]
        assert path == ("/ssmcp/oauth/consent" if hosted else "/oauth/consent")
        # Simulate a browser whose form submission serializes Origin as null.
        browser = {
            "Cookie": session + "; " + flow_cookie,
            "Origin": "null",
            "Sec-Fetch-Site": "same-origin",
        }
        status, _, page = request("GET", path, headers=browser, frontend=frontend)
        assert status == 200
        if register:
            assert "尚未注册".encode() in page and "注册并授权".encode() in page
        flow = re.search(rb'name=flow value="([^"]+)"', page)[1].decode()
        data = urlencode({"flow": flow})
        headers = dict(browser, **{"Content-Type": "application/x-www-form-urlencoded"})
        wrong_origin = dict(headers, Origin=("https://other.example" if hosted else alias_origin))
        assert request("POST", path, data, wrong_origin, frontend=frontend)[0] == 403
        status, headers, _ = request("POST", path, data, headers, frontend=frontend)
        assert status == 303, status
        return headers["Location"]

    @contextlib.contextmanager
    def connect_publisher(target, settings):
        with subprocess.Popen([client, "-F", settings, target], env=publisher_env,
                              stderr=subprocess.PIPE, text=True) as process:
            try:
                line = process.stderr.readline()
                registering = "is not registered" in line
                if registering:
                    line = process.stderr.readline()
                assert "Authorize" in line, line
                address = process.stderr.readline().strip()
                expected = alias_origin if settings == alias else origin
                assert address.startswith(expected + "/"), address
                with urlopen(consent(address, register=registering), timeout=5) as response:
                    assert response.status == 200
                ready = process.stderr.readline()
                assert f" -> {origin}/mcp (my-new-connection)" in ready, ready
                yield process
            finally:
                if process.poll() is None:
                    process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()

    nginx = shutil.which("nginx")
    assert nginx, "--oauth requires nginx"
    with contextlib.ExitStack() as stack:
        provider = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", identity_port), IdentityProvider))
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        stack.callback(provider.shutdown)
        if ssharness:
            process, _ = stack.enter_context(running([ssharness, "serve"], harness_env))
            wait_for_listener(process, harness_port)
        for command, frontend, settings_env in [
            ([meter, settings], meter_port, env),
            ([daemon, "-F", receiver], receiver_port, env),
            ([nginx, "-p", scratch, "-c", proxy, "-g", "daemon off;"], port, os.environ),
        ]:
            process, _ = stack.enter_context(running(command, settings_env))
            wait_for_listener(process, frontend)
        unrelated = scratch / "unrelated-oauth.toml"
        unrelated.write_text(f'[hosts."my-new-connection@localhost"]\nserver_port = {other_port}\nca_file = "{cert}"\n')
        wrong_host = subprocess.run([client, "-F", unrelated, "my-new-connection@localhost"],
                                    env=publisher_env, capture_output=True, text=True, timeout=5)
        assert wrong_host.returncode != 0
        assert "does not advertise OAuth client registration for SSMCP publishing" in wrong_host.stderr
        alias = scratch / "alias-oauth.toml"
        alias.write_text(config.read_text().replace(f"server_port = {port}", f"server_port = {alias_port}"))
        with alias.open("a") as file:
            file.write(f'\n[hosts."wrong-redirect@localhost"]\nserver_port = {alias_port}\nca_file = "{cert}"\n')
        mismatch = subprocess.run([client, "-F", alias, "wrong-redirect@localhost"],
                                  env=publisher_env, capture_output=True, text=True, timeout=5)
        assert mismatch.returncode != 0 and "must use the same path over HTTPS" in mismatch.stderr
        invalid = scratch / "invalid-name.toml"
        invalid.write_text(alias.read_text().replace("my-new-connection@localhost", "xx@localhost"))
        rejected = subprocess.run([client, "-F", invalid, "xx@localhost"],
                                  env=publisher_env, capture_output=True, text=True, timeout=5)
        assert rejected.returncode != 0 and "connection name \"xx\" is invalid" in rejected.stderr
        assert "3-32" in rejected.stderr and "Authorize this publisher" not in rejected.stderr
        background = subprocess.run([client, "-F", alias, "--background", "work"],
                                    env=publisher_env, capture_output=True, text=True, timeout=5)
        assert background.returncode != 0 and "publishing authorization required" in background.stderr
        assert "Authorize this publisher" not in background.stderr
        with connect_publisher("my-new-connection@localhost", alias):
            cache, = state.glob("ssmcp/oauth/*.json")
            saved = json.loads(cache.read_text())
            assert saved["expires"] > time.time()

        original_refresh = saved["refresh_token"]
        saved["expires"] = 0
        saved["refresh_token"] = "rejected-refresh-token"
        cache.write_text(json.dumps(saved))
        with connect_publisher("work", alias):
            saved = json.loads(cache.read_text())
            assert saved["refresh_token"] != original_refresh
            assert saved["expires"] > time.time()

        original_refresh = saved["refresh_token"]
        saved["expires"] = 0
        cache.write_text(json.dumps(saved))
        publisher, _ = stack.enter_context(
            running([client, "-F", alias, "--background", "work"], publisher_env))

        status, headers, _ = request("GET", mount)
        metadata = f"/.well-known/oauth-protected-resource{mount}"
        assert (status, headers["WWW-Authenticate"]) == (
            401, f'Bearer resource_metadata="{origin}{metadata}", scope="mcp"')
        status, _, data = request("GET", metadata)
        assert status == 200 and json.loads(data)["resource"] == origin + mount
        status, _, data = request("GET", "/.well-known/oauth-authorization-server")
        assert status == 200 and json.loads(data)["issuer"] == origin

        if codex:
            codex_home = scratch / "codex-oauth"
            codex_home.mkdir(mode=0o700)
            codex_env = dict(os.environ, CODEX_HOME=str(codex_home), SSL_CERT_FILE=str(cert))
            (codex_home / "config.toml").write_text(
                f'mcp_oauth_credentials_store = "file"\n[mcp_servers.fixture]\nurl = "{origin}{mount}"\n')
            with subprocess.Popen([codex, "mcp", "login", "fixture", "--no-browser"],
                                  env=codex_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True) as login:
                try:
                    transcript = []
                    for line in login.stdout:
                        transcript.append(line)
                        if line.strip().startswith(origin + "/oauth/authorize?"):
                            callback = consent(line.strip())
                            login.stdin.write(callback + "\n")
                            login.stdin.flush()
                            break
                    output, _ = login.communicate(timeout=10)
                    assert login.returncode == 0, "".join(transcript) + output
                finally:
                    if login.poll() is None:
                        login.kill()

        redirect = "http://127.0.0.1:12345/callback"
        status, _, data = request("POST", "/oauth/register",
                                  json.dumps({"client_name": "Fixture MCP client", "redirect_uris": [redirect], "token_endpoint_auth_method": "none"}),
                                  {"Content-Type": "application/json"})
        assert status == 201
        client_id = json.loads(data)["client_id"]
        verifier = encode(os.urandom(32))
        params = {"client_id": client_id, "response_type": "code", "redirect_uri": redirect,
                  "state": "fixture", "code_challenge": encode(hashlib.sha256(verifier.encode()).digest()),
                  "code_challenge_method": "S256", "resource": origin + "/tunnel/github-123",
                  "scope": "publish"}
        denied = consent(origin + "/oauth/authorize?" + urlencode(params), user=789)
        assert parse_qs(urlsplit(denied).query)["error"] == ["invalid_connection_name"]
        taken = consent(origin + "/oauth/authorize?" + urlencode(dict(params, resource=origin + "/tunnel/my-new-connection")), user=789)
        assert parse_qs(urlsplit(taken).query)["error"] == ["connection_name_taken"]
        params.update(resource=origin + mount, scope="mcp")
        callback = consent(origin + "/oauth/authorize?" + urlencode(params))
        code = parse_qs(urlsplit(callback).query)
        assert code["state"] == ["fixture"]

        def token(fields, expected):
            status, _, data = form("/oauth/token", dict(fields, client_id=client_id, resource=origin + mount))
            assert status == expected
            return json.loads(data)

        fields = {"grant_type": "authorization_code", "code": code["code"][0], "redirect_uri": redirect}
        token(dict(fields, code_verifier="a" * 43), 400)
        grant = token(dict(fields, code_verifier=verifier), 200)
        token(dict(fields, code_verifier=verifier), 400)
        fields = {"grant_type": "refresh_token", "refresh_token": grant["refresh_token"]}
        credential = token(fields, 200)["access_token"]
        token(fields, 400)
        assert request("GET", "/mcp", headers={"Authorization": f"Bearer {credential}"})[0] == 401
        relay_credential = oauth_fixture(env["SSMCP_TOKEN_KEY"], account_token.removeprefix("fixture-oauth:"), "mcp", origin + mount)
        access = {"Authorization": f"Bearer {relay_credential}", "Content-Type": "application/json",
                  "Accept": "application/json, text/event-stream"}
        method = "tools/list" if ssharness else "initialize"
        body = json.dumps({"jsonrpc": "2.0", "method": method, "id": 1})
        for _ in range(50):
            result = request("POST", mount, body, headers=access)
            if result[0] == 200:
                break
            assert result[0] == 503 and publisher.poll() is None, result[0]
            time.sleep(0.05)
        assert result[0] == 200, result[0]
        if ssharness:
            assert any(tool["name"] == "ssharness.session.list"
                       for tool in json.loads(result[2])["result"]["tools"])
        else:
            verify_mount(connect, relay_credential, mount)
        def account_connection():
            return oauth_fixture_connection(connect(), env["SSMCP_TOKEN_KEY"], origin)

        with running([client, "-F", alias, "work"], publisher_env) as (second, _):
            endpoint = automatic_endpoint(account_connection, second, account_token)
            wait_for_publisher(account_connection, second, account_token, endpoint)
            assert publisher.poll() is None
        saved = json.loads(cache.read_text())
        assert saved["expires"] > int(time.time())
        assert saved["refresh_token"] != original_refresh
        assert request("GET", mount, headers={"Authorization": f"Bearer {saved['access_token']}"})[0] == 401


def verify_mount_editor(client, scratch, env):
    root = (scratch / "mount-editor").resolve()
    root.mkdir()
    env = dict(env, XDG_CONFIG_HOME=str(root.resolve()))
    config = root / "ssmcp"
    config.mkdir()
    (config / "codex.toml").write_text('[mcp_servers.notes]\nurl = "http://127.0.0.1:4100/mcp"\n')
    skill = config / "skills" / "demo"
    skill.mkdir(parents=True)
    (skill / "SKILL.md").write_text("# Fixture skill\n")
    doc = config / "config.toml"
    doc.write_text(
        '# keep this comment\n[[imports]]\npath = "codex.toml"\nprefix = "/codex"\n'
        '[hosts."github-1@localhost"]\nalias = "dev"\nserver_port = 9443\n'
        '[mounts]\n"/keep" = "" # keep this entry\n')
    node = json.loads(subprocess.check_output([client, "config", "tree"], env=env))
    assert node["hosts"][0]["address"] == "localhost:9443"
    assert node["hosts"][0]["alias"] == "dev"
    assert node["resources"][0]["path"] == "/codex/notes"

    def register(current, path, transport, source):
        request = dict(revision=current["revision"], path=path, transport=transport, source=source)
        return subprocess.run([client, "config", "resource"], env=env,
                              input=json.dumps(request)+"\n", text=True, capture_output=True)

    empty_mounts = node["hosts"][0]["mounts"]
    for transport, source in [("http","http://127.0.0.1:4100/mcp"),("stdio",sys.executable)]:
        path = f"/codex/local-{transport}"
        result = register(node,path,transport,source)
        assert result.returncode == 0, result.stderr
        node = json.loads(result.stdout)
        assert any(item["path"]==path and item["kind"]=="directory"
                   and item["transport"]==transport and item["registered"]
                   for item in node["resources"])
        assert node["hosts"][0]["mounts"] == empty_mounts
    assert register(node,"/codex/notes","http","http://127.0.0.1:4100/mcp").returncode != 0

    def edit(current, path, source=None, previous=None, mode=None):
        request = dict(revision=current["revision"],host="github-1@localhost",
                       previous=previous,path=path,source=source,mode=mode)
        return subprocess.run([client,"config","mount"],env=env,
                              input=json.dumps(request)+"\n",text=True,capture_output=True)

    original = node
    for destination, source, mode in [
        ("/notes","resource:/codex/notes","0500"),
        ("/shell",str(Path(sys.executable).resolve()),"0500"),
        ("/demo-skill","skills/demo","0500"),
        ("/skills","skills","0500"),
        ("/stream","resource:/codex/local-http","0500"),
        ("/stdio","resource:/codex/local-stdio","0500"),
        ("/folder",None,"0700"),
    ]:
        reply = edit(node,destination,source,mode=mode)
        assert reply.returncode == 0, reply.stderr
        node = json.loads(reply.stdout)
    mounts = {row["path"]:row for row in node["hosts"][0]["mounts"]}
    assert "/skills/demo" not in mounts, "ordinary directories are not expanded into config entries"
    assert mounts["/stdio"]["kind"] == mounts["/notes"]["kind"] == "directory"
    assert mounts["/shell"]["kind"] == "file" and mounts["/shell"]["mode"] == "0500"
    assert edit(node,"/notes","resource:/codex/notes").returncode != 0
    assert edit(original,"/stale").returncode != 0
    rename = edit(node,"/renamed","resource:/codex/notes",previous="/notes")
    assert rename.returncode == 0, rename.stderr
    renamed = json.loads(rename.stdout)
    assert next(row for row in renamed["hosts"][0]["mounts"] if row["path"]=="/renamed")["mode"]=="0500"
    remove = edit(renamed,None,previous="/renamed")
    assert remove.returncode == 0, remove.stderr
    assert not any(row["path"]=="/renamed" for row in json.loads(remove.stdout)["hosts"][0]["mounts"])
    assert '# keep this comment' in doc.read_text()
    assert '"/keep" = "" # keep this entry' in doc.read_text()
    previous_node = json.loads(remove.stdout)
    fragments = config / "config.d"
    fragments.mkdir()
    plugin = fragments / "10-plugin.toml"
    plugin.write_text('[hosts."github-1@localhost".mounts]\n"/plugin" = ""\n')
    plugin_contents = plugin.read_text()
    check = subprocess.run([client,"-F",doc,"--check-config"],env=env,
                           text=True,capture_output=True,timeout=5)
    assert check.returncode == 0 and str(plugin) in check.stdout,check.stderr
    node = json.loads(subprocess.check_output([client,"config","tree"],env=env))
    row = next(item for item in node["hosts"][0]["mounts"] if item["path"]=="/plugin")
    assert row["editable"] is False and row["source_file"]==str(plugin)
    assert str(plugin) in node["sources"] and node["revision"]!=previous_node["revision"]
    assert edit(previous_node,"/stale-plugin").returncode != 0
    before_save=doc.read_text()
    assert edit(node,"/plugin").returncode != 0
    assert doc.read_text()==before_save
    valid=edit(node,"/main-extra")
    assert valid.returncode==0,valid.stderr
    assert plugin.read_text()==plugin_contents
    assert '"/plugin"' not in doc.read_text()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--meter", type=Path)
    parser.add_argument("--oauth", action="store_true", help="test OAuth through nginx (requires --meter)")
    parser.add_argument("--codex", type=Path, help="also test the Codex OAuth client")
    parser.add_argument("--ssharness", type=Path, help="publish a real SSHarness with OAuth")
    args = parser.parse_args()
    if args.oauth and not args.meter:
        parser.error("--oauth requires --meter")
    if not args.oauth and (args.codex or args.ssharness):
        parser.error("--codex and --ssharness require --oauth")
    client = args.bin_dir.resolve() / "ssmcp"
    daemon = args.bin_dir.resolve() / "ssmcpd"
    temporary = Path(".ssmcp/tmp")
    temporary.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=temporary) as name, http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), Upstream
    ) as upstream:
        scratch = Path(name).resolve()
        upstream.first_event = threading.Event()
        upstream.release_event = threading.Event()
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
        origin = f"https://localhost:{tls_port}"

        def connect():
            connection = http.client.HTTPSConnection("localhost", tls_port, timeout=7, context=tls)
            return oauth_fixture_connection(connection, server_env["SSMCP_TOKEN_KEY"], origin)

        server = scratch / "server.toml"
        server.write_text(f"""
[server]
listen = "127.0.0.1:{tls_port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
public_url = "{origin}"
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
if len(sys.argv) > 2:
    assert os.environ["SSMCP_TEST_WORKSPACE"] == "my workspace"
    assert os.environ["SSMCP_TEST_PASSTHROUGH"] == "from the companion file"
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    modern = len(sys.argv) > 2
    if modern:
        assert request["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] == "2026-07-28"
    if request["method"] == "server/discover":
        if not modern:
            print(json.dumps({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"legacy"}}), flush=True)
            continue
        result = {"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}}
    elif request["method"] == "initialize":
        result = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "notes", "version": "1"}, "capabilities": {"tools": {}}}
    elif request["method"] == "tools/list":
        result = {"tools": [{"name": name, "inputSchema": {"type": "object"}} for name in ("read_note", "code_mode")]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "reading"}}), flush=True)
        params = request.get("params", {})
        text = params["arguments"]["code"] if params.get("name") == "code_mode" else "stdio note"
        result = {"content": [{"type": "text", "text": text}]}
    if modern:
        result["resultType"] = "complete"
        if request["method"] != "tools/call":
            result.update(ttlMs=0, cacheScope="private")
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
args = [{json.dumps(program.name)}, {json.dumps(started.name)}, "check env"]
env_vars = ["SSMCP_TEST_PASSTHROUGH"]
env = {{ SSMCP_TEST_WORKSPACE = "${{SSMCP_TEST_WORKSPACE_SOURCE}}" }}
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
"/meta/empty/" = ""
[hosts."github-1@localhost"]
alias = "dev"
server_port = {tls_port}
ca_file = {ca_file}
[hosts."github-2@localhost"]
server_port = {tls_port}
ca_file = {ca_file}
[hosts."github-2@localhost".mounts]
"/search" = "resource:/local/notes"
"/notes" = "resource:/local/bob-notes"
""")
        server_env = dict(
            os.environ,
            SSMCP_TOKEN_KEY=os.urandom(32).hex(),
        )

        alice, bob = "fixture-oauth:1", "fixture-oauth:2"
        state = (scratch / "publisher-state").resolve()
        secret = server_env["SSMCP_TOKEN_KEY"]
        seed_publisher(state, secret, "1", origin, "github-1", cert)
        seed_publisher(state, secret, "2", origin, "github-2", cert)
        seed_publisher(state, secret, "1", f"https://127.0.0.1:{tls_port}", "github-1", cert)
        (scratch / "ssmcp.env").write_text(
            "MCP_UPSTREAM_TOKEN=upstream-token\n"
            "SSMCP_TEST_WORKSPACE_SOURCE='my workspace'\n"
            "SSMCP_TEST_PASSTHROUGH=\"from the companion file\"\n"
        )
        env = dict(os.environ, XDG_STATE_HOME=str(state),
                   MCP_UPSTREAM_TOKEN="upstream-token", PATH="", XDG_RUNTIME_DIR=str(scratch / "missing-runtime"))
        # A test launched through SSMCP must still load its own companion file.
        env.pop("SSMCP_ENV_LOADED", None)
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

            verify_mount_editor(client, scratch, env)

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
        denied(["-F", inline, "dev"], env, "cannot mount local path")

        denied(["-F", config, "dev"], env, "Connection refused")

        with running([daemon, "-F", server], server_env) as (process, _):
            wait_for_listener(process, tls_port)
            offline = Meta(connect, alice)
            verify_usage_guide(offline)
            assert [entry["name"] for entry in offline.structured("ls")["entries"]] == ["AGENTS.md", "_skills"]
            verify_embedded_skill_bundle(offline)
            with contextlib.closing(connect()) as connection:
                stolen = {**offline.headers, "Authorization": f"Bearer {bob}"}
                connection.request("POST", "/mcp", '{"jsonrpc":"2.0","id":1,"method":"ping"}', stolen)
                with connection.getresponse() as response:
                    assert response.status == 404

            invalid_state = (scratch / "invalid-publisher-state").resolve()
            seed_publisher(invalid_state, secret, "2", origin, "github-1", cert)
            denied(["-F", config, "dev"], dict(env, XDG_STATE_HOME=str(invalid_state)), "HTTP 401")
            manual = scratch / "manual.toml"
            manual.write_text(config.read_text().replace('alias = "dev"', 'alias = "dev"\ntoken_env = "UNUSED"'))
            denied(["-F", manual, "dev"], env, "remove token_env")
            untrusted = scratch / "untrusted.toml"
            untrusted.write_text(config.read_text().replace(f"ca_file = {ca_file}\n", ""))
            denied(["-F", untrusted, "dev"], env, "certificate")
            wrong_name = scratch / "wrong-name.toml"
            wrong_name.write_text(config.read_text().replace("github-1@localhost", "github-1@127.0.0.1"))
            denied(["-F", wrong_name, "dev"], env, "certificate")

            file_env = {key: value for key, value in env.items()
                        if key not in ("MCP_UPSTREAM_TOKEN", "SSMCP_ENV_LOADED")}
            with running([client, "-F", config, "--background"], file_env) as (publisher, diagnostics):
                wait_for_publisher(connect, publisher, alice)
                verify_modern(connect, alice)
                verify_agent_mail(connect, alice, "/meta/cat", bob)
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
                with running([client, "-F", config, "github-1@localhost"], env) as (secondary, _):
                    endpoint = automatic_endpoint(connect, secondary, alice)
                    verify_mount(connect, alice, f"{endpoint}/notes")
                    verify_mount(connect, alice, "/mcp/notes")
                if sys.platform == "linux":
                    credentials = scratch / "systemd-credentials"
                    credentials.mkdir()
                    (credentials / "config.toml").write_text(f"""
[hosts."github-1@localhost"]
alias = "dev"
server_port = {tls_port}
ca_file = {json.dumps(str(cert.resolve()))}
""")
                    service_env = dict(env, CREDENTIALS_DIRECTORY=str(credentials))
                    for target in ("dev", "github-1@localhost"):
                        with running([client, "--system-background", target], service_env) as (secondary, _):
                            endpoint = automatic_endpoint(connect, secondary, alice)
                            wait_for_publisher(connect, secondary, alice, endpoint)
                    runtime = scratch / "systemd-runtime"
                    runtime.mkdir(mode=0o700)
                    (runtime / "config.json").write_text(json.dumps({
                        "contents": "",
                        "fragments": [["/etc/ssmcp/config.d/10-host.toml",
                                       (credentials / "config.toml").read_text()]],
                    }))
                    snapshot_env = dict(env, RUNTIME_DIRECTORY=str(runtime))
                    with running([client, "--system-background", "dev"], snapshot_env) as (secondary, _):
                        endpoint = automatic_endpoint(connect, secondary, alice)
                        wait_for_publisher(connect, secondary, alice, endpoint)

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
                assert request("GET", "/mcp/!zrun", headers=bearer(alice))[0] == 404
                assert request("GET", "/mcp/$x-skill", headers=bearer(alice))[0] == 404
                assert request("GET", "/mcp/notes", headers=bearer("invalid-token"))[0] == 401
                assert request("GET", "/mcp/mcp/notes", headers=bearer(alice))[0] == 404
                assert request("GET", "/notes", headers=bearer(alice))[0] == 404
                assert request("GET", "/mcp/notes", headers={
                    **bearer(alice), "Origin": "https://foreign.test",
                })[0] == 403

                with running([client, "-F", config, "github-2@localhost"], env) as (bob_publisher, bob_log):
                    wait_for_publisher(connect, bob_publisher, bob)
                    verify_mount(connect, bob, "/mcp/search")
                    verify_mount(connect, bob, "/mcp/notes")
                    bob_log.seek(0)
                    collision = bob_log.read().decode()
                    assert 'mount path "/notes" is already occupied' in collision, collision
                    assert '[hosts."github-2@localhost".mounts] "/notes" = "resource:/local/bob-notes"' in collision
                    verify_mount(connect, alice, "/mcp/notes")
                    assert request("GET", "/mcp/search", headers=bearer(alice))[0] == 404
                    assert request("GET", "/mcp/notes", headers={
                        **bearer(alice), "Mcp-Session-Id":"meta-http",
                    })[0] in (400,404,405), "raw upstream sessions must not bypass shell"

                original = config.read_text()
                edited = original.replace('"/notes" = "resource:/local/notes"',
                                          '"/live" = "resource:/local/bob-notes"', 1)

                def wait_for_removed_mount(path):
                    deadline = time.monotonic() + 4
                    with contextlib.closing(Meta(connect, alice)) as shell:
                        while True:
                            result = shell.shell("stat " + path.removeprefix("/mcp"))
                            if result.get("isError"):
                                assert "file not found" in result["content"][0]["text"], result
                                return
                            assert time.monotonic() < deadline, f"publisher did not remove {path}"
                            time.sleep(0.05)

                upstream.first_event.clear()
                upstream.release_event.clear()
                with ThreadPoolExecutor(max_workers=1) as pool:
                    pending = pool.submit(verify_mount, connect, alice, "/mcp/notes", 128, "/upstream", True)
                    assert upstream.first_event.wait(3), "executable call did not reach upstream"
                    replacement = scratch / "client-save.toml"
                    replacement.write_text(edited)
                    replacement.replace(config)
                    wait_for_removed_mount("/mcp/notes")
                    upstream.release_event.set()
                    pending.result(timeout=5)
                verify_mount(connect, alice, "/mcp/live", upstream_path="/bob-notes")

                config.write_text(edited.replace('"/live" = "resource:/local/bob-notes"',
                                                 '"/live" = "resource:/missing"'))
                time.sleep(1.3)
                verify_mount(connect, alice, "/mcp/live", upstream_path="/bob-notes")
                config.write_text(original)
                wait_for_removed_mount("/mcp/live")
                verify_mount(connect, alice, "/mcp/notes")
                fragments = config.with_suffix(".d")
                fragments.mkdir()
                plugin = fragments / "10-live.toml"

                def wait_for_plugin(path, upstream_path):
                    deadline = time.monotonic() + 5
                    while True:
                        try:
                            verify_mount(connect, alice, path, upstream_path=upstream_path)
                            return
                        except AssertionError:
                            if time.monotonic() >= deadline:
                                raise
                            time.sleep(0.05)

                plugin.write_text('[mounts]\n"/plugin" = "resource:/local/notes"\n')
                wait_for_plugin("/mcp/plugin", "/upstream")
                plugin.write_text('[mounts]\n"/plugin" = "resource:/local/bob-notes"\n')
                wait_for_plugin("/mcp/plugin", "/bob-notes")
                plugin.write_text("[mounts\n")
                time.sleep(1.3)
                verify_mount(connect, alice, "/mcp/plugin", upstream_path="/bob-notes")
                plugin.write_text('[mounts]\n"/plugin" = "resource:/local/bob-notes"\n')
                # Rename to disable, then enable and delete without touching the main file.
                disabled = plugin.with_suffix(".toml.disabled")
                plugin.rename(disabled)
                wait_for_removed_mount("/mcp/plugin")
                disabled.rename(plugin)
                wait_for_plugin("/mcp/plugin", "/bob-notes")
                plugin.unlink()
                wait_for_removed_mount("/mcp/plugin")
                assert config.read_text() == original
                assert publisher.poll() is None
                publisher.kill()
                publisher.wait(timeout=5)
                diagnostics.seek(0)
                line = f"{socket.gethostname()} -> https://localhost:{tls_port}/mcp (github-1) | "
                output = diagnostics.read().decode()
                assert any(row.startswith(line) for row in output.splitlines())
                assert "reload rejected" in output, output
                assert output.count("reloaded mounts from") == 7, output
            # Raw mount URLs never become a second MCP endpoint, online or offline.
            assert request("GET", "/mcp/notes", headers=bearer(alice))[0] == 404
            deadline = time.monotonic() + 5
            while offline.structured("ls /_hosts")["entries"]:
                assert time.monotonic() < deadline, "publisher stayed in the root catalog after exit"
                time.sleep(0.03)
            assert offline.shell("stat /notes")["isError"]
            meta_config = scratch / "meta-config.toml"
            programs = {
                "printf": ["%s", "cli;$HOME"],
                "bash": ["-c", """printf '%s' 'cli;$HOME'"""],
                "zsh": ["-c", """printf '%s' 'cli;$HOME'"""],
                "zrun": ["run", """printf '%s' 'cli;$HOME'"""],
                "python3": ["-c", "print('cli;$HOME', end='')"],
            }
            meta_env = dict(env, HOME=str(scratch), PATH=os.environ.get("PATH", os.defpath))
            programs = {
                name: (str(Path(shutil.which(name, path=meta_env["PATH"])).resolve()), args) for name, args in programs.items()
                if shutil.which(name, path=meta_env["PATH"])
            }
            executable = Path(sys.executable).resolve()
            python_args = ["-c", "print('cli;$HOME', end='')"]
            programs["absolute-python"] = (str(executable), python_args)
            programs["relative-python"] = (os.path.relpath(executable, scratch), python_args)
            cli_mounts = "".join(
                f'"/bin/{name}" = {json.dumps(program)}\n' for name, (program, _) in programs.items()
            )
            skill_directory = scratch / ".agents" / "skills" / "x-skill"
            skill_directory.mkdir(parents=True)
            (skill_directory / "SKILL.md").write_text("# Example skill\n")
            (skill_directory / "notes.txt").write_text("Skill notes\n")
            outside = scratch / "outside.txt"
            outside.write_text("Outside the skill directory\n")
            (skill_directory / "outside-link").symlink_to(outside)
            skills = skill_directory.parent
            (skills / "empty").mkdir()
            (skills / "collision").mkdir()
            (skills / "collision" / "SKILL.md").write_text("# First skill\n")
            (skills / ".hidden").mkdir()
            (skills / ".hidden" / "SKILL.md").write_text("# Hidden skill\n")
            (skills / "external").symlink_to(scratch, target_is_directory=True)
            skill_mount = '"/$x-skill" = "~/.agents/skills/x-skill"\n'
            skill_collection = '"/$$skills" = "~/.agents/skills"\n"/$$skills/collision" = "resource:/local/meta-http"\n'
            skill_sources = ""
            native_folder = scratch / "native"
            native_folder.mkdir()
            (native_folder / "nested").mkdir()
            (native_folder / "text notes.txt").write_text("original")
            (native_folder / "outside-link").symlink_to(outside)
            (native_folder / "outside-dir").symlink_to(outside.parent, target_is_directory=True)
            readonly_folder = scratch / "native-readonly"
            readonly_folder.mkdir()
            readonly_note = readonly_folder / "text notes.txt"
            readonly_note.write_text("original")
            readonly_note.chmod(0o400)
            native_mounts = (
                '"/native-files" = "native"\n'
                '"/native-files/nested" = ""\n'
                '"/native-note" = "native/text notes.txt"\n'
                '"/read-only" = { source = "native-readonly", mode = "0555" }\n'
            )
            auto_started = scratch / "autopreset-started"
            (scratch / "autopreset.json").write_text(json.dumps({"mcpServers": {
                "native": {"command": sys.executable, "args": [program.name, auto_started.name]},
                "http": {"httpUrl": f"http://localhost:{upstream.server_port}/preset",
                         "bearer_token_env_var": "MCP_UPSTREAM_TOKEN"},
                "unavailable": {"url": f"http://localhost:{upstream.server_port}/unused",
                                "bearer_token_env_var": "SSMCP_TEST_MISSING_PRESET_TOKEN"},
                "disabled": {"command": sys.executable, "enabled": False},
            }}))
            presets = (
                '[[imports]]\npath = "autopreset.json"\nprefix = "/preset"\nmount = true\n'
                '[[imports]]\npath = "missing-preset.json"\nprefix = "/missing"\nmount = true\n'
            )
            meta_config.write_text(config.read_text().replace(
                '"/" = "resource:/local/notes"\n',
                cli_mounts + skill_mount + skill_collection + native_mounts + '"/preset/native" = "resource:/local/notes"\n',
            ).replace('[[imports]]\n', presets + '[[imports]]\n', 1) + skill_sources)
            with running([client, "-F", meta_config, "github-1@localhost"], meta_env) as (publisher, diagnostics):
                wait_for_publisher(connect, publisher, alice)
                assert [entry["name"] for entry in offline.structured("ls")["entries"]] == ["AGENTS.md", "_skills"]
                offline.close()
                verify_meta(connect, alice, started)
                verify_direct_call(connect, alice, started)
                verify_cli(connect, alice, request, programs)
                verify_skill(connect, alice, request)
                verify_native_files(connect, alice, native_folder, outside)
                verify_meta_reload(connect, alice, meta_config, diagnostics, started, request, upstream)
                verify_mount(connect, alice, "/mcp/notes")
                preset = Meta(connect, alice)
                assert not auto_started.exists()
                assert [entry["name"] for entry in preset.structured("ls /preset")["entries"]] == [
                    "http", "native", "unavailable",
                ]
                assert not auto_started.exists()
                if sys.platform == "linux":
                    tree_env = dict(meta_env, XDG_CONFIG_HOME=str(scratch / "preset-inspection"))
                    tree_path = Path(tree_env["XDG_CONFIG_HOME"]) / "ssmcp" / "config.toml"
                    tree_path.parent.mkdir(parents=True)
                    tree_path.write_text(meta_config.read_text().replace('path = "autopreset.json"',
                        'path = ' + json.dumps(str((scratch / "autopreset.json").resolve()))))
                    tree = json.loads(subprocess.check_output([client, "config", "tree"], env=tree_env))
                    automatic = [row for row in tree["shared"] if row["path"] == "/preset/native" and not row["editable"]]
                    assert len(automatic) == 1 and automatic[0]["kind"] == "directory"
                assert {entry["name"] for entry in preset.structured("ls /preset/native")["entries"]} == {"read_note","code_mode"}
                assert auto_started.exists()
                assert preset.shell("exec /preset/native/read_note")["content"][0]["text"] == "stdio note"
                preset.close()
                verify_mount(connect, alice, "/mcp/preset/http", upstream_path="/preset")
                with contextlib.closing(Meta(connect,alice)) as missing:
                    assert missing.shell("ls /preset/unavailable")["isError"]
                diagnostics.seek(0)
                summary = diagnostics.read().decode()
                assert "CLI2MCP" not in summary and "Meta MCP" not in summary
                assert 'mount path "/native-files/nested" belongs to a native mount' in summary
                assert 'mount path "/$$skills/collision" belongs to a native mount' in summary
                assert 'Skipping [mounts] "/$$skills/collision" = "resource:/local/meta-http"' in summary
                assert 'mount path "/preset/native" is already occupied by [[imports]]' in summary
                assert 'skipping import [[imports]] path="missing-preset.json"' in summary
                initial = Meta(connect, alice)
                with running([client, "-F", meta_config, "dev"], meta_env) as (secondary, _):
                    endpoint = automatic_endpoint(connect, secondary, alice)
                    wait_for_publisher(connect, secondary, alice, endpoint)
                    assert "_hosts" in [entry["name"] for entry in initial.structured("ls /")["entries"]]
                    devices = initial.structured("ls /_hosts")["entries"]
                    assert {entry["path"] for entry in devices} == {
                        "/_hosts/default", endpoint.removeprefix("/mcp"),
                    }
                    isolated = Meta(connect, bob)
                    try:
                        assert isolated.structured("ls /_hosts")["entries"] == []
                        assert isolated.shell(f"exec {endpoint.removeprefix('/mcp')}/meta/cat/http")["isError"]
                        assert isolated.shell(f"read {endpoint.removeprefix('/mcp')}/SKILLS.md")["isError"]
                        assert isolated.shell(f"read {endpoint.removeprefix('/mcp')}/_skills/ssmcp/SKILL.md")["isError"]
                        assert isolated.shell(
                            f"exec {endpoint.removeprefix('/mcp')}/meta/cat/http/echo {{}}"
                        )["isError"]
                    finally:
                        isolated.close()
                    device = endpoint.removeprefix("/mcp")
                    verify_device_files(connect, alice, device)
                    mounts = initial.structured(f"ls {device}")
                    assert mounts["path"] == device
                    assert f"{device}/meta" in [entry["path"] for entry in mounts["entries"]]
                    direct_result = {
                        "content": [{"type": "text", "text": "device direct call"}],
                        "structuredContent": {
                            "path": "/unchanged", "context": "c" * 32,
                            "entries": [{"path": "/unchanged/child"}],
                        },
                        "_meta": {"unchanged": True},
                    }
                    direct_call = "exec /meta/cat/http/echo " + json.dumps({"result": direct_result})
                    for _ in range(2):
                        fresh = Meta(connect, alice)
                        try:
                            command = f"exec {device}/meta/cat/http/echo " + json.dumps({"result": direct_result})
                            assert fresh.shell(command) == direct_result
                            assert fresh.shell("call echo")["isError"]
                        finally:
                            fresh.close()
                    selected = initial.structured(f"cd {device}/meta/cat/http")
                    assert selected["cwd"].endswith("/meta/cat/http")
                    assert selected["context"].startswith(device.rsplit("/", 1)[-1] + ":")
                    device_context = selected["context"]
                    resumed = Meta(connect, alice)
                    try:
                        command = 'exec echo {"text":"from another device"}'
                        result = resumed.shell(f"resume {selected['context']} {command}")
                        assert result["content"][0]["text"] == "from another device"
                        assert resumed.shell(f"resume {selected['context']} {direct_call}") == direct_result
                        for failed in (False, True):
                            expected = {
                                **direct_result, "isError": failed,
                                "content": [
                                    *direct_result["content"],
                                    {"type": "image", "mimeType": "image/png", "data": (
                                        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8"
                                        "/x8AAusB9Wl6u9sAAAAASUVORK5CYII="
                                    )},
                                ],
                            }
                            command = "exec echo " + json.dumps({"result": expected})
                            assert resumed.shell(f"resume {selected['context']} {command}") == expected
                    finally:
                        resumed.close()
                    publisher.terminate()
                    publisher.wait(timeout=5)
                    deadline = time.monotonic() + 5
                    while True:
                        status = initial.request("tools/list")[0]
                        if status == 503:
                            break
                        assert status in (200, 502) and time.monotonic() < deadline, status
                        time.sleep(0.03)
                    session = Meta(connect, alice)
                    root_contexts = []
                    for verb in ("cd", "chroot"):
                        with contextlib.closing(Meta(connect, alice)) as constructor:
                            result = constructor.shell(verb + ' {"path":"/native-files"}')
                            selected = result["structuredContent"]
                            assert json.loads(result["content"][0]["text"]) == selected
                            assert isinstance(selected["context"], str) and selected["context"]
                            root_contexts.append((verb, selected["context"]))
                    selected = session.structured("cd /meta/cat/http")
                    root_context = selected["context"]
                    assert isinstance(root_context, str) and root_context
                    assert session.structured(
                        f"resume {root_context} cd /meta/cat/http"
                    )["context"] == root_context
                    with running([client, "-F", meta_config, "dev"], meta_env) as (replacement, _):
                        wait_for_publisher(connect, replacement, alice, "/mcp/_hosts/default")
                        assert session.request("tools/list")[0] == 200
                        with contextlib.closing(Meta(connect, alice)) as fresh:
                            fresh_context = fresh.structured("cd /meta/cat/http")["context"]
                            assert isinstance(fresh_context, str) and fresh_context
                            assert fresh.shell("exec echo " + json.dumps({"result": direct_result})) == direct_result
                            # The new default publisher must not absorb a public context
                            # created on the still-connected secondary publisher.
                            assert fresh.shell(
                                f"resume {root_context} exec echo " + json.dumps({"result": direct_result})
                            )["isError"]
                            # A qualified device context retains its own explicit origin.
                            assert fresh.shell(
                                f"resume {device_context} exec echo " + json.dumps({"result": direct_result})
                            ) == direct_result
                            # The existing public root session remains bound to its
                            # secondary publisher after a new default comes online.
                            assert session.shell(
                                f"resume {root_context} exec echo " + json.dumps({"result": direct_result})
                            ) == direct_result
                            assert session.shell(f"resume {fresh_context} exec echo {{}}")["isError"]
                            for verb, context in root_contexts:
                                result = session.shell(f'resume {context} read {{"path":"device notes.txt"}}')
                                local = "/device notes.txt" if verb == "chroot" else "/native-files/device notes.txt"
                                assert result["structuredContent"] == {"path": local, "text": "final"}
                                assert result["content"] == [{"type": "text", "text": "final"}]
                                assert session.structured(f"resume {context} cd .")["context"] == context
                                if verb == "chroot":
                                    assert session.structured(f"resume {context} ls ..")["path"] == "/"
                                    assert session.shell(f"resume {context} read ../SKILLS.md")["isError"]
                            assert session.structured("pwd") == {"root": "/", "cwd": "/meta/cat/http"}
                        with contextlib.closing(Meta(connect, bob)) as isolated:
                            assert isolated.shell(f"resume {root_context} exec echo {{}}")["isError"]
                        session.close()
        verify_reconnect(client, daemon, server, server_env, env, connect, tls_port)
        print("PASS relay restart recovery with the same publisher and no replay of interrupted requests")
        if args.meter:
            verify_meter(args.meter.resolve(), client, daemon, scratch, server, config, env, connect, tls_port, cert)
        if args.oauth:
            verify_oauth(args.meter.resolve(), client, daemon, scratch.resolve(), cert.resolve(),
                         key.resolve(), upstream.server_port, args.codex, args.ssharness)
            print("PASS OAuth publishing, MCP authorization, endpoint isolation, and refresh")
        upstream.shutdown()
        thread.join()
    print("PASS HTTPS publication, account isolation, ordinary files/directories, executable files, SSE decoding, and initialization without a publisher")


if __name__ == "__main__":
    main()
