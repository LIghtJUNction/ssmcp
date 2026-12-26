#!/usr/bin/env python3
"""Real TLS multi-relay routing against two isolated local account servers.

No external accounts, network listener outside loopback, or production files.
"""
import argparse
import base64
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import runpy
import socket
import ssl
import subprocess
import tempfile
import time

FIXTURE = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
TRUST = runpy.run_path(str(Path(__file__).with_name("server-trust.py")))


class Connection(http.client.HTTPSConnection):
    def __init__(self, hostname, port, tls):
        super().__init__(hostname, port, timeout=10, context=tls)
        self._create_connection = lambda address, timeout, source_address: socket.create_connection(
            ("127.0.0.1", address[1]), timeout, source_address
        )


def verify(client, daemon, root):
    ca, ca_key = root / "ca.pem", root / "ca.key"
    TRUST["openssl"](
        "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-nodes", "-days", "1", "-subj", "/CN=SSMCP routing fixture",
        "-addext", "basicConstraints=critical,CA:TRUE",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign",
        "-keyout", ca_key, "-out", ca,
    )
    host = "route-test.local"
    cert, key = TRUST["certificate"](root, "route", ca, ca_key, dns=host)
    ports = FIXTURE["reserve_ports"](3)
    tls = ssl.create_default_context(cafile=ca)
    env = dict(os.environ, XDG_STATE_HOME=str(root / "state"),
               XDG_CONFIG_HOME=str(root / "config"), XDG_CACHE_HOME=str(root / "cache"))
    for directory in ("state", "config", "cache"):
        (root / directory).mkdir(mode=0o700)

    servers, accounts, tokens, names = [], [], [], ["alice", "bob"]
    public_cert, public_key = TRUST["certificate"](root, "public", ca, ca_key, dns="localhost")
    public_origin = f"https://localhost:{ports[2]}"
    secret = "route-fixture-" + os.urandom(16).hex()
    public_server = root / "public.toml"
    public_server.write_text(f"""
[server]
listen = "127.0.0.1:{ports[2]}"
cert = {json.dumps(str(public_cert))}
key = {json.dumps(str(public_key))}
token_key_env = "SSMCP_TOKEN_KEY"
public_url = {json.dumps(public_origin)}
""")
    oauth = FIXTURE["oauth_fixture"]
    FIXTURE["seed_publisher"](root / "state", secret, "1", public_origin, "github-1", public_cert)
    resource = f"{public_origin}/mcp"
    credential_digest = base64.urlsafe_b64encode(hashlib.sha256(resource.encode()).digest()).decode().rstrip("=")
    root_file = root / "state" / "ssmcp" / "oauth" / f"{credential_digest}.json"
    root_token = oauth(secret, "1", "mcp", resource)
    root_file.write_text(json.dumps({"client_id": "fixture", "refresh_token": "fixture",
                                     "access_token": root_token, "expires": int(time.time()) + 600}))
    root_file.chmod(0o600)
    for number, name in enumerate(names):
        directory = root / f"server-{name}"
        directory.mkdir(mode=0o700)
        config = directory / "server.toml"
        config.write_text(f'''
[server]
listen = "127.0.0.1:{ports[number]}"
cert = {json.dumps(str(cert))}
key = {json.dumps(str(key))}
[lan]
accounts_dir = "accounts"
''')
        credential = subprocess.run(
            [daemon, "-F", config, "accounts", "add", name],
            env=env, check=True, text=True, capture_output=True).stdout.strip()
        assert credential.startswith("ssmcp-lan1.")
        token = root / f"{name}.token"
        token.write_text(credential + "\n")
        token.chmod(0o600)
        servers.append(config)
        tokens.append(token)
        accounts.append(credential)
        subprocess.run([client, "trust", "add", f"{host}:{ports[number]}",
                        TRUST["public_key"](cert)], env=env,
                       check=True, capture_output=True, text=True)

    def connect(index):
        return Connection(host, ports[index], tls)

    source = root / "source"
    destination = root / "destination"
    for path in (source, destination):
        path.mkdir(mode=0o700)
    data = (b"hello-lan-route-" * 30000) + bytes(range(256))
    (source / "file.bin").write_bytes(data)
    digest = hashlib.sha256(data).hexdigest()
    targets = [f"{name}@{host}" for name in names] + ["github-1@localhost"]
    configs = []
    for device, directory in (("source", source), ("destination", destination)):
        settings = directory / "publisher.toml"
        text = f'''publisher_name = "{device}"
[background]
targets = {json.dumps(targets)}
[mounts]
"/files" = {json.dumps(str(directory))}
[routing]
prefer_lan = true
'''
        for number, target in enumerate(targets[:2]):
            text += f'''
[hosts.{json.dumps(target)}]
server_port = {ports[number]}
ca_file = {json.dumps(str(ca))}
lan_token_file = {json.dumps(str(tokens[number]))}
tunnel_connect = {{address = "127.0.0.1:{ports[number]}"}}
'''
        text += f"""
[hosts."github-1@localhost"]
server_port = {ports[2]}
ca_file = {json.dumps(str(ca))}
tunnel_connect = {{address = "127.0.0.1:{ports[2]}"}}
"""
        settings.write_text(text)
        configs.append(settings)

    def cli(*args, config=configs[0], check=True):
        proc = subprocess.run([client, "-F", config, *args],
                              env=env, capture_output=True, text=True, timeout=30)
        if check:
            assert proc.returncode == 0, (args, proc.returncode, proc.stdout, proc.stderr)
        return proc

    with contextlib.ExitStack() as stack:
        daemons = []
        for number, config in enumerate(servers):
            daemon_process, _ = stack.enter_context(FIXTURE["running"]([daemon, "-F", config], env))
            FIXTURE["wait_for_listener"](daemon_process, ports[number])
            daemons.append(daemon_process)
        public_proc, _ = stack.enter_context(FIXTURE["running"](
            [daemon, "-F", public_server], dict(env, SSMCP_TOKEN_KEY=secret)))
        FIXTURE["wait_for_listener"](public_proc, ports[2])

        def public_connect():
            return Connection("localhost", ports[2], ssl.create_default_context(cafile=ca))

        for config in configs:
            process, _ = stack.enter_context(FIXTURE["running"]([client, "-F", config, "--background"], env))
            for number, token in enumerate(accounts):
                FIXTURE["wait_for_publisher"](lambda number=number: connect(number),
                    process, token, prefix="/mcp/_users/me/" + config.parent.name)
            FIXTURE["wait_for_publisher"](public_connect, process, root_token,
                    prefix="/mcp/_users/me/" + config.parent.name)
        src = "/_users/me/source/files/file.bin"
        dst = "/_users/me/destination/files/copied.bin"
        view = json.loads(cli("route", src, dst).stdout)
        assert view["selected"] in targets[:2] and view["route"] == "lan-relay", view
        assert all(p["eligible"] for p in view["candidates"]), view
        assert [p["route"] for p in view["candidates"]] == ["lan-relay", "lan-relay", "relay"], view

        starting = json.loads(cli("transfer", src, dst).stdout)
        assert starting["route"] == "lan-relay" and starting["relay"] in targets, starting
        number = targets.index(starting["relay"])
        with contextlib.closing(FIXTURE["Meta"](lambda: connect(number), accounts[number])) as meta:
            end = time.monotonic() + 25
            while time.monotonic() < end:
                status = meta.structured("transfer status " + starting["job_id"])
                if status["status"] in ("complete", "failed"):
                    break
                time.sleep(0.1)
            assert status["status"] == "complete" and status["sha256"] == digest, status
        assert (destination / "copied.bin").read_bytes() == data

        # The selected LAN relay disappears. No user command is replayed; a
        # later request can safely pick the remaining authenticated relay.
        daemons[number].terminate()
        daemons[number].wait(timeout=10)
        other = 1 - number
        view = json.loads(cli("route", src, "/_users/me/destination/files/new.bin").stdout)
        assert view["selected"] == targets[other] and view["route"] == "lan-relay", view
        assert sum(p["eligible"] for p in view["candidates"]) == 2, view

        # A publisher token is not a substitute for the separate MCP grant.
        # Take away only the MCP root credential: once both LAN relays fail,
        # route selection must fail closed, even with active publishers.
        root_file.unlink()
        daemons[other].terminate()
        daemons[other].wait(timeout=10)
        no_consumer = cli("route", src, "/_users/me/destination/files/new.bin", check=False)
        assert no_consumer.returncode != 0, no_consumer.stdout
        assert json.loads(no_consumer.stdout)["selected"] is None
        root_file.write_text(json.dumps({"client_id": "fixture", "refresh_token": "fixture",
                                         "access_token": root_token, "expires": int(time.time()) + 600}))
        root_file.chmod(0o600)
        view = json.loads(cli("route", src, "/_users/me/destination/files/new.bin").stdout)
        assert view["selected"] == targets[2] and view["route"] == "relay", view
        selected = json.loads(cli("transfer", src, "/_users/me/destination/files/new.bin").stdout)
        assert selected["relay"] == targets[2], selected
        with contextlib.closing(FIXTURE["Meta"](public_connect, root_token)) as meta:
            end = time.monotonic() + 25
            while time.monotonic() < end:
                status = meta.structured("transfer status " + selected["job_id"])
                if status["status"] in ("complete", "failed"):
                    break
                time.sleep(0.1)
            assert status["status"] == "complete" and status["sha256"] == digest, status
        assert (destination / "new.bin").read_bytes() == data

        refused = cli("route", "/_users/me/not-connected/files/a", dst, check=False)
        assert refused.returncode != 0
        assert json.loads(refused.stdout)["selected"] is None
        rejected = cli("transfer", "/_users/me/not-connected/files/a", dst, check=False)
        assert rejected.returncode != 0
        assert (destination / "new.bin").read_bytes() == data

    print(json.dumps({"status": "passed", "checks": [
        "both authenticated LAN relays advertise both devices",
        "lowest-latency local relay used for real file delivery with SHA-256",
        "unavailable relay excluded; other trusted relay selected",
        "MCP consumer grant cannot be replaced by publisher credentials",
        "public relay selected and delivered verified file after LAN failures",
        "missing device fails closed; no speculative write",
    ], "sha256": digest}, ensure_ascii=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    binary = args.bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="route-test-", dir=scratch) as name:
        verify(binary / ("ssmcp" + suffix), binary / ("ssmcpd" + suffix), Path(name).resolve())


if __name__ == "__main__":
    main()
