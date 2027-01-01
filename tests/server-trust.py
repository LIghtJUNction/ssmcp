#!/usr/bin/env python3
"""Exercise server identity decisions on actual TLS streams, before any HTTP."""
import argparse
import base64
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import select
import ssl
import subprocess
import tempfile
import threading
import time


def openssl(*args, data=None):
    return subprocess.run(["openssl", *map(str, args)], input=data,
                          capture_output=True, check=True).stdout


def public_key(cert):
    pem = openssl("x509", "-in", cert, "-pubkey", "-noout")
    der = openssl("pkey", "-pubin", "-outform", "DER", data=pem)
    return "SHA256:" + base64.b64encode(hashlib.sha256(der).digest()).decode().rstrip("=")


def certificate(root, name, ca, ca_key, *, existing_key=None, dns="localhost"):
    key, csr, cert = root / f"{name}.key", root / f"{name}.csr", root / f"{name}.pem"
    if existing_key is None:
        openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", key)
    else:
        key = existing_key
    openssl("req", "-new", "-key", key, "-subj", f"/CN={dns}", "-out", csr)
    extensions = root / f"{name}.ext"
    extensions.write_text(
        f"subjectAltName=DNS:{dns}\nbasicConstraints=critical,CA:FALSE\n"
        "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n"
    )
    openssl("x509", "-req", "-in", csr, "-CA", ca, "-CAkey", ca_key,
            "-set_serial", str(int.from_bytes(os.urandom(8), "big")), "-days", "1",
            "-extfile", extensions, "-out", cert)
    return cert, key


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def exchange(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        self.server.received.append((self.command, self.path, {name.lower(): value for name, value in self.headers.items()}, body))
        status, headers, payload = self.server.reply(self.path)
        callback = self.server.before_reply
        if callback is not None:
            callback(self.path)
        encoded = json.dumps(payload).encode() if payload is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.send_header("Connection", "close")
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(encoded)
        self.close_connection = True

    do_GET = exchange
    do_POST = exchange


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, cert, key):
        super().__init__(("127.0.0.1", 0), Handler)
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(cert, key)
        self.context.options |= ssl.OP_NO_TICKET
        self.context.num_tickets = 0
        self.socket = self.context.wrap_socket(self.socket, server_side=True)
        self.received = []
        self.reply = lambda _: (404, {}, None)
        self.before_reply = None
        self.thread = threading.Thread(target=self.serve_forever, daemon=True)
        self.thread.start()

    @property
    def authority(self):
        return f"localhost:{self.server_port}"

    @property
    def origin(self):
        return "https://" + self.authority

    def handle_error(self, *_):
        # A refused pin closes an established TLS connection without sending HTTP.
        pass

    def close(self):
        self.shutdown()
        self.server_close()
        self.thread.join(timeout=2)


def saved_authorization(state, resource, issuer):
    seed = resource.encode()
    if resource.split("/tunnel/")[0] + "/" != issuer:
        seed += b"\0" + issuer.encode()
    name = base64.urlsafe_b64encode(hashlib.sha256(seed).digest()).decode().rstrip("=")
    directory = state / "ssmcp" / "oauth"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = directory / f"{name}.json"
    path.write_text(json.dumps({"client_id": "fixture-client", "access_token": "fixture-access-secret",
                                "refresh_token": "fixture-refresh-secret", "expires": int(time.time()) + 600}))
    path.chmod(0o600)
    return path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", type=Path, required=True)
    args = parser.parse_args()
    client = args.bin_dir.resolve() / "ssmcp"
    with tempfile.TemporaryDirectory(prefix="ssmcp-trust-") as temporary, contextlib.ExitStack() as cleanup:
        root = Path(temporary)
        ca, ca_key = root / "ca.pem", root / "ca.key"
        openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                "-nodes", "-days", "1", "-subj", "/CN=SSMCP trust fixture CA",
                "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", ca_key, "-out", ca)
        first, first_key = certificate(root, "first", ca, ca_key)
        renewed, _ = certificate(root, "renewed", ca, ca_key, existing_key=first_key)
        changed, changed_key = certificate(root, "changed", ca, ca_key)
        wrong_name, wrong_name_key = certificate(root, "wrong-name", ca, ca_key, dns="elsewhere.invalid")
        expected, replacement = public_key(first), public_key(changed)
        assert expected == public_key(renewed) and expected != replacement
        server = Server(first, first_key)
        other = Server(changed, changed_key)
        cleanup.callback(server.close)
        cleanup.callback(other.close)
        state = root / "state"
        env = dict(os.environ, XDG_STATE_HOME=str(state))
        env.pop("SSMCP_DESKTOP_EVENTS", None)
        config = root / "publisher.toml"
        base_config = f'[hosts."tester@localhost"]\nserver_port = {server.server_port}\nca_file = {json.dumps(str(ca))}\n'
        config.write_text(base_config)
        argv = [str(client), "-F", str(config)]

        def command(*arguments, ok=True):
            result = subprocess.run([client, *arguments], env=env, capture_output=True, text=True, timeout=8)
            assert (result.returncode == 0) == ok, result.stderr
            return result

        def connect(*, background=True, message=None):
            before = len(server.received)
            result = subprocess.run(argv + (["--background"] if background else []) + ["tester@localhost"],
                                    env=env, input="yes\n", capture_output=True, text=True, timeout=8)
            assert result.returncode != 0, "fixture deliberately supplies no working publishing endpoint"
            if message is not None:
                assert message in result.stderr, result.stderr
            return result, len(server.received) - before

        result, received = connect(message="Untrusted server")
        assert received == 0 and expected in result.stderr and server.authority in result.stderr
        assert "trust add" in result.stderr and "fixture-access-secret" not in result.stderr
        _, received = connect(background=False, message="cannot ask for trust")
        assert received == 0, "piping yes must not silently trust an unknown endpoint"

        prefix = "ssmcp-event-v1 "
        assert prefix not in result.stderr
        desktop = subprocess.run(argv + ["tester@localhost"], input="yes\n",
                                 env=dict(env, SSMCP_DESKTOP_EVENTS="1"),
                                 capture_output=True, text=True, timeout=8)
        assert desktop.returncode != 0 and not server.received
        events = [json.loads(line[len(prefix):]) for line in desktop.stderr.splitlines()
                  if line.startswith(prefix)]
        assert len(events) == 1 and events[0]["type"] == "trust", events
        assert events[0]["authority"] == server.authority and events[0]["fingerprint"] == expected

        def terminal(*, background=False, answer=None, pause=0):
            import pty
            master, slave = pty.openpty()
            process = subprocess.Popen(argv + (["--background"] if background else []) + ["tester@localhost"],
                                       env=env, stdin=slave, stdout=slave, stderr=slave)
            os.close(slave)
            output = bytearray()
            deadline = time.monotonic() + 25
            sent = False
            try:
                while time.monotonic() < deadline:
                    if select.select([master], [], [], 0.1)[0]:
                        try:
                            output.extend(os.read(master, 65536))
                        except OSError:
                            break
                    if answer is not None and not sent and b"Type yes to continue" in output:
                        assert expected.encode() in output and len(server.received) == 0
                        time.sleep(pause)
                        assert len(server.received) == 0
                        os.write(master, answer.encode() + b"\n")
                        sent = True
                    if process.poll() is not None:
                        break
                process.wait(timeout=2)
                while select.select([master], [], [], 0)[0]:
                    try:
                        chunk = os.read(master, 65536)
                    except OSError:
                        break
                    if not chunk:
                        break
                    output.extend(chunk)
                assert process.returncode != 0
                return output.decode(errors="replace")
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                os.close(master)

        if os.name == "posix":
            text = terminal(background=True)
            assert "cannot ask for trust" in text and "Type yes to continue" not in text
            assert not server.received
            text = terminal(answer="no")
            assert "not accepted" in text and not server.received
            text = terminal(answer="yes" + " " * 125 + "no")
            assert "not accepted" in text and not server.received
            # Human confirmation must not inherit the 12-second network deadline.
            text = terminal(answer="yes", pause=13)
            assert "Trusted TLS identity" in text and len(server.received) == 2, text
            assert "deadline" not in text.lower()
        else:
            command("trust", "add", server.authority, expected)

        store = state / "ssmcp" / "known_servers.json"
        recorded = store.read_bytes()
        command("trust", "add", server.authority, expected)
        assert store.read_bytes() == recorded
        assert expected in command("trust", "list").stdout
        command("trust", "add", server.authority, replacement, ok=False)
        command("trust", "add", server.authority, "SHA256:any", ok=False)
        command("trust", "remove", server.authority, replacement, ok=False)
        assert store.read_bytes() == recorded
        if os.name == "posix":
            assert store.stat().st_mode & 0o777 == 0o600
        _, received = connect(message="publishing authorization required")
        assert received == 1
        server.context.load_cert_chain(renewed, first_key)
        _, received = connect(message="publishing authorization required")
        assert received == 1, "renewing a certificate with the same public key retains trust"
        server.context.load_cert_chain(changed, changed_key)
        result, received = connect(message="IDENTITY HAS CHANGED")
        assert received == 0 and expected in result.stderr and replacement in result.stderr
        server.context.load_cert_chain(wrong_name, wrong_name_key)
        result, received = connect(message="certificate")
        assert received == 0 and "IDENTITY HAS CHANGED" not in result.stderr
        server.context.load_cert_chain(first, first_key)
        config.write_text(base_config.replace(f"ca_file = {json.dumps(str(ca))}\n", ""))
        _, received = connect(message="certificate")
        assert received == 0, "a saved pin must never bypass normal CA verification"
        config.write_text(base_config)

        discovery = "/.well-known/oauth-protected-resource/tunnel/tester"
        server.reply = lambda _: (307, {"Location": other.origin + discovery}, None)
        other.reply = lambda _: (200, {}, {"resource": other.origin + "/tunnel/tester",
                                          "authorization_servers": [other.origin + "/"]})
        other.received.clear()
        result, received = connect(message="publisher discovery delegated by")
        assert received == 1 and not other.received and other.authority in result.stderr
        command("trust", "add", other.authority, replacement)
        _, received = connect(message="publishing authorization required")
        assert received == 1 and len(other.received) == 1
        server.reply = lambda _: (307, {"Location": "http://" + other.authority + discovery}, None)
        other.received.clear()
        _, received = connect(message="same path over HTTPS")
        assert received == 1 and not other.received

        # A separate relay is approved independently before sending the bearer token.
        server.reply = lambda _: (200, {}, {"resource": other.origin + "/tunnel/tester",
                                           "authorization_servers": [server.origin + "/"]})
        saved_authorization(state, other.origin + "/tunnel/tester", server.origin + "/")
        command("trust", "remove", other.authority, replacement)
        other.received.clear()
        result, _ = connect(message="publisher tunnel")
        assert not other.received and other.authority in result.stderr
        command("trust", "add", other.authority, replacement)
        other.reply = lambda _: (403, {}, None)
        connect(message="HTTP 403")
        assert len(other.received) == 1
        assert other.received[0][2]["authorization"] == "Bearer fixture-access-secret"

        # The transport address is not the TLS authority or SNI.
        server.reply = lambda _: (404, {}, None)
        other.reply = lambda path: (404, {}, None) if path == discovery else (403, {}, None)
        saved_authorization(state, server.origin + "/tunnel/tester", server.origin + "/")
        config.write_text(base_config + f'tunnel_connect = {{ address = "127.0.0.1:{other.server_port}" }}\n')
        other.received.clear()
        result, received = connect(message="IDENTITY HAS CHANGED")
        assert received == 0 and not other.received and server.authority in result.stderr
        other.context.load_cert_chain(first, first_key)
        _, received = connect(message="HTTP 403")
        assert received == 0 and len(other.received) == 2
        assert other.received[0][1] == discovery and "authorization" not in other.received[0][2]
        assert other.received[1][2]["authorization"] == "Bearer fixture-access-secret"
        config.write_text(base_config)

        # A key change between metadata and refresh is checked on the POST's own TLS stream.
        cache = saved_authorization(state, server.origin + "/tunnel/tester", server.origin + "/")
        saved = json.loads(cache.read_text())
        saved["expires"] = 0
        cache.write_text(json.dumps(saved))
        def refresh_metadata(path):
            if path == discovery:
                return 404, {}, None
            return 200, {}, {"issuer": server.origin + "/", "authorization_endpoint": server.origin + "/authorize",
                             "token_endpoint": server.origin + "/token"}
        server.reply = refresh_metadata
        server.before_reply = lambda path: server.context.load_cert_chain(changed, changed_key) if path != discovery else None
        before = len(server.received)
        result, received = connect(message="IDENTITY HAS CHANGED")
        assert received == 2 and all(request[0] == "GET" for request in server.received[before:])
        assert b"fixture-refresh-secret" not in b"".join(request[3] for request in server.received)
        assert "fixture-refresh-secret" not in result.stderr
        assert not list(store.parent.glob(".known_servers-*.tmp"))
        print("PASS server trust: first confirmation, noninteractive refusal, exact management, renewed/changed keys, CA/DNS validation, delegated authorities, TCP override, and zero credential HTTP before trust")


if __name__ == "__main__":
    main()
