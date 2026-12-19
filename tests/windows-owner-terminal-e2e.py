"""Native Windows owner-terminal acceptance with disposable loopback TLS/OAuth only."""
import base64
import contextlib
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import time

MCP = "/mcp"
OWNER = "/mcp/_/owner-windows-exec"


def encode(data):
    return base64.urlsafe_b64encode(data).decode("ascii").rstrip("=")


def token(secret, subject, scope, resource):
    audience = encode(hashlib.sha256(resource.encode()).digest())
    claims = f"gh-oauth1.{subject}~{scope}~{audience}.{int(time.time()) + 600}"
    return claims + "." + encode(hmac.digest(secret.encode(), claims.encode(), "sha256"))


def seed(state, origin, fingerprint, secret, subject, scope, path):
    root = state / "ssmcp"
    oauth = root / "oauth"
    oauth.mkdir(parents=True, exist_ok=True)
    authority = origin.removeprefix("https://")
    (root / "known_servers.json").write_text(
        json.dumps({"version": 1, "servers": {authority: fingerprint}}), encoding="utf8"
    )
    resource = origin + path
    name = encode(hashlib.sha256(resource.encode()).digest()) + ".json"
    (oauth / name).write_text(json.dumps({
        "client_id": "localhost-ci-fixture",
        "refresh_token": "synthetic-unused",
        "access_token": token(secret, subject, scope, resource),
        "expires": int(time.time()) + 600,
    }), encoding="utf8")


@contextlib.contextmanager
def running(argv, cwd, env, log):
    with log.open("wb") as stream:
        process = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.DEVNULL, stderr=stream)
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(5)


def wait_for(process, log, predicate, seconds, what):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        text = log.read_text(encoding="utf8", errors="replace")
        if predicate(text):
            return
        if process.poll() is not None:
            break
        time.sleep(.1)
    # Only label and exit status; no synthetic authorization contents in logs.
    raise RuntimeError(f"{what} not ready (exit={process.poll()})")


def tcp_ready(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=.2):
            return True
    except OSError:
        return False


def run(bin_dir, results, openssl):
    with tempfile.TemporaryDirectory(prefix="loopback-", dir=results) as temp:
        work = Path(temp)
        cert, key = work / "cert.pem", work / "key.pem"
        subprocess.run([openssl, "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj",
                        "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                        "-addext", "basicConstraints=critical,CA:FALSE",
                        "-keyout", key, "-out", cert], capture_output=True, check=True)
        pem = subprocess.check_output([openssl, "x509", "-in", cert, "-pubkey", "-noout"])
        spki = subprocess.check_output([openssl, "pkey", "-pubin", "-outform", "DER"], input=pem)
        fingerprint = "SHA256:" + base64.b64encode(hashlib.sha256(spki).digest()).decode().rstrip("=")
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        origin = f"https://localhost:{port}"
        secret = os.urandom(32).hex()
        server = work / "server.toml"
        server.write_text(f'''[server]
owner_terminal_enabled = true
listen = "127.0.0.1:{port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
public_url = "{origin}"
''', encoding="utf8")
        cfg = work / "client.toml"
        cfg.write_text(f'''[hosts."github-1@localhost"]
server_port = {port}
ca_file = "cert.pem"
publisher_name = "test-win"
[hosts."github-2@localhost"]
server_port = {port}
ca_file = "cert.pem"
''', encoding="utf8")
        owner, outsider = work / "owner-state", work / "outsider-state"
        seed(owner, origin, fingerprint, secret, "1", "publish", "/tunnel/github-1")
        seed(owner, origin, fingerprint, secret, "1", "mcp", MCP)
        seed(outsider, origin, fingerprint, secret, "2", "mcp", MCP)
        base_env = dict(os.environ)
        for name in ("SSMCP_TOKEN_KEY", "SSMCP_ENV_LOADED"):
            base_env.pop(name, None)
        owner_env = dict(base_env, XDG_STATE_HOME=str(owner))
        outsider_env = dict(base_env, XDG_STATE_HOME=str(outsider))
        daemon_log, publisher_log = work / "daemon.log", work / "publisher.log"
        tls = ssl.create_default_context(cafile=cert)

        def request_status(subject, path, payload):
            bearer = token(secret, subject, "mcp", origin + MCP)
            with contextlib.closing(http.client.HTTPSConnection("localhost", port, context=tls, timeout=8)) as conn:
                conn.request("POST", path, json.dumps(payload), headers={
                    "Authorization": "Bearer " + bearer, "Content-Type": "application/json",
                    "Accept": "application/json",
                })
                with conn.getresponse() as response:
                    response.read()
                    return response.status

        def raw(subject, path, payload, expected_status):
            status = request_status(subject, path, payload)
            if status != expected_status:
                raise RuntimeError(f"authorization status {status}, expected {expected_status}")

        def disconnected(payload):
            # Wait for relay lease cleanup, not a fixed timing assumption.
            deadline = time.monotonic() + 10
            probe = dict(payload, args=["/c", "exit 0"])
            while time.monotonic() < deadline:
                status = request_status("1", OWNER, probe)
                if status == 404:
                    return
                if status != 200:
                    raise RuntimeError(f"unexpected publisher cleanup status: {status}")
                time.sleep(.2)
            raise RuntimeError("stale publisher route remained visible")

        def terminal(account, shell, command, env):
            return subprocess.run([bin_dir / "ssmcp.exe", "-F", cfg, "route", "terminal",
                                   f"github-{account}@localhost", "test-win", shell, command],
                                  env=env, cwd=work, capture_output=True, text=True, timeout=80)

        def expect_owner(shell, command, marker):
            started = time.monotonic()
            result = terminal("1", shell, command, owner_env)
            if result.returncode != 0:
                raise RuntimeError(f"owner {shell} failed (exit={result.returncode})")
            response = json.loads(result.stdout)
            assert response["isError"] is False
            assert response["structuredContent"]["exitCode"] == 0
            assert response["structuredContent"]["stdout"].strip() == marker
            print(f"OWNER {shell} via native relay: PASS {time.monotonic() - started:.2f}s", flush=True)

        publisher_args = [bin_dir / "ssmcp.exe", "-F", cfg, "--windows-shell", "cmd",
                          "--windows-shell", "powershell", "github-1@localhost"]
        with running([bin_dir / "ssmcpd.exe", "-F", server], work,
                     dict(base_env, SSMCP_TOKEN_KEY=secret), daemon_log) as daemon:
            wait_for(daemon, daemon_log, lambda _: tcp_ready(port), 10, "native relay")
            with running(publisher_args, work, owner_env, publisher_log) as publisher:
                wait_for(publisher, publisher_log, lambda t: f"{origin}/mcp" in t, 20, "native publisher")
                for shell, command, marker in [
                    ("cmd", "echo SSMCP-OWNER-CMD", "SSMCP-OWNER-CMD"),
                    ("powershell", "Write-Output 'SSMCP-OWNER-PS'", "SSMCP-OWNER-PS"),
                ]:
                    expect_owner(shell, command, marker)
                denied = terminal("2", "cmd", "echo MUST-NOT-RUN", outsider_env)
                assert denied.returncode != 0 and "HTTP 404" in denied.stderr
                assert "MUST-NOT-RUN" not in denied.stdout
                print("CROSS-ACCOUNT direct device: PASS (404, no output)", flush=True)
                synthetic = {"terminal": "cmd", "device": "test-win", "args": ["/c", "echo MUST-NOT-RUN"]}
                raw("2", OWNER, dict(synthetic, owner="github-1"), 400)
                raw("2", "/mcp/_users/github-1/~test-win/_/owner-windows-exec", synthetic, 404)
                print("DELEGATED owner hint and shared projection: PASS (400/404)", flush=True)
            disconnected(synthetic)
            print("DISCONNECTED publisher session: PASS (404)", flush=True)
            with running(publisher_args, work, owner_env, publisher_log) as publisher:
                wait_for(publisher, publisher_log, lambda t: f"{origin}/mcp" in t, 20, "reconnected publisher")
                expect_owner("cmd", "echo SSMCP-OWNER-RECONNECT", "SSMCP-OWNER-RECONNECT")
                denied = terminal("2", "cmd", "echo MUST-NOT-RUN", outsider_env)
                assert denied.returncode != 0 and "HTTP 404" in denied.stderr
                assert "MUST-NOT-RUN" not in denied.stdout
                print("PUBLISHER RECONNECT / relay isolation: PASS", flush=True)
            disconnected(synthetic)
        assert daemon.poll() is not None and publisher.poll() is not None
        print("FIXTURE PROCESS CLEANUP: PASS", flush=True)


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
