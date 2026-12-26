"""Verify independent relay recovery with one configured background process."""
import argparse
import contextlib
import http.client
import http.server
import importlib.util
import json
import os
import select
import socket
import socketserver
import time
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading

spec = importlib.util.spec_from_file_location(
    "https_fixture", Path(__file__).with_name("https-tunnel.py")
)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class CountingProxy(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True
    block_on_close = False

    def __init__(self, destination):
        self.accepted = 0
        self.lock = threading.Lock()
        self.stopping = threading.Event()
        proxy = self

        class Forward(socketserver.BaseRequestHandler):
            def handle(self):
                with proxy.lock:
                    proxy.accepted += 1
                try:
                    with socket.create_connection(("127.0.0.1", destination), timeout=3) as upstream:
                        peers = {self.request: upstream, upstream: self.request}
                        while not proxy.stopping.is_set():
                            readable, _, _ = select.select(list(peers), [], [], 0.5)
                            for source in readable:
                                data = source.recv(65536)
                                if not data:
                                    return
                                peers[source].sendall(data)
                except OSError:
                    return

        super().__init__(("127.0.0.1", 0), Forward)
        self.worker = threading.Thread(target=self.serve_forever, daemon=True)
        self.worker.start()

    def stable_count(self):
        deadline = time.monotonic() + 10
        last = self.accepted
        unchanged = time.monotonic()
        while time.monotonic() < deadline:
            time.sleep(0.05)
            count = self.accepted
            if count != last:
                last, unchanged = count, time.monotonic()
            if time.monotonic() - unchanged >= 1.5:
                return count
        raise AssertionError("publisher connections never settled")

    def close(self):
        self.stopping.set()
        self.shutdown()
        self.server_close()
        self.worker.join()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    client = args.bin_dir.resolve() / "ssmcp"
    daemon = args.bin_dir.resolve() / "ssmcpd"
    root = Path(".ssmcp/tmp")
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as temporary:
        scratch = Path(temporary).resolve()
        cert, key = scratch / "cert.pem", scratch / "key.pem"
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "ec",
            "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", key, "-out", cert,
        ], check=True, capture_output=True)
        ports = fixture.reserve_ports(3)
        proxy = CountingProxy(ports[1])
        origins = [f"https://localhost:{port}" for port in ports]
        secrets = [os.urandom(32).hex() for _ in ports]
        receiver_configs = []
        state = scratch / "publisher-state"
        for index, (port, origin, secret) in enumerate(zip(ports, origins, secrets), 1):
            config = scratch / f"server-{index}.toml"
            config.write_text(
                f'[server]\nlisten = "127.0.0.1:{port}"\n'
                'cert = "cert.pem"\nkey = "key.pem"\n'
                f'token_key_env = "SSMCP_TOKEN_KEY"\npublic_url = "{origin}"\n'
            )
            receiver_configs.append(config)
            fixture.seed_publisher(
                state, secret, str(index), origin, f"github-{index}", cert
            )
        tls = ssl.create_default_context(cafile=cert)

        def connect(index):
            return fixture.oauth_fixture_connection(
                http.client.HTTPSConnection(
                    "localhost", ports[index], timeout=7, context=tls
                ),
                secrets[index],
                origins[index],
            )

        def ready(publisher, index):
            fixture.wait_for_publisher(
                lambda: connect(index), publisher, f"fixture-oauth:{index + 1}",
                "/mcp/_users/me/test-phone", wait_seconds=40,
            )

        def probe(index):
            fixture.verify_mount(
                lambda: connect(index), f"fixture-oauth:{index + 1}",
                "/mcp/_users/me/test-phone/probe", upstream_path=f"/site-{index + 1}",
            )

        with http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), fixture.Upstream
        ) as upstream:
            thread = threading.Thread(target=upstream.serve_forever, daemon=True)
            thread.start()
            config = scratch / "client.toml"
            config.write_text(
                'publisher_name = "on-disk"\n'
                '[background]\ntargets = ["primary", "secondary", "third"]\n'
                + "\n".join(
                    f'[hosts."github-{index + 1}@localhost"]\n'
                    f'alias = "{alias}"\nserver_port = {ports[index]}\n'
                    'ca_file = "cert.pem"\n'
                    f'tunnel_connect = {{ address = "127.0.0.1:{proxy.server_address[1] if index == 1 else ports[index]}" }}\n'
                    f'[hosts."github-{index + 1}@localhost".mounts]\n'
                    f'"/probe" = "resource:/site-{index + 1}"\n'
                    f'[resources."/site-{index + 1}"]\n'
                    f'url = "http://127.0.0.1:{upstream.server_port}/site-{index + 1}"\n'
                    'headers = { Authorization = "Bearer upstream-token" }\n'
                    for index, alias in enumerate(["primary", "secondary", "third"])
                )
            )
            env = dict(os.environ, XDG_STATE_HOME=str(state))
            receiver_envs = [
                dict(os.environ, SSMCP_TOKEN_KEY=secret) for secret in secrets
            ]
            try:
                with contextlib.ExitStack() as stack:
                    for index in (1, 2):
                        receiver, _ = stack.enter_context(fixture.running(
                            [daemon, "-F", receiver_configs[index]], receiver_envs[index]
                        ))
                        fixture.wait_for_listener(receiver, ports[index])
                    publisher, _ = stack.enter_context(fixture.running(
                        [client, "-F", config, "--set", "publisher_name=test-phone", "--background"], env
                    ))
                    for index in (1, 2):
                        ready(publisher, index)
                        probe(index)
                    print("PASS second and third relays both serve requests with first target offline at startup")
                    baseline = proxy.stable_count()
                    for _ in range(12):
                        probe(1)
                    after = proxy.stable_count()
                    assert after == baseline, (baseline, after)
                    print(f"PASS 12 sequential requests reuse WSS: publisher TCP connections {baseline} -> {after}")
                    first, _ = stack.enter_context(fixture.running(
                        [daemon, "-F", receiver_configs[0]], receiver_envs[0]
                    ))
                    fixture.wait_for_listener(first, ports[0])
                    ready(publisher, 0)
                    for index in (0, 1, 2):
                        probe(index)
                    print("PASS one publisher reaches all three independent relays with distinct mounts")
                    first.terminate()
                    first.wait(timeout=3)
                    probe(1)
                    probe(2)
                    assert publisher.poll() is None
                    replacement, _ = stack.enter_context(fixture.running(
                        [daemon, "-F", receiver_configs[0]], receiver_envs[0]
                    ))
                    fixture.wait_for_listener(replacement, ports[0])
                    ready(publisher, 0)
                    probe(0)
                    probe(1)
                    probe(2)
                    assert publisher.poll() is None
                    print("PASS relay restart recovers without restarting the publisher or other relay")
                    # Hot reload must stay bound to each configured target.
                    config.write_text(config.read_text().replace(
                        '"/probe" = "resource:/site-2"',
                        '"/probe" = "resource:/site-2"\n"/extra" = ""',
                    ))
                    with contextlib.closing(fixture.Meta(
                        lambda: connect(1), "fixture-oauth:2",
                        "/mcp/_users/me/test-phone"
                    )) as catalog:
                        deadline = time.monotonic() + 8
                        while True:
                            names = [row["name"] for row in catalog.structured("ls")["entries"]]
                            if "extra" in names:
                                break
                            assert time.monotonic() < deadline, names
                            time.sleep(0.1)
                    probe(0)
                    probe(1)
                    probe(2)
                    assert 'publisher_name = "on-disk"' in config.read_text()
                    print("PASS temporary publisher name survives retries and target-specific mount reload")
            finally:
                proxy.close()
                upstream.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
