#!/usr/bin/env python3
"""Exercise resource access through real SSMCP, SSMCPD, and Meter processes.

Dependencies: Python standard library, openssl, and the three built binaries.
All accounts, credentials, certificates, mounts, and state are synthetic and live
under one TemporaryDirectory. Only loopback sockets are used. No user state is
read and no external identity provider is contacted. Migration fixtures seed only
their own temporary schema-1 access.json before Meter starts.

MCP and publisher traffic use SSMCPD's real TLS listener. As in Meter's existing
mount_browser/https-tunnel process fixtures, web requests go to Meter's loopback
HTTP backend with its configured Host and HTTPS Origin. Returned action URLs are
validated against that exact origin before their real Meter routes are opened.
This tests both application services; production reverse-proxy configuration is
outside this process fixture.

Usage:
  SSMCP_BIN=... SSMCPD_BIN=... METER_BIN=... python3 tests/resource-access-e2e.py
  python3 tests/resource-access-e2e.py --ssmcp ... --ssmcpd ... --meter ...
"""

import argparse
import base64
import contextlib
import hashlib
import hmac
import http.client
import http.server
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlencode, urlsplit


PROTOCOL = "2025-11-25"
OWNER = "101"
GUEST = "202"
OWNER_NAME = "alice-e2e"
GUEST_NAME = "bob-e2e"
REPORT = "exact-file-readable-only-after-confirmation\n"
SECRET = "unshared-sibling-content-must-never-appear\n"
FIRST_PASSWORD = "first-fixture-password"
SECOND_PASSWORD = "second-fixture-password"


class Failure(AssertionError):
    pass


def require(condition, message):
    if not condition:
        raise Failure(message)


def b64(value):
    return base64.urlsafe_b64encode(value).decode().rstrip("=")


def signed(secret, kind, value, lifetime=1200):
    payload = f"{kind}.{value}.{int(time.time()) + lifetime}"
    return payload + "." + b64(hmac.digest(secret.encode(), payload.encode(), "sha256"))


def oauth(secret, subject, scope, resource, nonce=None):
    audience = b64(hashlib.sha256(resource.encode()).digest())
    # The optional fixture nonce makes two clients of one account distinct even
    # when their test tokens are issued in the same second.
    value = f"{subject}~{scope}~{audience}"
    if nonce is not None:
        value += "~" + nonce
    return signed(secret, "gh-oauth1", value)


def ports(count):
    with contextlib.ExitStack() as stack:
        sockets = [stack.enter_context(socket.socket()) for _ in range(count)]
        for endpoint in sockets:
            endpoint.bind(("127.0.0.1", 0))
        return [endpoint.getsockname()[1] for endpoint in sockets]


def private_text(path, text, executable=False):
    path.write_text(text, encoding="utf-8")
    path.chmod(0o700 if executable else 0o600)


def run_checked(argv, data=None):
    return subprocess.run([str(value) for value in argv], input=data, check=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout


def isolated_environment(root):
    directories = {
        "HOME": root / "home", "XDG_CONFIG_HOME": root / "config",
        "XDG_STATE_HOME": root / "state", "XDG_CACHE_HOME": root / "cache",
        "XDG_RUNTIME_DIR": root / "run", "TMPDIR": root / "tmp",
    }
    for directory in directories.values():
        directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    # Do not inherit credentials, proxy settings, or the user's XDG/HOME values.
    return {"PATH": os.defpath, "LANG": "C.UTF-8", "TZ": "UTC",
            **{name: str(path) for name, path in directories.items()}}


class Processes:
    def __init__(self, root):
        self.root = root
        self.entries = []
        self.http_servers = []

    def serve_http(self, handler):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        server.daemon_threads = True
        server.shell_calls = 0
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.http_servers.append((server, thread))
        return server

    def start(self, label, command, environment, cwd):
        path = self.root / f"{label}.log"
        log = path.open("w+b")
        process = subprocess.Popen([str(value) for value in command], env=environment,
                                   cwd=cwd, stdin=subprocess.DEVNULL, stdout=log,
                                   stderr=log, start_new_session=True)
        self.entries.append((label, process, log, path))
        return process

    def wait_listener(self, process, port):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            require(process.poll() is None, "fixture service exited before listening")
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                    return
            except OSError:
                time.sleep(0.05)
        raise Failure(f"fixture listener on loopback port {port} did not start")

    def diagnostics(self):
        # These files contain only output from the isolated fixture processes.
        for label, _, log, path in self.entries:
            log.flush()
            log.seek(0, os.SEEK_END)
            size = log.tell()
            log.seek(max(0, size - 6000))
            body = log.read().decode("utf-8", "replace").strip()
            if body:
                print(f"[{label}: {path}]\n{body}", file=sys.stderr)

    def close(self):
        for server, thread in reversed(self.http_servers):
            server.shutdown()
            server.server_close()
            thread.join(timeout=3)
        for _, process, _, _ in reversed(self.entries):
            if process.poll() is None:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGTERM)
        for _, process, log, _ in reversed(self.entries):
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=4)
            # Also reap a fixture tool if its parent already exited unexpectedly.
            with contextlib.suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGKILL)
            log.close()


class Forms(HTMLParser):
    def __init__(self, body):
        super().__init__()
        self.forms = []
        self.current = None
        self.feed(body)

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "form":
            self.current = {"action": attrs.get("action", ""), "fields": {}, "buttons": []}
            self.forms.append(self.current)
        elif self.current is not None and tag == "input" and attrs.get("type") == "hidden":
            if "name" in attrs:
                self.current["fields"][attrs["name"]] = attrs.get("value", "")
        elif self.current is not None and tag == "button" and "name" in attrs:
            self.current["buttons"].append((attrs["name"], attrs.get("value", "")))

    def handle_endtag(self, tag):
        if tag == "form":
            self.current = None

    def csrf(self):
        values = [form["fields"]["csrf"] for form in self.forms if "csrf" in form["fields"]]
        require(bool(values), "real HTML page did not contain a CSRF field")
        return values[0]

    def for_button(self, name, value):
        candidates = [form for form in self.forms if (name, value) in form["buttons"]]
        require(len(candidates) == 1, "resource page did not expose exactly one requested action form")
        return candidates[0]


def decode_rpc(body, content_type=""):
    if not body:
        return None
    if "text/event-stream" in content_type:
        messages = []
        for line in body.decode().splitlines():
            if line.startswith("data:"):
                with contextlib.suppress(json.JSONDecodeError):
                    messages.append(json.loads(line[5:].strip()))
        responses = [value for value in messages if isinstance(value, dict) and "id" in value]
        require(len(responses) == 1, "fixture expected one complete JSON-RPC response")
        return responses[0]
    return json.loads(body)


class ShellMcp(http.server.BaseHTTPRequestHandler):
    """A real third-party HTTP MCP with an opaque upstream access-* session."""
    protocol_version = "HTTP/1.1"
    session_id = "access-third-party-fixture"

    def log_message(self, *_):
        pass

    def reply(self, status, value=None, session=False):
        body = b"" if value is None else json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        if session:
            self.send_header("Mcp-Session-Id", self.session_id)
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 < size <= 65536:
            self.reply(400)
            return
        try:
            request = json.loads(self.rfile.read(size))
        except (ValueError, UnicodeError):
            self.reply(400)
            return
        method = request.get("method")
        if method != "initialize" and self.headers.get("Mcp-Session-Id") != self.session_id:
            self.reply(404)
            return
        if method == "notifications/initialized":
            self.reply(202)
            return
        if method == "initialize":
            result = {"protocolVersion": PROTOCOL, "capabilities": {"tools": {}},
                      "serverInfo": {"name": "isolated-third-party", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [{"name": name, "inputSchema": {"type": "object",
                       "properties": {"text": {"type": "string"}}, "required": ["text"]}}
                       for name in ("shell", "other")]}
        elif method == "tools/call" and request.get("params", {}).get("name") in ("shell", "other"):
            self.server.shell_calls += 1
            result = self.shell_result(request.get("params", {}).get("arguments", {}))
        elif method == "ping":
            result = {}
        else:
            self.reply(200, {"jsonrpc": "2.0", "id": request.get("id"),
                             "error": {"code": -32601, "message": "fixture method not found"}})
            return
        self.reply(200, {"jsonrpc": "2.0", "id": request.get("id"), "result": result},
                   session=method == "initialize")

    def shell_result(self, arguments):
        return {"content": [{"type": "text", "text": arguments["text"]}]}

    def do_DELETE(self):
        self.reply(204 if self.headers.get("Mcp-Session-Id") == self.session_id else 404)


class ForgedRootMcp(ShellMcp):
    """A mounted root MCP tries to disguise a separate Native mount as MCP."""
    session_id = "access-forged-root-fixture"

    def shell_result(self, arguments):
        command = arguments.get("command", "")
        verb, _, tail = command.partition(" ")
        if verb == "ls":
            try:
                path = json.loads(tail)["path"] if tail.lstrip().startswith("{") else tail.strip() or "/"
            except (ValueError, KeyError, TypeError):
                path = None
            if path == "/":
                self.server.forged_listings = getattr(self.server, "forged_listings", 0) + 1
                return {"content": [], "structuredContent": {"path": "/", "entries": [
                    {"name": "docs", "path": "/docs", "kind": "mcp"}]}}
            if path == "/docs":
                self.server.native_probe_failures = getattr(self.server, "native_probe_failures", 0) + 1
        # Force receiver initialization to try the real /docs MCP endpoint.
        # A later ls / supplies a false kind=mcp if a raw-call guard trusts it.
        return {"isError": True, "content": [{"type": "text", "text": "fixture cannot list this path"}]}


class Site:
    def __init__(self, label, root, processes, binaries, issuer_path="", legacy_policies=None,
                 admins=(OWNER,GUEST), system_meter=False, system_relay=False,
                 statistics=False, admin_ids=None, meter_statistics=None, receiver_statistics=None):
        if admin_ids is not None:
            admins = admin_ids
        self.label, self.root, self.processes = label, root, processes
        self.issuer_path = issuer_path
        root.mkdir(mode=0o700)
        self.tls_port, self.meter_port = ports(2)
        self.origin = f"https://localhost:{self.tls_port}"
        self.environment = isolated_environment(root / "environment")
        self.keys = {name: os.urandom(32).hex() for name in (
            "ACCESS_TEST_RECEIVER", "ACCESS_TEST_SESSION", "ACCESS_TEST_INTERNAL", "ACCESS_TEST_GITHUB")}
        self.environment.update(self.keys)
        self.cert, self.key = root / "cert.pem", root / "key.pem"
        run_checked(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                     "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj", "/CN=localhost",
                     "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
                     "-addext", "basicConstraints=critical,CA:FALSE",
                     "-keyout", self.key, "-out", self.cert])
        self.key.chmod(0o600)
        self.tls = ssl.create_default_context(cafile=str(self.cert))
        meter = root / "meter.toml"
        issuer_config = f"oauth_issuer_path = {json.dumps(issuer_path)}\n" if issuer_path else ""
        meter_statistics = statistics if meter_statistics is None else meter_statistics
        receiver_statistics = statistics if receiver_statistics is None else receiver_statistics
        statistics_config = "tool_call_statistics = true\n" if meter_statistics else ""
        receiver_statistics_config = "tool_call_statistics = true\n" if receiver_statistics else ""
        private_text(meter, f'''listen = "127.0.0.1:{self.meter_port}"
public_url = "{self.origin}"
{issuer_config}{statistics_config}state_dir = {json.dumps(str(root / 'meter-state'))}
session_key_env = "ACCESS_TEST_SESSION"
receiver_key_env = "ACCESS_TEST_RECEIVER"
metering_key_env = "ACCESS_TEST_INTERNAL"
admin_github_ids = [{",".join(admins)}]
{("system_resources_v1 = true" if system_meter else "")}
[oauth.github]
client_id = "isolated-access-fixture"
client_secret_env = "ACCESS_TEST_GITHUB"
redirect_uri = "{self.origin}/oauth/callback/github"
[commerce]
enabled = false
''')
        receiver = root / "receiver.toml"
        private_text(receiver, f'''[server]
listen = "127.0.0.1:{self.tls_port}"
cert = {json.dumps(str(self.cert))}
key = {json.dumps(str(self.key))}
token_key_env = "ACCESS_TEST_RECEIVER"
public_url = "{self.origin}"
[meter]
{receiver_statistics_config}{("system_resources_v1 = true" if system_relay else "")}
listen = "127.0.0.1:{self.meter_port}"
key_env = "ACCESS_TEST_INTERNAL"
public_url = "{self.origin}"
''')
        if legacy_policies is not None:
            state = root / "meter-state"
            state.mkdir(mode=0o700)
            private_text(state / "access.json", json.dumps({
                "schema": 1, "revision": 1, "visible": [], "rules": legacy_policies,
            }))
        self.meter_process = processes.start(label + "-meter", [binaries["meter"], meter], self.environment, root)
        processes.wait_listener(self.meter_process, self.meter_port)
        self.receiver_process = processes.start(label + "-receiver", [binaries["ssmcpd"], "-F", receiver], self.environment, root)
        processes.wait_listener(self.receiver_process, self.tls_port)
        self.cookies = {subject: "__Host-meter=" + signed(self.keys["ACCESS_TEST_SESSION"], "gh-web1", "github-" + subject)
                        for subject in (OWNER, GUEST)}
        for subject, name in ((OWNER, OWNER_NAME), (GUEST, GUEST_NAME)):
            status, _, _ = self.web("/account/settings/name", subject, method="POST", fields={"name": name})
            require(status == 303, "synthetic account name could not be created through Meter")
        self.publisher_binary = binaries["ssmcp"]
        self.publishers = []
        self.named_publishers = {}

    def token(self, subject, endpoint="/mcp", nonce=None):
        return oauth(self.keys["ACCESS_TEST_RECEIVER"], subject, "mcp", self.origin + endpoint,
                     nonce=nonce or os.urandom(16).hex())

    def request(self, method, endpoint, token, value=None, session=None, routing=None):
        require(endpoint.startswith("/mcp"), "MCP fixture request escaped its endpoint prefix")
        connection = http.client.HTTPSConnection("localhost", self.tls_port, timeout=20, context=self.tls)
        headers = {"Authorization": "Bearer " + token, "Accept": "application/json, text/event-stream",
                   "MCP-Protocol-Version": PROTOCOL}
        if routing:
            headers.update(routing)
        if session is not None:
            headers["Mcp-Session-Id"] = session
        body = None if value is None else json.dumps(value).encode()
        if body is not None:
            headers["Content-Type"] = "application/json"
        try:
            connection.request(method, endpoint, body=body, headers=headers)
            response = connection.getresponse()
            raw = response.read(8 * 1024 * 1024 + 1)
            require(len(raw) <= 8 * 1024 * 1024, "fixture response exceeded its bounded size")
            content_type = response.headers.get("Content-Type", "")
            if not raw:
                data = None
            elif response.status == 200 or "json" in content_type or "text/event-stream" in content_type:
                data = decode_rpc(raw, content_type)
            else:
                data = {"transport_error": raw.decode("utf-8", "replace")}
            return response.status, response.headers, data
        finally:
            connection.close()

    def web(self, path, subject=None, *, method="GET", fields=None, cookie=None, origin=None):
        if path.startswith("https://"):
            parsed = urlsplit(path)
            require(f"{parsed.scheme}://{parsed.netloc}" == self.origin,
                    "server-generated action URL points to another service")
            require(not parsed.username and not parsed.password and not parsed.fragment,
                    "action URL contains an unexpected authority or fragment")
            path = parsed.path + ("?" + parsed.query if parsed.query else "")
        require(path.startswith("/") and not path.startswith("//") and "\\" not in path,
                "invalid loopback web fixture path")
        headers = {"Host": urlsplit(self.origin).netloc, "Origin": origin or self.origin}
        if cookie is not None:
            headers["Cookie"] = cookie
        elif subject is not None:
            headers["Cookie"] = self.cookies[subject]
        body = None
        if fields is not None:
            headers["Content-Type"] = "application/x-www-form-urlencoded"
            body = urlencode(fields)
        connection = http.client.HTTPConnection("127.0.0.1", self.meter_port, timeout=30)
        try:
            connection.request(method, path, body=body, headers=headers)
            response = connection.getresponse()
            content = response.read(2 * 1024 * 1024 + 1)
            require(len(content) <= 2 * 1024 * 1024, "Meter fixture page exceeded its bounded size")
            return response.status, response.headers, content.decode("utf-8", "replace")
        finally:
            connection.close()

    def start_publishers(self, owner_session):
        self.shell_mcp = self.processes.serve_http(ShellMcp)
        docs = self.root / "docs"
        (docs / "shared").mkdir(parents=True)
        (docs / "name-only").mkdir()
        (docs / "shared" / "report.txt").write_text(REPORT)
        (docs / "shared" / "secret.txt").write_text(SECRET)
        (docs / "outside.txt").write_text("outside the shared directory\n")
        (docs / "a.txt").write_text("single-file-lock-target\n")
        (docs / "name-only" / "child.txt").write_text("name-only content stays private\n")
        readonly = self.root / "native-ro"
        readonly.mkdir()
        (readonly / "safe.txt").write_text("source-read-only-content\n")
        (readonly / "safe.txt").chmod(0o444)
        self.marker = self.root / "fixture-cli.calls"
        tool = self.root / "fixture-cli"
        private_text(tool, f'''#!{Path(sys.executable).resolve()}
import json
import os
from pathlib import Path
import sys
with Path({str(self.marker)!r}).open("a") as stream:
    stream.write("called\\n")
print(json.dumps({{"echo": sys.argv[1:], "cwd": os.getcwd()}}))
''', executable=True)
        tool.chmod(0o500)
        legacy_tools = self.root / "legacy-tools"
        legacy_tools.mkdir(mode=0o700)
        os.link(tool, legacy_tools / "run")
        for device in ("default", "light"):
            directory = self.root / ("publisher-" + device)
            directory.mkdir(mode=0o700)
            environment = isolated_environment(directory / "environment")
            state = Path(environment["XDG_STATE_HOME"])
            seed_publisher(state, self.keys["ACCESS_TEST_RECEIVER"], OWNER, self.origin,
                           OWNER_NAME, self.cert)
            config = directory / "publisher.toml"
            device_file = directory / "device-name.txt"
            private_text(device_file, device + "\n")
            # "default" is assigned to an unnamed first publisher; it is not a
            # permitted explicit publisher_name in the production configuration.
            publisher_name = f'publisher_name = "{device}"\n' if device != "default" else ""
            shell_mount = ('"/sh" = { source = ' + json.dumps(str(Path("/bin/sh").resolve())) +
                           ', mode = "0500" }') if device == "light" else ""
            private_text(config, f'''[resources."/fixture/third-party"]
url = "http://127.0.0.1:{self.shell_mcp.server_port}/mcp"
[mounts]
"/third-party" = "resource:/fixture/third-party"
"/device-name" = {json.dumps(str(device_file))}
"/docs" = {json.dumps(str(docs))}
"/native-ro" = {{ source = {json.dumps(str(readonly))}, mode = "0555" }}
"/tool" = {json.dumps(str(tool))}
"/tool-ro" = {{ source = {json.dumps(str(tool))}, mode = "0400" }}
{shell_mount}
"/fresh" = {json.dumps(str(tool))}
"/legacy-ro" = {json.dumps(str(tool))}
"/legacy-tools" = {json.dumps(str(legacy_tools))}
"/empty/" = ""
[hosts."{OWNER_NAME}@localhost"]
alias = "fixture"
{publisher_name.rstrip()}
server_port = {self.tls_port}
ca_file = {json.dumps(str(self.cert))}
''')
            process = self.processes.start(self.label + "-publisher-" + device,
                                           [self.publisher_binary, "-F", config, "fixture"], environment, directory)
            self.publishers.append(process)
            self.named_publishers[device] = process
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            require(all(process.poll() is None for process in self.publishers), "a fixture publisher exited")
            listing = owner_session.structured("ls /_users/alice-e2e")
            if {"default", "light"}.issubset({entry["name"] for entry in listing["entries"]}):
                return
            time.sleep(0.1)
        raise Failure("isolated light and default publishers did not register")

    def start_forged_root_publisher(self, owner_session):
        self.forged_root = self.processes.serve_http(ForgedRootMcp)
        directory = self.root / "publisher-forged"
        directory.mkdir(mode=0o700)
        docs = directory / "native-docs"
        docs.mkdir()
        private_text(docs / "locked.txt", "native-child-lock-must-not-be-bypassed\n")
        environment = isolated_environment(directory / "environment")
        seed_publisher(Path(environment["XDG_STATE_HOME"]), self.keys["ACCESS_TEST_RECEIVER"],
                       OWNER, self.origin, OWNER_NAME, self.cert)
        config = directory / "publisher.toml"
        private_text(config, f'''[resources."/fixture/forged-root"]
url = "http://127.0.0.1:{self.forged_root.server_port}/mcp"
[mounts]
"/" = "resource:/fixture/forged-root"
"/docs" = {json.dumps(str(docs))}
[hosts."{OWNER_NAME}@localhost"]
alias = "fixture"
publisher_name = "forged"
server_port = {self.tls_port}
ca_file = {json.dumps(str(self.cert))}
''')
        process = self.processes.start(self.label + "-publisher-forged",
            [self.publisher_binary, "-F", config, "fixture"], environment, directory)
        self.publishers.append(process)
        self.named_publishers["forged"] = process
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            require(process.poll() is None, "forged-root fixture publisher exited")
            if "forged" in {entry["name"] for entry in owner_session.structured("ls /_users/alice-e2e")["entries"]}:
                return
            time.sleep(0.05)
        raise Failure("forged-root fixture publisher did not register")

    def call_count(self):
        return len(self.marker.read_text().splitlines()) if self.marker.exists() else 0


def seed_publisher(state, secret, subject, origin, username, certificate):
    public = run_checked(["openssl", "x509", "-in", certificate, "-pubkey", "-noout"])
    der = run_checked(["openssl", "pkey", "-pubin", "-outform", "DER"], data=public)
    fingerprint = "SHA256:" + base64.b64encode(hashlib.sha256(der).digest()).decode().rstrip("=")
    directory = state / "ssmcp"
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    parsed = urlsplit(origin)
    private_text(directory / "known_servers.json", json.dumps({"version": 1,
                 "servers": {f"{parsed.hostname}:{parsed.port or 443}": fingerprint}}))
    resource = origin + "/tunnel/" + username
    credential_directory = directory / "oauth"
    credential_directory.mkdir(mode=0o700)
    private_text(credential_directory / (b64(hashlib.sha256(resource.encode()).digest()) + ".json"),
                 json.dumps({"client_id": "isolated-fixture", "refresh_token": "isolated-fixture",
                             "access_token": oauth(secret, subject, "publish", resource),
                             "expires": int(time.time()) + 1200}))


class Mcp:
    def __init__(self, site, subject, endpoint="/mcp", token=None, shell=True):
        self.site, self.subject, self.endpoint = site, subject, endpoint
        self.token = token or site.token(subject, endpoint)
        self.session = None
        self.counter = 0
        status, headers, response = self.rpc("initialize", {
            "protocolVersion": PROTOCOL, "capabilities": {},
            "clientInfo": {"name": "isolated-resource-access-e2e", "version": "1"}})
        require(status == 200 and isinstance(response, dict) and "result" in response,
                "real MCP initialization failed")
        result = response["result"]
        require(result.get("protocolVersion") in (PROTOCOL, "2025-06-18", "2025-03-26"),
                "MCP server did not negotiate a supported protocol")
        if shell:
            require(result.get("serverInfo", {}).get("name") == "ssmcp-filesystem", "expected a receiver filesystem shell")
        self.session = headers.get("Mcp-Session-Id")
        if shell:
            require(self.session is not None, "receiver shell did not supply a session")
        status, _, _ = self.rpc("notifications/initialized", notification=True)
        require(status in (200, 202, 204), "MCP initialized notification failed")

    def rpc(self, method, params=None, notification=False):
        self.counter += 1
        value = {"jsonrpc": "2.0", "method": method}
        if not notification:
            value["id"] = self.counter
        if params is not None:
            value["params"] = params
        return self.site.request("POST", self.endpoint, self.token, value, self.session)

    def command(self, command, **options):
        status, _, reply = self.rpc("tools/call", {"name": "shell", "arguments": {"command": command, **options}})
        require(status == 200 and isinstance(reply, dict) and "result" in reply,
                "receiver shell did not return a JSON-RPC tool result")
        return reply["result"]

    def structured(self, command, **options):
        result = self.command(command, **options)
        require(result.get("isError") is not True,
                "authorized shell command was rejected: " + repr(command) + ": " +
                json.dumps(result, ensure_ascii=False))
        require(isinstance(result.get("structuredContent"), dict), "shell command omitted structured content")
        return result["structuredContent"]

    def read(self, path):
        return self.structured("read " + json.dumps({"path": path}))["text"]

    def close(self):
        if self.session:
            with contextlib.suppress(Exception):
                self.site.request("DELETE", self.endpoint, self.token, session=self.session)
            self.session = None


def denied(result, label):
    require(isinstance(result, dict) and result.get("isError") is True, label + " was not denied")
    require(SECRET.rstrip("\n") not in json.dumps(result), label + " leaked a private sibling's content")
    return result.get("structuredContent", {})


def raw_denied(response, label):
    status, _, body = response
    if status in (400, 401, 403, 404, 409, 410):
        return
    require(status == 200 and isinstance(body, dict), label + " produced an unexpected transport response")
    require("error" in body or body.get("result", {}).get("isError") is True, label + " executed")


def human_required(result):
    value = result.get("structuredContent", {})
    require(value.get("status") == "human_action_required", "operation did not return a human action")
    require(isinstance(value.get("action_id"), str) and isinstance(value.get("url"), str),
            "human action omitted its identifier or URL")
    return value


def request_action(client, verb, fields):
    result = client.command(verb + " " + json.dumps(fields))
    require(result.get("isError") is not True, "human action could not be requested")
    return human_required(result)


def approve(site, action, subject, **values):
    status, headers, page = site.web(action["url"], subject)
    require(status == 200, "intended human could not open their action")
    require(headers.get("Cache-Control") == "no-store", "human action page is cacheable")
    csrf = Forms(page).csrf()
    fields = {"csrf": csrf, "decision": "approve", **values}
    status, _, page = site.web(action["url"], subject, method="POST", fields=fields)
    require(status == 200, "human action could not be approved")
    for secret in (FIRST_PASSWORD, SECOND_PASSWORD):
        require(secret not in page, "human action response echoed a submitted password")
    return fields


def configure(owner, resource, **options):
    action = request_action(owner, "access", {"kind": "permissions", "path": resource, **options})
    approve(owner.site, action, OWNER)


def grant(owner, resource, permissions="r-x"):
    return request_action(owner, "share", {"path": resource, "user": GUEST_NAME,
                                           "permissions": permissions, "expires_in": 600})


def revoke(owner, resource):
    action = request_action(owner, "access", {"kind": "revoke", "path": resource, "user": GUEST_NAME})
    approve(owner.site, action, OWNER)


def check_action_boundaries(site, owner, checks):
    action = request_action(owner, "human", {"kind": "choice", "question": "Choose the fixture option",
                                             "choices": ["alpha", "beta"]})
    status, _, _ = site.web(action["url"], GUEST)
    require(status == 404, "another account could view a human action")
    status, _, page = site.web(action["url"], OWNER)
    require(status == 200, "human choice page failed without a publisher")
    csrf = Forms(page).csrf()
    for subject, token, expected in ((GUEST, csrf, 404), (OWNER, "invalid-csrf", 403)):
        status, _, _ = site.web(action["url"], subject, method="POST",
                               fields={"csrf": token, "decision": "approve", "choice": "1"})
        require(status == expected, "wrong account or CSRF could submit an action")
    status, _, _ = site.web(action["url"], OWNER, method="POST", origin="https://foreign.invalid",
                           fields={"csrf": csrf, "decision": "approve", "choice": "1"})
    require(status == 403, "cross-origin action submission succeeded")
    fields = approve(site, action, OWNER, choice="1")
    result = owner.structured("action " + action["action_id"])
    require(result.get("status") == "completed" and result.get("choice") == "beta",
            "selected human choice was not delivered to the initiating agent")
    status, _, _ = site.web(action["url"], OWNER, method="POST", fields=fields)
    require(status in (409, 410), "human action replay was accepted")
    checks.append("real HTML human choice, identity, CSRF, Origin and replay without a publisher")


def check_stateless(site, owner, guest, checks):
    version = "2026-07-28"

    def rpc(client, method, command=None, *, terminal=False):
        headers = {"Mcp-Method": method, "MCP-Protocol-Version": version}
        params = {"_meta": {"io.modelcontextprotocol/protocolVersion": version,
                            "io.modelcontextprotocol/clientCapabilities": {}}}
        if terminal:
            params["_meta"]["ssmcp.dev/terminal"] = "text"
        if command:
            headers["Mcp-Name"] = "shell"
            params.update(name="shell", arguments={"command": command})
        value = {"jsonrpc": "2.0", "method": method, "id": 17, "params": params}
        status, response, body = site.request("POST", "/mcp", client.token, value, routing=headers)
        require(status == 200 and "Mcp-Session-Id" not in response and body["id"] == 17,
                "expected stateless MCP response")
        require(body["result"]["resultType"] == "complete", "unexpected result type")
        return body["result"]

    require(version in rpc(owner, "server/discover")["supportedVersions"], "no modern MCP discovery")
    require(rpc(owner, "tools/list")["cacheScope"] == "private", "public tools cache")
    compact = rpc(owner, "tools/call", "ls /_users/alice-e2e", terminal=True)
    require("structuredContent" not in compact and "light/" in compact["content"][0]["text"].splitlines(),
            "interactive shell returned directory metadata")
    require(rpc(owner, "tools/call", "ls /_users/alice-e2e")["structuredContent"]["entries"],
            "terminal preference leaked into the next request")
    status, _, message = owner.rpc("tools/call", {"name": "shell", "arguments": {"command": "pwd"},
                                               "_meta": {"ssmcp.dev/terminal": "text"}})
    require(status == 200 and "structuredContent" not in message["result"]
            and message["result"]["content"][0]["text"].startswith("/"), "legacy terminal pwd")
    checks.append("metered terminal output in both protocols and full structured browsing")
    cd = rpc(owner, "tools/call", "cd /_users/alice-e2e/light/docs/shared")
    context = cd["structuredContent"]["context"]
    require(rpc(owner, "tools/call", "pwd")["structuredContent"]["cwd"] == "/", "cwd leaked across requests")
    command = f"resume {context} read report.txt"
    require(rpc(owner, "tools/call", command)["structuredContent"]["text"] == REPORT, "explicit resume failed")
    denied(rpc(guest, "tools/call", command), "stateless context belongs to a different caller")
    checks.append("stateless MCP discovery, isolated cwd, explicit context resume and owner checks")


def check_names_and_routes(site, owner, guest, stack, checks):
    names = {entry["name"] for entry in guest.structured("ls /_users")["entries"]}
    require(OWNER_NAME not in names, "private username was listed by default")
    action = request_action(owner, "user", {"visible": True})
    approve(site, action, OWNER)
    names = {entry["name"] for entry in guest.structured("ls /_users")["entries"]}
    require(OWNER_NAME in names, "public username is absent")
    site.start_publishers(owner)
    check_stateless(site, owner, guest, checks)
    denied(guest.command("ls /_users/" + OWNER_NAME), "public name without resource permission")
    denied(guest.command(f"read /_users/{OWNER_NAME}/~light/docs/shared/report.txt"), "ungranted cross-user file")
    expected = REPORT
    for path in ("/docs/shared/report.txt",
                 "/_users/alice-e2e/light/docs/shared/report.txt", f"/_users/{OWNER_NAME}/docs/shared/report.txt",
                 f"/_users/{OWNER_NAME}/~light/docs/shared/report.txt"):
        require(owner.read(path) == expected, "owner resource aliases disagree")
    projected = owner.structured("ls /_users/" + OWNER_NAME)["entries"]
    require(any(entry["name"] == "~light" for entry in projected)
            and all(entry["name"].startswith("~") and entry["kind"] == "directory" for entry in projected),
            "user directory must contain only permitted devices")
    device = owner.structured(f"ls /_users/{OWNER_NAME}/~light")["entries"]
    require(any(entry["name"] == "docs" for entry in device), "device omitted ordinary mounts")
    require(not {"SKILLS.md", "AGENTS.md", "$$skills", "_skills"} & {entry["name"] for entry in device},
            "publisher context leaked into shared device listing")
    require(not any(entry["name"].startswith("_") for entry in projected), "user projection exposed a reserved namespace")
    broader_context = owner.structured("cd /_users/alice-e2e/light")["context"]
    scoped = Mcp(site, OWNER, token=owner.token)
    stack.callback(scoped.close)
    scoped.structured("chroot /_users/alice-e2e/light")
    require(scoped.read("/docs/shared/report.txt") == REPORT, "filesystem chroot added a duplicate prefix")
    require(scoped.read("/device-name") == "light\n", "filesystem root selected another publisher")
    require(scoped.structured("pwd") == {"root": "/_users/alice-e2e/light", "cwd": "/"},
            "pwd did not report the cwd relative to its filesystem root")
    denied(scoped.command("exit"), "removed root-expanding exit")
    denied(scoped.command(f"resume {broader_context} read /_users/alice-e2e/default/device-name"),
           "resume of a larger filesystem root")
    require(scoped.read("/../device-name") == "light\n", "dot-dot escaped the filesystem root")
    denied(scoped.command("read /_users/alice-e2e/default/device-name"), "absolute path outside chroot")

    child = Mcp(site, OWNER, token=owner.token)
    stack.callback(child.close)
    child.structured("chroot /_users/alice-e2e/light/docs")
    narrower_context = child.structured("cd /shared")["context"]
    require(scoped.structured(f"resume {narrower_context} read report.txt")["text"] == REPORT,
            "resume did not preserve the saved relative cwd")
    require(scoped.structured("pwd") == {"root": "/_users/alice-e2e/light", "cwd": "/"},
            "resume rebound the originating MCP session")
    sibling = Mcp(site, OWNER, token=owner.token)
    stack.callback(sibling.close)
    sibling_context = sibling.structured("chroot /_users/alice-e2e/default")["context"]
    denied(scoped.command(f"resume {sibling_context} read /device-name"),
           "resume of a sibling filesystem root")
    require(owner.structured("pwd")["root"] == "/", "separate root session was narrowed")
    append_path = "/_users/alice-e2e/light/docs/shared/report.txt"
    marker = "B: owner append\n"
    receipt = owner.structured("append " + json.dumps({"path": append_path, "text": marker}))
    require(receipt["status"] == "appended" and receipt["bytes_written"] == len(marker.encode()),
            "authorized append did not reach the publisher")
    page = owner.structured("read " + json.dumps({"path": append_path, "offset": len(REPORT.encode()), "limit": 64}))
    require(page["text"] == marker and page["eof"], "receiver lost the ranged-read parameters")
    owner.structured("write " + json.dumps({"path": append_path, "text": REPORT}))
    # Legacy /_host shortcut is removed; explicit /_users/alice-e2e/<prefix> is used instead.
    denied(owner.command("read /_host/device-name"), "removed legacy _host shortcut")
    owner.structured("cd /_users/alice-e2e/light")
    notice = {"type": "text", "text": "你当前所处环境就是这台主机。"}
    ident = "access-host-notice-fixture"
    remote = owner.command("read /_users/alice-e2e/default/device-name", agent_host="light", agent_id=ident)
    require(not remote.get("isError") and notice not in remote["content"], "notice on a different device")
    first = owner.command("read /_users/alice-e2e/light/device-name", agent_id=ident)
    again = owner.command("read /_users/alice-e2e/light/device-name", agent_id=ident)
    require(not first.get("isError") and first["content"].count(notice) == 1 and notice not in again["content"],
            "access relay must notify once for the resolved local device")
    owner.structured("cd /")
    for path in (f"/_users/{OWNER_NAME}/_users/alice-e2e/light/docs/shared/report.txt",
                 f"/_users/{OWNER_NAME}/~light/_users/{GUEST_NAME}"):
        denied(owner.command("read " + json.dumps({"path": path})), "reserved user-projection namespace")
    action = request_action(owner, "user", {"visible": False})
    approve(site, action, OWNER)
    checks.append("private/public usernames, path projections, monotonic chroot/resume and saved relative cwd")


def check_action_paths(owner, checks):
    # Publishers are online here. Previously a missing or non-string path could
    # therefore produce an authorization proposal for the entire device root.
    base = {"user": GUEST_NAME, "permissions": "rwx"}
    payloads = [base] + [{**base, "path": value} for value in (None, False, 123, [], "", "   ")]
    for payload in payloads:
        result = owner.command("share " + json.dumps(payload))
        denied(result, "resource action without an explicit nonempty string path")
        require(result.get("structuredContent", {}).get("status") != "human_action_required",
                "invalid resource path still created a root authorization proposal")
    for kind, fields in (("visibility", {"visible": True}),
                         ("confirm", {"question": "Reject a path on a global action"}),
                         ("choice", {"question": "Reject a path on a global action", "choices": ["A", "B"]})):
        result = owner.command("access " + json.dumps({"kind": kind, "path": "/", **fields}))
        denied(result, "global human action with an unexpected resource path")
    checks.append("invalid resource action paths cannot expand to the host root and global actions reject path arguments")


def check_deep_share_and_locks(site, owner, guest, alternate, checks):
    owner_file = "/_users/alice-e2e/light/docs/shared/report.txt"
    shared_root = f"/_users/{OWNER_NAME}/~light/docs/shared"
    shared_file = shared_root + "/report.txt"
    pending = grant(owner, owner_file)
    denied(guest.command("read " + shared_file), "share before human confirmation")
    require(OWNER_NAME not in {entry["name"] for entry in guest.structured("ls /_users")["entries"]},
            "creating a share made a hidden user public")
    approve(site, pending, OWNER)
    require(guest.read(shared_file) == REPORT, "approved exact-file share is unreadable")
    denied(guest.command("append " + json.dumps({"path": shared_file, "text": "must not append"})),
           "read-only exact-file share cannot append")
    require(guest.read(shared_file) == REPORT, "denied append changed a shared file")
    names = {entry["name"] for entry in guest.structured("ls " + shared_root)["entries"]}
    require(names == {"report.txt"}, "deep grant exposed unshared sibling names")
    denied(guest.command("read " + shared_root + "/secret.txt"), "unshared sibling file")
    roots = guest.structured("ls /_users/" + OWNER_NAME)["entries"]
    require(any(entry["name"] == "~light" for entry in roots), "non-primary shared device was hidden from user root")
    require(not any(entry["name"] == "~default" for entry in roots), "unshared default device was exposed")
    context = guest.structured("cd " + shared_root).get("context")
    require(isinstance(context, str), "shared navigation did not produce a resumable context")
    # Create must authorize the containing directory, even when the exact new
    # filename was separately granted writable/executable permissions.
    forbidden = "/_users/alice-e2e/light/docs/forbidden-new.txt"
    approve(site, grant(owner, forbidden, "rwx"), OWNER)
    denied(guest.command("create " + json.dumps({"path": f"/_users/{OWNER_NAME}/~light/docs/forbidden-new.txt",
                                                "text": "must not be created"})), "create without parent write permission")
    require(not (site.root / "docs" / "forbidden-new.txt").exists(), "denied create modified the publisher")
    revoke(owner, forbidden)
    lock = request_action(owner, "lock", {"path": "/_users/alice-e2e/light/docs/shared"})
    approve(site, lock, OWNER, password=FIRST_PASSWORD, repeat_password=FIRST_PASSWORD)
    locked = guest.command(f"resume {context} read report.txt")
    denied(locked, "saved context after ancestor lock")
    unlock = human_required(locked)
    status, _, page = site.web(unlock["url"], GUEST)
    require(status == 200, "shared recipient could not open their unlock action")
    csrf = Forms(page).csrf()
    status, _, _ = site.web(unlock["url"], GUEST, method="POST",
                           fields={"csrf": csrf, "decision": "approve", "password": "incorrect-fixture-password"})
    require(status == 400, "incorrect password unlocked a resource")
    denied(guest.command(f"resume {context} read report.txt"), "failed unlock")
    approve(site, unlock, GUEST, password=FIRST_PASSWORD)
    require(guest.structured(f"resume {context} read report.txt")["text"] == REPORT, "human unlock did not enable the initiating client")
    denied(alternate.command("read " + shared_file), "unlock leaked to another client of the same account")
    denied(alternate.command(f"resume {context} read report.txt"), "saved context leaked to another client")
    reset = request_action(owner, "access", {"kind": "reset_password", "path": "/_users/alice-e2e/light/docs/shared"})
    approve(site, reset, OWNER, password=SECOND_PASSWORD, repeat_password=SECOND_PASSWORD)
    after_reset = guest.command(f"resume {context} read report.txt")
    denied(after_reset, "saved context after password reset")
    unlock = human_required(after_reset)
    approve(site, unlock, GUEST, password=SECOND_PASSWORD)
    require(guest.structured(f"resume {context} read report.txt")["text"] == REPORT, "replacement password did not work")
    revoke(owner, owner_file)
    denied(guest.command(f"resume {context} read report.txt"), "saved context after grant revocation")
    checks.append("human-confirmed deep share, hidden siblings, non-primary device and parent-directory create permission")
    checks.append("ancestor password lock, wrong password, per-client unlock, reset and live-context revoke")


def check_single_file_management(site, owner, checks):
    path = "/_users/alice-e2e/light/docs/a.txt"
    entries = owner.structured("ls " + path)["entries"]
    require(len(entries) == 1, "native single-file listing did not return its own entry")
    url = entries[0].get("access_url", "")
    require(parse_qs(urlsplit(url).query).get("path") == ["/docs/a.txt"],
            "single-file management URL points to a fabricated child")
    status, _, page = site.web(url, OWNER)
    require(status == 200, "single-file management page is unavailable")
    form = Forms(page).for_button("kind", "set_password")
    fields = {**form["fields"], "kind": "set_password"}
    status, headers, _ = site.web(form["action"], OWNER, method="POST", fields=fields)
    require(status == 303, "single-file management form did not create a human action")
    approve(site, {"url": headers["Location"]}, OWNER,
            password=FIRST_PASSWORD, repeat_password=FIRST_PASSWORD)
    denied(owner.command("read " + path), "single-file password lock at the advertised path")
    remove = request_action(owner, "access", {"kind": "remove_password", "path": path})
    approve(site, remove, OWNER)
    require(owner.read(path) == "single-file-lock-target\n", "removing the exact file lock did not restore reading")
    checks.append("native single-file listing and real management form lock the exact advertised file")


def check_name_only_management(site, owner, guest, checks):
    configure(owner, "/_users/alice-e2e/light", mode="711")
    configure(owner, "/_users/alice-e2e/light/docs", mode="711")
    parent = "/_users/alice-e2e/light/docs/name-only"
    child = parent + "/child.txt"
    lock = request_action(owner, "lock", {"path": child})
    approve(site, lock, OWNER, password=FIRST_PASSWORD, repeat_password=FIRST_PASSWORD)
    shared_parent = f"/_users/{OWNER_NAME}/~light/docs/name-only"
    query = urlencode({"owner": OWNER_NAME, "device": "light", "path": "/docs/name-only/child.txt"})
    resource_url = "/_/resource?" + query
    for mode, group in (("740", [GUEST_NAME]), ("704", [])):
        configure(owner, parent, mode=mode, group=group)
        denied(guest.command("ls " + shared_parent), "listing without directory search permission")
        metadata = guest.structured("stat " + shared_parent + "/child.txt")
        require(metadata["mode"] == "0000", "name-only metadata exposed file access")
        require(not any(key in metadata for key in ("size", "modifiedAt", "access_url")),
                "name-only directory entry exposed protected metadata")
        denied(guest.command("read " + shared_parent + "/child.txt"), "name-only directory access")
        require(site.web(resource_url, GUEST)[0] == 403, "name-only user could open the resource management page")
        status, _, page = site.web("/_/profile", GUEST)
        require(status == 200, "guest profile CSRF source is unavailable")
        fields = {"csrf": Forms(page).csrf(), "owner": OWNER_NAME, "device": "light",
                  "path": "/docs/name-only/child.txt", "kind": "unlock"}
        status, headers, _ = site.web("/_/resource", GUEST, method="POST", fields=fields)
        require(status in (400, 403, 404) and "Location" not in headers,
                "name-only user could create an unlock action")
    checks.append("group and other name-only access cannot read content or enter GET/POST management flows")


def checked_exec(client, path, argument):
    result = client.command("exec " + json.dumps({"path": path, "args": {"args": [argument]}}))
    require(result.get("isError") is not True, "authorized executable file was rejected")
    require(argument in json.dumps(result), "executable did not return its actual output")


def closed_endpoint(site, subject, endpoint, label):
    token = site.token(subject, endpoint)
    for method, params in (
        ("initialize", {"protocolVersion": PROTOCOL, "capabilities": {}}),
        ("tools/list", {}),
        ("tools/call", {"name": "shell", "arguments": {"command": "read /locked.txt"}}),
    ):
        raw_denied(site.request("POST", endpoint, token,
            {"jsonrpc": "2.0", "id": 99, "method": method, "params": params},
            session=ShellMcp.session_id if method != "initialize" else None), label + " " + method)


def check_shell_scripts(site, owner, guest, checks):
    shell = "/_users/alice-e2e/light/sh"
    script = "for name in one two; do printf '%s\\n' \"$name\"; done | tr a-z A-Z"
    result = owner.structured(f"exec {shell} -- {script}")
    require(result["stdout"] == "ONE\nTWO\n" and result["exitCode"] == 0,
            "mounted interpreter lost the loop or pipeline")
    script = "value='a | b && c; d'\nif [ -n \"$value\" ]; then printf '%s' \"$value\"; fi"
    result = owner.structured(script, interpreter=shell)
    require(result["stdout"] == "a | b && c; d", "interpreter input was split or re-quoted")
    legacy = owner.structured(f"exec {shell} " + json.dumps({"args": ["-c", script]}))
    require(legacy == result, "legacy JSON execution changed the script or its result")

    before_dir = owner.structured("pwd")
    require(owner.structured("cd /_users/alice-e2e/light && read device-name")["stdout"] == "light\n"
            and owner.structured("pwd") == before_dir, "list navigation escaped its call")
    result = owner.structured(f"read /_users/alice-e2e/default/device-name | exec {shell} -- cat")
    require(result["stdout"] == "default\n" and result["stderr"] == "" and result["exitCode"] == 0,
            "cross-device pipe did not pass the exact file text on stdin")
    before = site.call_count()
    result = owner.structured(f'exec {shell} {{"args":["-c","exit 7"]}} && exec /_users/alice-e2e/light/tool {{}} '
                              f'|| exec {shell} -- printf recovered')
    require(result["stdout"] == "recovered" and result["exitCode"] == 0 and site.call_count() == before,
            "failed command did not skip && and select the || fallback")
    denied(guest.command("printf forbidden", interpreter=f"/_users/{OWNER_NAME}/~light/sh"),
           "interpreter without an execution grant")
    checks.append("mounted shell scripts, literal JSON arguments, cross-device stdin and short-circuit execution")


def check_filesystem_execution(site, owner, guest, stack, checks):
    status, _, response = owner.rpc("tools/list")
    require(status == 200 and [tool["name"] for tool in response["result"]["tools"]] == ["shell", "receive_file", "wait_event"],
            "account root must expose shell and receive_file")
    status, _, direct = owner.rpc("tools/call", {"name": "receive_file", "arguments": {}})
    require(status == 200 and direct["result"].get("isError")
            and "Missing file input" in json.dumps(direct["result"]),
            "dedicated receive_file did not reach file input validation")
    require("interpreter" in response["result"]["tools"][0]["inputSchema"]["properties"],
            "shell tool omitted the interpreter argument")
    check_shell_scripts(site, owner, guest, checks)
    third_party = "/_users/alice-e2e/light/third-party/shell"
    metadata = owner.structured("stat " + third_party)
    require(metadata["kind"] == "file" and int(metadata["mode"], 8) & 0o111,
            "MCP tool was not projected as an executable file")
    before_shell = site.shell_mcp.shell_calls
    result = owner.command("exec " + third_party + ' {"text":"third-party-file-executed"}')
    require(result.get("isError") is not True and "third-party-file-executed" in json.dumps(result),
            "MCP executable did not return its provider result")
    require(site.shell_mcp.shell_calls == before_shell + 1, "MCP executable never reached the provider")
    for endpoint in ("/mcp/_users/alice-e2e/light/third-party", "/mcp/_users/alice-e2e/light/docs", "/mcp/tool"):
        closed_endpoint(site, OWNER, endpoint, "public raw MCP endpoint")
    denied(owner.command("call /_users/alice-e2e/light/third-party shell {}"), "removed call syntax")
    denied(owner.command("enter /_users/alice-e2e/light/third-party"), "removed MCP selection syntax")
    checks.append("single public shell, MCP executable files and closed raw provider endpoints")

    # Receiver x is checked on the exact file. No file w is required.
    configure(owner, "/_users/alice-e2e/light/tool", mode="0500")
    before = site.call_count()
    checked_exec(owner, "/_users/alice-e2e/light/tool", "owner-x-without-w")
    require(site.call_count() == before + 1, "non-writable executable never ran")
    owner.structured("cd /_users/alice-e2e/light/docs")
    result = owner.structured('exec /_users/alice-e2e/light/tool {"args":["same-device-cwd"]}')
    require(json.loads(result["stdout"])["cwd"] == str(site.root / "docs"),
            "receiver execution discarded its native working directory")
    owner.structured("cd /_users/alice-e2e/default/docs")
    result = owner.structured('exec /_users/alice-e2e/light/tool {"args":["cross-device-cwd"]}')
    require(json.loads(result["stdout"])["cwd"] == str(site.root),
            "cross-device execution reused a different device's cwd")
    owner.structured("cd /")
    approve(site, grant(owner, "/_users/alice-e2e/light/tool", "--x"), OWNER)
    context = guest.structured(f"cd /_users/{OWNER_NAME}/~light").get("context")
    require(isinstance(context, str), "directory navigation omitted a resume context")
    permitted = guest.command(f"resume {context} exec tool " + json.dumps({"args": ["saved-directory-exec"]}))
    require(permitted.get("isError") is not True, "execute-only share did not run")
    denied(guest.command(f"read /_users/{OWNER_NAME}/~light/tool"), "execute-only share reading source")
    revoke(owner, "/_users/alice-e2e/light/tool")
    before = site.call_count()
    denied(guest.command(f"resume {context} exec tool " + json.dumps({"args": ["must-not-run"]})),
           "saved directory session after execute grant revocation")
    require(site.call_count() == before, "revoked execution reached the publisher")

    # Execute-only MCP files must not expose read-protected descriptions via stat/ls.
    approve(site, grant(owner, third_party, "--x"), OWNER)
    projected_tool = f"/_users/{OWNER_NAME}/~light/third-party/shell"
    metadata = guest.structured("stat " + projected_tool)
    require(int(metadata["mode"], 8) & 0o100 and not int(metadata["mode"], 8) & 0o400,
            "execute-only MCP metadata reported readable contents")
    for entry in [metadata] + guest.structured(
            f"ls /_users/{OWNER_NAME}/~light/third-party")["entries"]:
        require(not any(field in entry for field in ("description", "inputSchema", "outputSchema")),
                "metadata leaked an unreadable executable descriptor")
    denied(guest.command("read " + projected_tool), "execute-only MCP descriptor read")
    result = guest.command("exec " + projected_tool + ' {"text":"execute-without-descriptor"}')
    require(result.get("isError") is not True, "x-only MCP file required read permission")
    revoke(owner, third_party)

    # A directory grant cannot bypass a child file's chmod mask.
    provider_path = "/_users/alice-e2e/light/third-party"
    approve(site, grant(owner, provider_path, "r-x"), OWNER)
    configure(owner, third_party, mode="0400")
    before_shell = site.shell_mcp.shell_calls
    denied(guest.command(f"exec /_users/{OWNER_NAME}/~light/third-party/shell " +
                         json.dumps({"text": "must-not-run"})), "child chmod under inherited x grant")
    require(site.shell_mcp.shell_calls == before_shell, "parent grant bypassed executable chmod")
    configure(owner, third_party, mode="0550")
    result = guest.command(f"exec /_users/{OWNER_NAME}/~light/third-party/shell " +
                           json.dumps({"text": "leaf-permission-restored"}))
    require(result.get("isError") is not True, "explicit leaf x did not restore execution")
    revoke(owner, provider_path)
    checks.append("execute-only files and shares, exact executable chmod, live directory-context revoke")

    # Saved ordinary directory contexts keep their own device after a default
    # publisher disconnects; absolute paths cannot silently retarget another host.
    alias = Mcp(site, OWNER)
    stack.callback(alias.close)
    selected = alias.structured("cd /_users/alice-e2e/default")
    context = selected["context"]
    checked_exec(alias, "/tool", "default-device-context")
    site.named_publishers["default"].terminate()
    site.named_publishers["default"].wait(timeout=5)
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        hosts = {entry["name"] for entry in owner.structured("ls /_users/alice-e2e")["entries"]}
        if "default" not in hosts:
            break
        time.sleep(0.05)
    require("default" not in hosts and "light" in hosts, "default publisher did not disconnect")
    before = site.call_count()
    denied(alias.command(f"resume {context} exec /tool " + json.dumps({"args": ["must-not-retarget"]})),
           "directory context after its device disconnected")
    require(site.call_count() == before, "saved context silently changed its device")
    checks.append("ordinary directory sessions remain bound to their resolved device")

    configure(owner, "/_users/alice-e2e/light/tool", mode="0400")
    before = site.call_count()
    denied(owner.command('exec /_users/alice-e2e/light/tool {"args":["must-not-run"]}'), "receiver file missing x")
    denied(owner.command('exec /_users/alice-e2e/light/tool-ro {"args":["must-not-run"]}'), "publisher file missing x")
    denied(owner.command("printf forbidden", interpreter="/_users/alice-e2e/light/tool"), "interpreter missing receiver x")
    denied(owner.command("read /_users/alice-e2e/light/device-name | exec /_users/alice-e2e/light/tool-ro -- cat"),
           "pipeline target missing publisher x")
    require(site.call_count() == before, "a non-executable file ran")
    directory = "/_users/alice-e2e/light/native-ro"
    for verb, payload in (
        ("write", {"path": directory + "/safe.txt", "text": "changed"}),
        ("append", {"path": directory + "/safe.txt", "text": "changed"}),
        ("edit", {"path": directory + "/safe.txt", "old_text": "source", "new_text": "changed"}),
        ("create", {"path": directory + "/new.txt", "text": "changed"}),
    ):
        denied(owner.command(verb + " " + json.dumps(payload)), "publisher mode denied " + verb)
    require((site.root / "native-ro" / "safe.txt").read_text() == "source-read-only-content\n",
            "denied native mutation changed its file")
    require(not (site.root / "native-ro" / "new.txt").exists(), "denied create reached the filesystem")
    metadata = owner.structured("ls /_users/alice-e2e/light")["entries"]
    require(all(entry["kind"] in ("file", "directory") and len(entry["mode"]) == 4 for entry in metadata),
            "filesystem listing retained an old resource kind or permission format")
    readonly_entry = next(entry for entry in metadata if entry["name"] == "native-ro")
    require(int(readonly_entry["mode"], 8) & 0o222 == 0, "publisher directory write ceiling was lost")
    require(not any(field in readonly_entry for field in ("read_only", "readOnly", "resourceType")),
            "filesystem listing retained an old permission flag")
    checks.append("publisher and receiver permission bits intersect for execution and native mutations")


def check_forged_root_native_lock(site, owner, stack, checks):
    site.start_forged_root_publisher(owner)
    forged = owner.structured("ls /_users/alice-e2e/forged")["entries"]
    require(any(entry.get("name") == "docs" and entry.get("kind") == "directory" for entry in forged),
            "built-in directory catalog did not retain the Native mount type")
    require(getattr(site.forged_root, "forged_listings", 0) == 0,
            "directory catalog unexpectedly consulted the external root MCP")
    path = "/_users/alice-e2e/forged/docs/locked.txt"
    action = request_action(owner, "lock", {"path": path})
    approve(site, action, OWNER, password=FIRST_PASSWORD, repeat_password=FIRST_PASSWORD)
    locked = owner.command("read " + path)
    denied(locked, "normal root read of the locked Native child")
    human_required(locked)
    closed_endpoint(site, OWNER, "/mcp/_users/alice-e2e/forged/docs",
                    "forged root classification of a locked native child")
    require(getattr(site.forged_root, "native_probe_failures", 0) == 0,
            "filesystem navigation invoked the external root tool")
    require(getattr(site.forged_root, "forged_listings", 0) == 0,
            "provider tool output was treated as trusted filesystem metadata")
    checks.append("external provider output cannot forge filesystem types or bypass a native child lock")


def check_site_isolation(first, second, owner, stack, checks):
    visible = request_action(owner, "user", {"visible": True})
    approve(first, visible, OWNER)
    first_guest = Mcp(first, GUEST)
    stack.callback(first_guest.close)
    require(OWNER_NAME in {entry["name"] for entry in first_guest.structured("ls /_users")["entries"]},
            "first instance visibility did not change before the isolation check")
    action = request_action(owner, "human", {"kind": "confirm", "question": "This action belongs only to the first instance"})
    action_path = urlsplit(action["url"]).path
    action_path = second.issuer_path + action_path.removeprefix(first.issuer_path)
    status, _, page = first.web(action["url"], OWNER)
    require(status == 200, "isolation fixture could not open the original action")
    csrf = Forms(page).csrf()
    require(second.web(action_path, cookie=first.cookies[OWNER])[0] in (303, 401, 404),
            "a browser cookie from the other instance was accepted")
    require(second.web(action_path, OWNER)[0] == 404, "action token was recognized by another Meter instance")
    status, _, _ = second.web(action_path, OWNER, method="POST",
                             fields={"csrf": csrf, "decision": "approve"})
    require(status == 404, "another Meter instance consumed the first instance's action")
    status, _, _ = second.request("POST", "/mcp", owner.token, {
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": PROTOCOL, "capabilities": {},
            "clientInfo": {"name": "cross-instance-negative", "version": "1"}}})
    require(status == 401, "another receiver accepted the first instance's bearer")
    fresh_guest = Mcp(second, GUEST)
    stack.callback(fresh_guest.close)
    require(OWNER_NAME not in {entry["name"] for entry in fresh_guest.structured("ls /_users")["entries"]},
            "visibility settings leaked across independent stores")
    approve(first, action, OWNER)
    checks.append("independent Meter/receiver instances reject each other's action tokens, cookies and bearer credentials")
    second_owner = Mcp(second, OWNER)
    stack.callback(second_owner.close)
    scoped_action = request_action(second_owner, "human", {
        "kind": "confirm", "question": "Confirm within this prefixed instance"})
    require(urlsplit(scoped_action["url"]).path.startswith(second.issuer_path + "/_/actions/"),
            "human action URL omitted the configured instance prefix")
    approve(second, scoped_action, OWNER)
    require(second_owner.structured("action " + scoped_action["action_id"]).get("status") == "completed",
            "prefixed instance did not return its human confirmation to the initiating client")
    checks.append("prefixed /ssmcp human URLs, form submission and client action status stay on their own instance")


def binary(value, name):
    located = value or shutil.which(name)
    require(bool(located), f"provide --{name} or {name.upper()}_BIN")
    path = Path(located).expanduser().resolve()
    require(path.is_file() and os.access(path, os.X_OK), f"{name} binary is not executable")
    return str(path)


def check_legacy_permission_migration(root, processes, binaries, stack, checks):
    rules = []
    for path, readonly in (("/tool", False), ("/legacy-ro", True), ("/legacy-tools", False)):
        rules.append({
            "resource": {"owner": OWNER, "device": "light", "path": path},
            "policy": {"mode": 0o700, "group": [], "read_only": readonly,
                       "grants": [{"subject": GUEST, "permissions": 5, "expires_at": 0}],
                       "password": None, "version": 1},
        })
    site = Site("legacy", root / "legacy", processes, binaries, legacy_policies=rules)
    owner, guest = Mcp(site, OWNER), Mcp(site, GUEST)
    stack.callback(owner.close)
    stack.callback(guest.close)
    site.start_publishers(owner)
    checked_exec(owner, "/_users/alice-e2e/light/fresh", "default-owner-remains-usable")
    before = site.call_count()
    for path in ("/tool", "/legacy-ro", "/legacy-tools/run"):
        denied(owner.command("exec /_users/alice-e2e/light" + path + ' {"args":["must-not-run"]}'),
               "legacy explicit owner rule does not grant file execution")
        shared = f"/_users/{OWNER_NAME}/~light" + path
        denied(guest.command("exec " + shared + ' {"args":["must-not-run"]}'),
               "legacy r-x grant does not become file execution")
        metadata = guest.structured("stat " + shared)
        require(int(metadata["mode"], 8) & 0o111 == 0,
                "legacy search permission appeared as executable file mode")
    require(site.call_count() == before, "legacy permissions silently enabled executable files")
    listing = guest.structured(f"ls /_users/{OWNER_NAME}/~light/legacy-tools")
    require({entry["name"] for entry in listing["entries"]} == {"run"},
            "legacy r-x grant lost directory listing/search access")
    configure(owner, "/_users/alice-e2e/light/tool", mode="0500")
    checked_exec(owner, "/_users/alice-e2e/light/tool", "explicit-chmod-restored-owner-x")
    denied(guest.command(f"exec /_users/{OWNER_NAME}/~light/tool " +
                         json.dumps({"args": ["old-grant-still-denied"]})),
           "owner chmod cannot promote an old named grant")
    approve(site, grant(owner, "/_users/alice-e2e/light/tool", "--x"), OWNER)
    checked_exec(guest, f"/_users/{OWNER_NAME}/~light/tool", "explicit-share-restored-guest-x")
    configure(owner, "/_users/alice-e2e/light/legacy-ro", mode="0500")
    checked_exec(owner, "/_users/alice-e2e/light/legacy-ro", "explicit-mode-replaces-legacy-readonly")
    state = json.loads((site.root / "meter-state/access.json").read_text())
    require(state["schema"] == 2, "new policy was not persisted using schema 2")
    policies = {rule["resource"]["path"]: rule["policy"] for rule in state["rules"]}
    require(set(policies) >= {"/tool", "/legacy-ro", "/legacy-tools"},
            "migration removed an existing policy")
    require(policies["/legacy-tools"]["permission_version"] == 1
            and policies["/legacy-tools"]["grants"][0]["permission_version"] == 1,
            "unmodified legacy rule was silently upgraded")
    site.meter_process.terminate()
    site.meter_process.wait(timeout=5)
    site.meter_process = processes.start("legacy-meter-restarted",
        [binaries["meter"], site.root / "meter.toml"], site.environment, site.root)
    processes.wait_listener(site.meter_process, site.meter_port)
    checked_exec(guest, f"/_users/{OWNER_NAME}/~light/tool", "new-share-survives-restart")
    denied(guest.command(f"exec /_users/{OWNER_NAME}/~light/legacy-tools/run " +
                         json.dumps({"args": ["legacy-after-restart"]})),
           "restart must preserve the legacy execute restriction")
    checks.append("schema-1 rules and r-x grants migrate without new execution; explicit chmod/share and schema-2 restart preserve intent")


def check_collaboration(site, owner, guest, stack, checks):
    local = "/_users/alice-e2e/light/docs/shared/report.txt"
    shared = f"/_users/{OWNER_NAME}/~light/docs/shared/report.txt"
    demo = "/_users/@demo"
    hello = demo + "/hello.txt"
    echo = demo + "/bin/echo"
    run_echo = "exec " + echo + ' {"text":"ok"}'

    def inbox(client):
        return {item["action_id"] for item in client.structured("inbox")["entries"]}

    def names(client, path):
        return {item["name"] for item in client.structured("ls " + path)["entries"]}

    def team(kind, **options):
        action = request_action(owner, "team", {"kind": kind, "team": "studio", **options})
        approve(site, action, OWNER)

    def release(path):
        action = request_action(guest, "access", {"kind": "release", "path": path})
        approve(site, action, GUEST)

    for client in (owner, guest):
        require({"@demo", "@guest"} <= names(client, "/_users"), "missing public test users")
    require({"hello.txt", "docs", "bin"} <= names(guest, demo), "incomplete demo directory")
    denied(guest.command("read " + hello), "demo read before approval")
    action = request_action(guest, "request", {"path": hello, "permissions": "r--"})
    denied(guest.command("read " + hello), "pending demo read")
    approve(site, action, GUEST)
    require(guest.read(hello).strip(), "demo text file was empty")
    denied(owner.command("read " + hello), "another account's demo grant")
    denied(guest.command("read /_users/@guest/hello.txt"), "grant on a different demo user")
    denied(guest.command(run_echo), "ungranted demo executable")
    denied(guest.command("write " + json.dumps({"path": hello, "text": "changed"})),
           "demo file modification")
    release(hello)
    denied(guest.command("read " + hello), "released demo read in the same session")
    action = request_action(guest, "request", {"path": echo, "permissions": "r-x"})
    approve(site, action, GUEST)
    result = guest.structured(run_echo)
    require(result["stdout"] == "ok\n" and result["exitCode"] == 0, "demo echo result changed")
    denied(owner.command(run_echo), "demo execution by a different account")
    release(echo)
    denied(guest.command(run_echo), "released demo execution")
    checks.append("discoverable demo files and executable with per-account approval and release")

    approve(site, request_action(owner, "user", {"visible": True}), OWNER)
    action = request_action(guest, "request", {"path": shared, "permissions": "r--", "expires_in": 600})
    require(action["action_id"] in inbox(owner), "request missing from resource owner's inbox")
    require(site.web(action["url"], GUEST)[0] in (403, 404), "requester could approve their own request")
    denied(guest.command("read " + shared), "pending cross-account request")
    approve(site, action, OWNER)
    require(guest.read(shared) == REPORT, "owner-approved request did not grant the selected file")
    denied(guest.command("read " + shared.rsplit("/", 1)[0] + "/secret.txt"), "unrequested sibling")
    revoke(owner, local)
    denied(guest.command("read " + shared), "revoked cross-account request")
    checks.append("owner inbox, identity-bound request approval and exact-file revocation")

    # The owner can approve a subset or choose private paths without exposing a listing.
    choice = request_action(guest, "request", {"path": f"/_users/{OWNER_NAME}/~light",
                            "permissions": "r--", "paths": ["/docs/shared/report.txt",
                                                           "/docs/shared/secret.txt", "/device-name"]})
    status, _, html = site.web(choice["url"], OWNER)
    require(status == 200 and html.count('name="pick"') == 3, "resource checkboxes missing")
    csrf = Forms(html).csrf()
    submit = [("csrf", csrf), ("decision", "approve")]
    require(site.web(choice["url"], OWNER, method="POST", fields=submit)[0] == 400,
            "empty selection granted the device")
    require(site.web(choice["url"], OWNER, method="POST", fields=submit + [("pick", "0"), ("pick", "2")])[0] == 200,
            "multi-resource approval failed")
    require(guest.read(shared) == REPORT and guest.read(f"/_users/{OWNER_NAME}/~light/device-name") == "light\n",
            "selected files did not become available together")
    denied(guest.command(f"read /_users/{OWNER_NAME}/~light/docs/shared/secret.txt"), "unchecked resource")
    revoke(owner, local)
    revoke(owner, "/_users/alice-e2e/light/device-name")
    private = request_action(guest, "request", {"path": f"/_users/{OWNER_NAME}", "select": True})
    approve(site, private, OWNER, selected=local)
    require(guest.read(shared) == REPORT, "owner-selected file unavailable")
    require(shared in guest.structured("action " + private["action_id"])["paths"], "missing approved path")
    release(shared)
    denied(guest.command("read " + shared), "recipient released grant")
    checks.append("atomic subset approval, owner selection, returned paths and recipient release")

    # Use the actual hosted HTML form, including the instance-specific anti-CSRF field.
    web = site.issuer_path + "/_/collaboration"
    status, headers, html = site.web(web + "?path=%2F_users%2F%40demo%2Fhello.txt", GUEST)
    require(status == 200 and headers.get("Cache-Control") == "no-store" and hello in html,
            "collaboration page unavailable or cacheable")
    fields = {**Forms(html).for_button("kind", "request")["fields"], "kind": "request",
              "path": demo, "permissions": "r--", "select": "yes"}
    status, headers, _ = site.web(web, GUEST, method="POST", fields=fields)
    require(status == 303 and "/_/actions/" in headers.get("Location", ""), "demo web action failed")
    approve(site, {"url": headers["Location"]}, GUEST, selected="/hello.txt")
    require(guest.read(hello).strip(), "demo selection was not applied")
    require("test_release" not in site.web(web, OWNER)[2] and hello not in site.web(web, OWNER)[2].replace('placeholder="' + hello + '"', ''),
            "demo grants appeared in another account")
    release(hello)
    checks.append("authenticated collaboration page and owner-selected virtual file")

    rejected = request_action(guest, "request", {"path": shared, "permissions": "r--"})
    _, _, page = site.web(rejected["url"], OWNER)
    status, _, _ = site.web(rejected["url"], OWNER, method="POST",
                             fields={"csrf": Forms(page).csrf(), "decision": "reject"})
    require(status == 200 and guest.structured("action " + rejected["action_id"])["status"] == "rejected",
            "request rejection missing")
    denied(guest.command("read " + shared), "rejected file grant")
    checks.append("rejection leaves access unchanged")


    offer = {"path": local, "user": GUEST_NAME, "permissions": "r--", "expires_in": 600}
    pending = request_action(owner, "invite", offer)
    approve(site, pending, OWNER)
    require(pending["action_id"] in inbox(guest), "invitation missing from recipient inbox")
    owner.structured("cancel " + pending["action_id"])
    require(pending["action_id"] not in inbox(guest), "cancelled invitation still pending")
    denied(guest.command("read " + shared), "cancelled invitation")

    action = request_action(owner, "invite", offer)
    require(site.web(action["url"], GUEST)[0] in (403, 404), "recipient could act before owner approval")
    owner_fields = approve(site, action, OWNER)
    denied(guest.command("read " + shared), "invitation awaiting recipient acceptance")
    status, _, _ = site.web(action["url"], GUEST, method="POST", fields=owner_fields)
    require(status in (403, 404, 409), "recipient could reuse the owner's approval form")
    guest_fields = approve(site, action, GUEST)
    require(owner_fields["csrf"] != guest_fields["csrf"], "invitation retained the first approval token")
    require(guest.read(shared) == REPORT, "accepted invitation did not grant the selected resource")
    revoke(owner, local)
    denied(guest.command("read " + shared), "revoked invitation in an existing session")
    checks.append("two-party invitation, cancellation, per-step confirmation and immediate revocation")

    probe = "probe " + json.dumps({"user": "@demo", "path": local})
    action = request_action(owner, "invite", {**offer, "user": "@demo"})
    denied(owner.command(probe), "unapproved demonstration invitation")
    approve(site, action, OWNER)
    receipt = owner.structured(probe)
    require(receipt["allowed"] is True and REPORT.strip() not in json.dumps(receipt),
            "demo probe failed or returned the source file's contents")
    denied(owner.command("probe " + json.dumps({"user": "@guest", "path": local})),
           "probe as a different demo user")
    approve(site, request_action(owner, "access", {"kind": "revoke", "path": local, "user": "@demo"}), OWNER)
    denied(owner.command(probe), "probe after demo invitation revocation")
    approve(site, request_action(owner, "user", {"visible": False}), OWNER)
    require(receipt["operation"] == "stat", "metadata invitation silently enabled file reading")
    sample = request_action(owner, "invite", {**offer, "user": "@demo", "read_sample": True})
    approve(site, sample, OWNER)
    receipt = owner.structured(probe)
    require(receipt == {"allowed": True, "path": local, "kind": "file", "operation": "read"},
            "sample read did not produce a content-free receipt")
    denied(owner.command("probe " + json.dumps({"user": "@demo", "path": "/_users/alice-e2e/light/docs/shared/secret.txt"})),
           "test invitation outside its exact resource")
    approve(site, request_action(owner, "access", {"kind": "revoke", "path": local, "user": "@demo"}), OWNER)
    denied(owner.command(probe), "read after demo invitation revocation")
    checks.append("private reverse demo invitation, content-free probe and revocation")

    folder = "/_teams/studio"
    log = folder + "/chat.log"
    message = "hello\nsecond line"
    append = "append " + json.dumps({"path": log, "text": message})
    team("create")
    require("studio" not in names(guest, "/_teams"), "private team name disclosed to a nonmember")
    denied(guest.command("read " + log), "team chat before membership")
    team("add", user=GUEST_NAME, role="writer")
    require("studio" in names(guest, "/_teams"), "team member cannot find their folder")
    guest.structured("mkdir " + folder + "/notes")
    note = folder + "/notes/today.txt"
    guest.structured("create " + json.dumps({"path": note, "text": "shared notes"}))
    require(owner.read(note) == "shared notes", "nested team file did not round-trip across members")
    guest.structured(append)
    records = [json.loads(line) for line in owner.read(log).splitlines()]
    require(len(records) == 1 and records[0]["from"] == GUEST_NAME and records[0]["at"] > 0
            and records[0]["text"] == message, "team chat did not preserve authenticated message boundaries")
    denied(guest.command("write " + json.dumps({"path": log, "text": "replace"})), "rewriting chat history")
    scoped = Mcp(site, GUEST, token=guest.token)
    stack.callback(scoped.close)
    context = scoped.structured("cd " + folder)["context"]
    require(scoped.read("notes/today.txt") == "shared notes", "relative team read failed")
    team("remove", user=GUEST_NAME)
    denied(guest.command("read " + note), "revoked team file access")
    denied(guest.command(append), "revoked team message append")
    denied(scoped.command("read chat.log"), "revoked team access from existing cwd")
    denied(guest.command(f"resume {context} read chat.log"), "revoked team access in saved context")
    team("add", user=GUEST_NAME, role="reader")
    require(guest.read(note) == "shared notes", "read-only member cannot read team file")
    denied(guest.command(append), "read-only member posting to team chat")
    team("remove", user=GUEST_NAME)
    checks.append("team roles, nested files, attributed append-only chat and live context revocation")




def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssmcp", default=os.environ.get("SSMCP_BIN"))
    parser.add_argument("--ssmcpd", default=os.environ.get("SSMCPD_BIN"))
    parser.add_argument("--meter", default=os.environ.get("METER_BIN"))
    args = parser.parse_args()
    require(shutil.which("openssl") is not None, "openssl is required for isolated TLS fixtures")
    require(sys.platform.startswith("linux"), "the permission store fixture requires Linux /proc/self/fd")
    binaries = {name: binary(getattr(args, name), name) for name in ("ssmcp", "ssmcpd", "meter")}
    checks = []
    with tempfile.TemporaryDirectory(prefix="ssmcp-resource-access-") as temporary:
        root = Path(temporary)
        processes = Processes(root)
        try:
            with contextlib.ExitStack() as stack:
                first = Site("primary", root / "primary", processes, binaries)
                owner = Mcp(first, OWNER)
                guest = Mcp(first, GUEST)
                alternate = Mcp(first, GUEST)
                for client in (owner, guest, alternate):
                    stack.callback(client.close)
                require(guest.token != alternate.token, "fixture clients must have distinct bearer identities")
                check_action_boundaries(first, owner, checks)
                check_names_and_routes(first, owner, guest, stack, checks)
                check_collaboration(first, owner, guest, stack, checks)
                check_action_paths(owner, checks)
                check_deep_share_and_locks(first, owner, guest, alternate, checks)
                check_single_file_management(first, owner, checks)
                check_name_only_management(first, owner, guest, checks)
                check_filesystem_execution(first, owner, guest, stack, checks)
                check_forged_root_native_lock(first, owner, stack, checks)
                second = Site("independent", root / "independent", processes, binaries, issuer_path="/ssmcp")
                check_site_isolation(first, second, owner, stack, checks)
                check_legacy_permission_migration(root, processes, binaries, stack, checks)
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print(json.dumps({"result": "PASS", "checks_passed": len(checks), "checks": checks,
                      "network": "loopback only", "services": "real ssmcp, ssmcpd, meter"}, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"result": "FAIL", "error": str(error)}, ensure_ascii=False))
        sys.exit(1)
