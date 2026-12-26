#!/usr/bin/env python3
"""Exercise login, local logout, and publisher cancellation with isolated TLS fixtures."""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import contextlib
import hashlib
import http.client
import importlib.util
import json
import os
from pathlib import Path
import select
import signal
import socket
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time


spec = importlib.util.spec_from_file_location(
    "https_fixture", Path(__file__).with_name("https-tunnel.py")
)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


def wait_for(predicate, message, seconds=5):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.025)
    raise AssertionError(message)


def write_record(path, record):
    temporary = path.with_suffix(".fixture-tmp")
    temporary.write_text(json.dumps(record), encoding="utf-8")
    temporary.chmod(0o600)
    os.replace(temporary, path)


class TunnelProxy(socketserver.ThreadingTCPServer):
    """Count real publisher sockets without interpreting TLS or authentication."""
    allow_reuse_address = True
    daemon_threads = True
    block_on_close = False

    def __init__(self, destination):
        self.active = 0
        self.accepted = 0
        self.lock = threading.Lock()
        self.stopping = threading.Event()
        proxy = self

        class Forward(socketserver.BaseRequestHandler):
            def handle(self):
                with proxy.lock:
                    proxy.active += 1
                    proxy.accepted += 1
                try:
                    with socket.create_connection(("127.0.0.1", destination), timeout=3) as upstream:
                        self.request.settimeout(3)
                        peers = {self.request: upstream, upstream: self.request}
                        while not proxy.stopping.is_set():
                            readable, _, _ = select.select(list(peers), [], [], 0.1)
                            for source in readable:
                                data = source.recv(65536)
                                if not data:
                                    return
                                peers[source].sendall(data)
                except OSError:
                    pass
                finally:
                    with proxy.lock:
                        proxy.active -= 1

        super().__init__(("127.0.0.1", 0), Forward)
        self.worker = threading.Thread(target=self.serve_forever, daemon=True)
        self.worker.start()

    def counts(self):
        with self.lock:
            return self.active, self.accepted

    def close(self):
        self.stopping.set()
        self.shutdown()
        self.server_close()
        self.worker.join(timeout=2)


def guided_setup(client, root, env, origin, port, connect, secrets):
    """Run both languages on a real terminal and use the resulting MCP shell."""
    path = root / "guided setup.toml"
    parts = path.with_suffix(".d")
    parts.mkdir()
    fragment = parts / "relay.toml"
    original = (f'[hosts."github-1@localhost"]\nalias="lab"\nserver_port={port}\n'
                'ca_file="cert.pem"\n[mounts]\n"/taken"=""\n')
    fragment.write_text(original, encoding="utf-8")

    @contextlib.contextmanager
    def wizard(args, replies):
        master, slave = os.openpty()
        with contextlib.ExitStack() as stack:
            stack.callback(os.close, master)
            stack.callback(os.close, slave)
            process = subprocess.Popen([client, "-F", path, *args], env=env, stdin=slave,
                                       stdout=subprocess.PIPE, stderr=slave, text=True)
            try:
                os.write(master, ("\n".join(replies) + "\n").encode())
                yield process
            finally:
                if process.poll() is None:
                    process.terminate()
                output = process.communicate(timeout=10)[0]
                diagnostic = bytearray()
                while select.select([master], [], [], 0.1)[0]:
                    diagnostic.extend(os.read(master, 8192))
                process.transcript = output + diagnostic.decode()
                assert not any(secret in process.transcript for secret in secrets)

    with wizard(["setup"], ["", "lab", "guide", "skip", "", "3"]) as process:
        assert process.wait(timeout=8) == 0
    assert "Cancelled" in process.transcript and not path.exists()
    with wizard(["setup", "--lang", "en"],
                ["ghost@127.0.0.1:1", "guide", "sh", "", "", "2"]) as process:
        assert process.wait(timeout=8) != 0
    assert not path.exists(), "failed discovery wrote an executable mount"
    with wizard(["--interactive", "--lang", "zh-CN"],
                ["lab", "guide", "sh", "/taken", "/test-sh", "", "1"]) as process:
        fixture.wait_for_publisher(connect, process, "fixture-oauth:1", "/mcp/_users/me/guide")
        with contextlib.closing(fixture.Meta(connect, "fixture-oauth:1")) as meta:
            result = meta.structured("exec /_users/me/guide/test-sh -- echo SSMCP_OK")
            assert result["exitCode"] == 0 and result["stdout"].strip() == "SSMCP_OK"
        process.send_signal(signal.SIGINT)
        assert process.wait(timeout=8) == 0
    assert "路径已占用" in process.transcript and "已登录" in process.transcript
    assert origin + "/mcp" in process.transcript and "ChatGPT" in process.transcript
    assert "exec /_users/<owner>/guide/test-sh -- echo SSMCP_OK" in process.transcript
    stat = path.stat()
    assert stat.st_mode & 0o077 == 0
    contents = path.read_bytes()
    with wizard(["setup", "--lang", "en"], ["", "", "2"]) as process:
        assert process.wait(timeout=8) == 0
    assert "Keeping existing shell" in process.transcript
    assert "No configuration write needed" in process.transcript
    assert "codex mcp add ssmcp --url " + origin + "/mcp" in process.transcript
    assert path.read_bytes() == contents and path.stat().st_ino == stat.st_ino
    assert fragment.read_text(encoding="utf-8") == original
    print("PASS guided setup: cancellation, scoped exec via TLS, Chinese, English, no rewrite")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    suffix = ".exe" if os.name == "nt" else ""
    client = args.bin_dir.resolve() / ("ssmcp" + suffix)
    daemon = args.bin_dir.resolve() / ("ssmcpd" + suffix)
    for binary in (client, daemon):
        assert binary.is_file(), f"missing executable: {binary}"

    with tempfile.TemporaryDirectory(prefix="ssmcp-auth-cli-") as temporary, contextlib.ExitStack() as cleanup:
        root = Path(temporary)
        state, config_home, home = (root / name for name in ("state", "config", "home"))
        for directory in (state, config_home, home):
            directory.mkdir(mode=0o700)
        env = dict(os.environ, XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(config_home),
                   HOME=str(home), USERPROFILE=str(home), PYTHONUTF8="1")
        for name in ("SSMCP_ENV_LOADED", "SSMCP_TOKEN_KEY"):
            env.pop(name, None)
        cert, key = root / "cert.pem", root / "key.pem"
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-nodes", "-days", "1", "-subj", "/CN=localhost",
            "-addext", "subjectAltName=DNS:localhost",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", key, "-out", cert,
        ], check=True, capture_output=True, timeout=20)
        port, = fixture.reserve_ports(1)
        origin = f"https://localhost:{port}"
        secret = os.urandom(32).hex()
        proxies = [TunnelProxy(port), TunnelProxy(port)]
        for proxy in proxies:
            cleanup.callback(proxy.close)
        server = root / "server.toml"
        server.write_text(
            f'[server]\nlisten = "127.0.0.1:{port}"\ncert = "cert.pem"\nkey = "key.pem"\n'
            f'token_key_env = "SSMCP_TOKEN_KEY"\npublic_url = "{origin}"\n',
            encoding="utf-8",
        )
        config = root / "client.toml"
        config.write_text(
            'publisher_name = "auth-cli"\n[background]\ntargets = ["primary", "secondary"]\n'
            + "\n".join(
                f'[hosts."github-{index + 1}@localhost"]\nalias = "{alias}"\n'
                f'server_port = {port}\nca_file = "cert.pem"\n'
                f'tunnel_connect = {{ address = "127.0.0.1:{proxies[index].server_address[1]}" }}\n'
                f'[hosts."github-{index + 1}@localhost".mounts]\n"/probe" = ""\n'
                for index, alias in enumerate(("primary", "secondary"))
            ),
            encoding="utf-8",
        )
        original_config = config.read_bytes()

        def command(*arguments, code=0):
            result = subprocess.run(
                [client, "-F", config, *arguments], env=env, stdin=subprocess.DEVNULL,
                capture_output=True, text=True, timeout=12,
            )
            assert result.returncode == code, (
                arguments, result.returncode, result.stdout, result.stderr
            )
            return result

        def json_command(*arguments, code=0):
            result = command(*arguments, "--json", code=code)
            return json.loads(result.stdout)

        assert json_command("auth", "list") == []
        for arguments in (
            ("auth",), ("auth", "list", "--unknown"), ("logout", "--id", "../unsafe"),
            ("logout", "--all", "primary"), ("login", "primary", "--browser", "--device-code"),
        ):
            result = command(*arguments, code=2)
            assert not result.stdout and result.stderr, arguments
        assert "login" in command("auth", "--help").stdout

        paths, secrets = [], []
        for index in range(2):
            username = f"github-{index + 1}"
            fixture.seed_publisher(state, secret, str(index + 1), origin, username, cert)
            resource = f"{origin}/tunnel/{username}"
            record_id = base64.urlsafe_b64encode(hashlib.sha256(resource.encode()).digest()).decode().rstrip("=")
            path = state / "ssmcp" / "oauth" / f"{record_id}.json"
            record = json.loads(path.read_text())
            record["client_id"] = f"fixture-client-secret-{index}"
            record["refresh_token"] = f"fixture-refresh-secret-{index}"
            secrets.extend(record[field] for field in ("client_id", "access_token", "refresh_token"))
            write_record(path, record)
            paths.append(path)
        ids = [path.stem for path in paths]
        trusted = state / "ssmcp" / "known_servers.json"
        original_trust = trusted.read_bytes()

        def listing(code=0):
            result = command("auth", "list", "--json", code=code)
            assert all(value not in result.stdout + result.stderr for value in secrets)
            return {record["id"]: record for record in json.loads(result.stdout)}

        assert all(record["legacy"] for record in listing().values())
        before = paths[0].read_bytes()
        command("auth", "forget", "--id", ids[0], code=1)
        assert paths[0].read_bytes() == before

        receiver, _ = cleanup.enter_context(fixture.running(
            [daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret)
        ))
        fixture.wait_for_listener(receiver, port)
        first = json_command("login", "primary")
        second = json_command("auth", "login", "secondary")
        assert [first["id"], second["id"]] == ids
        assert all(item["credential_present"] and not item["legacy"] for item in (first, second))
        assert all(proxy.counts() == (0, 0) for proxy in proxies), "login started a publisher"
        snapshots = [json.loads(path.read_text()) for path in paths]
        json_command("login", "primary")
        assert json.loads(paths[0].read_text())["account"]["generation"] == snapshots[0]["account"]["generation"]
        assert set(listing()) == set(ids)
        print("PASS explicit login exits without publishing; legacy metadata, JSON, and secret-free listing")

        tls = ssl.create_default_context(cafile=cert)

        def connect():
            return fixture.oauth_fixture_connection(
                http.client.HTTPSConnection("localhost", port, context=tls, timeout=5), secret, origin
            )

        if sys.platform.startswith("linux"):
            guided_setup(client, root, env, origin, port, connect, secrets)
            assert [json.loads(path.read_text()) for path in paths] == snapshots

        prefix = "/mcp/_users/me/auth-cli"

        def ready(process, index):
            fixture.wait_for_publisher(connect, process, f"fixture-oauth:{index + 1}", prefix)
            wait_for(lambda: proxies[index].counts()[0] > 0, "publisher socket was not established")

        def probe(index):
            with contextlib.closing(fixture.Meta(
                connect, f"fixture-oauth:{index + 1}", prefix + "/probe"
            )) as meta:
                assert "entries" in meta.structured("ls")

        def restore(index):
            record = json.loads(json.dumps(snapshots[index]))
            record["account"]["generation"] = os.urandom(24).hex()
            write_record(paths[index], record)

        def exited(process, index):
            assert process.wait(timeout=5) == 0, "local logout did not exit cleanly"
            wait_for(lambda: proxies[index].counts()[0] == 0, "publisher TLS socket survived logout")

        with fixture.running([client, "-F", config, "--background", "primary"], env) as (publisher, _):
            ready(publisher, 0)
            probe(0)
            with ThreadPoolExecutor(max_workers=2) as pool:
                operations = [
                    pool.submit(json_command, "logout", "--id", ids[0]),
                    pool.submit(json_command, "auth", "logout", "primary"),
                ]
                results = [operation.result() for operation in operations]
            assert sum(row["changed"] for result in results for row in result["results"]) == 1
            exited(publisher, 0)
        records = listing()
        assert records[ids[0]]["status"] == "logged_out" and records[ids[1]]["credential_present"]
        assert not json_command("logout", "primary")["results"][0]["changed"]
        assert not any(value in paths[0].read_text() for value in secrets)
        json_command("auth", "forget", "primary")
        assert not paths[0].exists() and paths[0].with_suffix(".lock").exists()
        assert config.read_bytes() == original_config and trusted.read_bytes() == original_trust
        print("PASS concurrent target/ID logout is idempotent, closes live sockets, and preserves history/configuration")

        restore(0)
        with fixture.running([client, "-F", config, "--background"], env) as (publisher, _):
            ready(publisher, 0)
            ready(publisher, 1)
            probe(0)
            probe(1)
            json_command("logout", "primary")
            wait_for(lambda: proxies[0].counts()[0] == 0, "logged-out target stayed connected")
            assert publisher.poll() is None, "logout stopped the other background target"
            probe(1)
            restore(0)
            json_command("auth", "login", "primary")
            probe(1)
            assert proxies[0].counts()[0] == 0, "new login revived a stopped target"
            json_command("logout", "secondary")
            exited(publisher, 1)
        print("PASS one background process isolates logout to the matching credential record")

        if hasattr(signal, "SIGSTOP") and hasattr(signal, "SIGCONT"):
            with fixture.running([client, "-F", config, "--background", "primary"], env) as (publisher, _):
                ready(publisher, 0)
                probe(0)
                # Freeze the old process so it must observe the replacement generation,
                # rather than relying on a lucky poll while the tombstone exists.
                os.kill(publisher.pid, signal.SIGSTOP)
                try:
                    json_command("logout", "--id", ids[0])
                    restore(0)
                    assert json_command("login", "primary")["credential_present"]
                finally:
                    os.kill(publisher.pid, signal.SIGCONT)
                exited(publisher, 0)
            assert listing()[ids[0]]["credential_present"], "old process erased the new login"
            print("PASS logout followed by immediate new generation never revives an old session")
        else:
            print("SKIP deterministic stopped-process race: SIGSTOP/SIGCONT unavailable")

        # No real account or network service is consulted for these offline operations.
        receiver.terminate()
        receiver.wait(timeout=3)
        restore(0)
        restore(1)
        broken_id = base64.urlsafe_b64encode(hashlib.sha256(b"broken-record").digest()).decode().rstrip("=")
        broken = paths[0].parent / f"{broken_id}.json"
        broken.write_text('{"access_token":', encoding="utf-8")
        broken.chmod(0o600)
        assert listing(code=1)[broken_id]["status"] == "unreadable"
        assert json_command("logout", "--id", ids[0])["success"]
        assert listing(code=1)[ids[1]]["credential_present"]
        restore(0)
        result = json_command("logout", "--all", code=1)
        assert not result["success"]
        results = {row["id"]: row for row in result["results"]}
        assert all(results[record_id]["changed"] for record_id in ids)
        assert "error" in results[broken_id]
        records = listing(code=1)
        assert all(records[record_id]["status"] == "logged_out" for record_id in ids)
        result = json_command("auth", "forget", "--all", code=1)
        assert not result["success"] and all(not path.exists() for path in paths)
        assert broken.exists()
        broken.unlink()
        assert json_command("auth", "list") == []
        assert json_command("logout", "--id", ids[0])["success"]
        print("PASS offline ID logout ignores unrelated corruption; --all continues with errors and nonzero exit")
        print("PASS auth CLI end-to-end")


if __name__ == "__main__":
    main()
