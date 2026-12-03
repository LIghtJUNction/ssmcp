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


def verify_mount(port, mount, payload_size=0):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
    try:
        body = json.dumps({"method": "initialize", "id": 1, "payload": "x" * payload_size})
        connection.request("POST", f"{mount}?a=%2F", body, {
            "Authorization": "Bearer upstream-token",
        })
        with connection.getresponse() as response:
            assert response.status == 200, response.status
            assert response.headers["Mcp-Session-Id"] == "session"
            assert json.load(response) == {"id": 1, "path": "/upstream?a=%2F"}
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
        tls_port, alice_port, bob_port, local_port = reserve_ports(4)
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
        mounts = f'"/notes" = "http://127.0.0.1:{upstream.server_port}/upstream"'
        config.write_text(f"""
[local]
port = {local_port}
[local.mounts]
{mounts}
[hosts."alice@localhost"]
alias = "dev"
port = {alice_port}
server_port = {tls_port}
token_env = "ALICE_TOKEN"
ca_file = {ca_file}
[hosts."alice@localhost".mounts]
{mounts}
[hosts."bob@localhost"]
port = {bob_port}
server_port = {tls_port}
token_env = "BOB_TOKEN"
ca_file = {ca_file}
[hosts."bob@localhost".mounts]
{mounts.replace("/notes", "/search")}
""")
        env = dict(os.environ, ALICE_TOKEN=ALICE, BOB_TOKEN=BOB, PATH="")
        missing_daemon = scratch / "client-only"
        missing_daemon.mkdir()
        shutil.copy2(client, missing_daemon / "ssmcp")
        rejected = subprocess.run(
            [missing_daemon / "ssmcp", "-F", config],
            env=env, timeout=5, capture_output=True, text=True,
        )
        assert rejected.returncode != 0 and "cannot start local ssmcpd" in rejected.stderr

        with running([client, "-F", config], env) as process:
            wait_for_listener(process, local_port)
            verify_mount(local_port, "/notes")
            process.kill()
            process.wait(timeout=5)
            deadline = time.monotonic() + 5
            while True:
                with socket.socket() as probe:
                    probe.settimeout(0.2)
                    if probe.connect_ex(("127.0.0.1", local_port)) != 0:
                        break
                assert time.monotonic() < deadline, "daemon survived the loss of its CLI control pipe"
                time.sleep(0.03)

        with running([daemon, "-F", server], env) as process:
            wait_for_listener(process, tls_port)

            def denied(target, settings, message, config_path=config):
                report = subprocess.run(
                    [client, "-F", config_path, target], env=settings,
                    timeout=5, capture_output=True, text=True,
                )
                assert report.returncode != 0 and message in report.stderr, report.stderr

            denied("dev", dict(env, ALICE_TOKEN=BOB), "HTTP 401")
            untrusted = scratch / "untrusted.toml"
            untrusted.write_text(config.read_text().replace(f"ca_file = {ca_file}\n", ""))
            denied("dev", env, "certificate", untrusted)
            wrong_name = scratch / "wrong-name.toml"
            wrong_name.write_text(config.read_text().replace("alice@localhost", "alice@127.0.0.1"))
            denied("dev", env, "certificate", wrong_name)

            with running([client, "-F", config, "dev"], env):
                with ThreadPoolExecutor(max_workers=6) as requests:
                    calls = [
                        requests.submit(verify_mount, alice_port, "/notes", 64 * 1024)
                        for _ in range(6)
                    ]
                    for call in calls:
                        call.result()
                denied("alice@localhost", env, "HTTP 409")
                with running([client, "-F", config, "bob@localhost"], env):
                    verify_mount(bob_port, "/search")
                    wrong = http.client.HTTPConnection("127.0.0.1", bob_port, timeout=7)
                    wrong.request("GET", "/notes")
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
            offline = http.client.HTTPConnection("127.0.0.1", alice_port, timeout=7)
            offline.request("GET", "/notes")
            with offline.getresponse() as response:
                assert response.status == 503
            offline.close()
            with running([client, "-F", config, "alice@localhost"], env):
                verify_mount(alice_port, "/notes")
        upstream.shutdown()
        thread.join()
    print("PASS local daemon pairing and lifetime, HTTPS mounts, TLS validation, account isolation, and streaming")


if __name__ == "__main__":
    main()
