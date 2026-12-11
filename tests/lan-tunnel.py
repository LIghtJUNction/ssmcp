#!/usr/bin/env python3
"""Exercise local account management and a real .local TLS publisher without OAuth."""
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
import tempfile

FIXTURE = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
TRUST = runpy.run_path(str(Path(__file__).with_name("server-trust.py")))


class Connection(http.client.HTTPSConnection):
    def __init__(self, hostname, port, tls):
        super().__init__(hostname, port, timeout=5, context=tls)
        # Emulate an OS mDNS result without altering system-wide network settings.
        self._create_connection = lambda address, timeout, source_address: socket.create_connection(
            ("127.0.0.1", address[1]), timeout, source_address
        )


def verify(client, daemon, root):
    ca, ca_key = root / "ca.pem", root / "ca.key"
    TRUST["openssl"](
        "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-nodes", "-days", "1", "-subj", "/CN=SSMCP LAN test",
        "-addext", "basicConstraints=critical,CA:TRUE",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", ca_key, "-out", ca,
    )
    host = socket.gethostname().split(".", 1)[0].lower() + ".local"
    cert, key = TRUST["certificate"](root, "receiver", ca, ca_key, dns=host)
    port, = FIXTURE["reserve_ports"](1)
    tls = ssl.create_default_context(cafile=ca)
    server = root / "server.toml"
    server.write_text(f'''
[server]
listen = "127.0.0.1:{port}"
cert = "{cert.name}"
key = "{key.name}"

[lan]
accounts_dir = "accounts"
''')
    env = dict(os.environ, XDG_STATE_HOME=str(root / "state"))
    env.pop("SSMCP_TOKEN_KEY", None)

    def accounts(*args, check=True):
        return subprocess.run(
            [daemon, "-F", server, "accounts", *args],
            env=env, text=True, capture_output=True, timeout=5, check=check,
        )

    alice = accounts("add", "alice").stdout.strip()
    bob = accounts("add", "bob").stdout.strip()
    assert accounts("add", "alice", check=False).returncode != 0
    assert accounts("list").stdout.splitlines() == ["alice", "bob"]
    assert alice not in (root / "accounts/alice.sha256").read_text()
    token_file = root / "alice.token"
    token_file.write_text(alice + "\n")
    token_file.chmod(0o600)
    (root / "fixture.txt").write_text("isolated LAN fixture\n")
    config = root / "publisher.toml"

    def configure(username):
        config.write_text(f'''
[mounts]
"/example" = {{ source = "fixture.txt", mode = "0400" }}

[hosts."{username}@{host}"]
server_port = {port}
ca_file = {json.dumps(str(ca))}
lan_token_file = "alice.token"
tunnel_connect = {{ address = "127.0.0.1:{port}" }}
''')

    def run_client(*args, **kwargs):
        return subprocess.run([client, *args], env=env, text=True, capture_output=True,
                              timeout=5, **kwargs)

    def connect():
        return Connection(host, port, tls)

    def denied_mcp(token=None):
        headers = {"Authorization": f"Bearer {token}"} if token else {}
        with contextlib.closing(connect()) as connection:
            connection.request("POST", "/mcp", "{}", headers)
            with connection.getresponse() as response:
                # LAN daemons neither require nor advertise OAuth.
                assert response.status == 401
                assert response.getheader("WWW-Authenticate") == "Bearer"

    with FIXTURE["running"]([daemon, "-F", server], env) as (receiver, _):
        FIXTURE["wait_for_listener"](receiver, port)
        configure("alice")
        untrusted = run_client("-F", config, "--background", f"alice@{host}")
        assert untrusted.returncode != 0 and "Untrusted server" in untrusted.stderr
        run_client("trust", "add", f"{host}:{port}", TRUST["public_key"](cert), check=True)
        configure("bob")
        mismatch = run_client("-F", config, "--background", f"bob@{host}")
        assert mismatch.returncode != 0 and "does not belong" in mismatch.stderr
        configure("alice")
        with FIXTURE["running"]([client, "-F", config, "--background", f"alice@{host}"], env) as (publisher, _):
            FIXTURE["wait_for_publisher"](connect, publisher, alice)
            with contextlib.closing(FIXTURE["Meta"](connect, alice)) as mounts:
                assert "example" in {entry["name"] for entry in mounts.structured("ls /")["entries"]}
            with contextlib.closing(FIXTURE["Meta"](connect, bob)) as mounts:
                assert "example" not in {entry["name"] for entry in mounts.structured("ls /")["entries"]}
            denied_mcp()
            accounts("revoke", "alice")
            denied_mcp(alice)
            replacement = accounts("add", "alice").stdout.strip()
            assert replacement != alice
            with contextlib.closing(FIXTURE["Meta"](connect, replacement)) as mounts:
                assert "example" not in {entry["name"] for entry in mounts.structured("ls /")["entries"]}
    print("Verified LAN accounts, certificate pinning, per-account mounts and live revocation")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    directory = parser.parse_args().bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="lan-test-", dir=scratch) as root:
        suffix = ".exe" if os.name == "nt" else ""
        verify(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix), Path(root).resolve())


if __name__ == "__main__":
    main()
