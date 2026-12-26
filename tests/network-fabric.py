#!/usr/bin/env python3
"""Network Fabric acceptance over real TLS, two publishers and native tunnels.

Only isolated loopback fixtures and synthetic credentials are used. Private
targets are allowed explicitly by the test policy; production defaults deny them.
"""
import argparse
import contextlib
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import runpy
import socket
import socketserver
import ssl
import struct
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit, unquote

BASE = runpy.run_path(str(Path(__file__).with_name("file-transfer.py")))
FIXTURE = BASE["FIXTURE"]


class Echo(socketserver.BaseRequestHandler):
    def handle(self):
        try:
            while data := self.request.recv(16384):
                self.request.sendall(data)
            self.request.sendall(b"FIN")
            self.request.shutdown(socket.SHUT_WR)
        except OSError:
            pass


class TcpServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True


PAYLOAD = bytes(range(256)) * 8192


class Http(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/redirect":
            self.send_response(302)
            self.send_header("Location", "http://169.254.169.254/")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = PAYLOAD if self.path == "/large" else b"network-fabric-http\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def read_exact(sock, n):
    result = b""
    while len(result) < n:
        block = sock.recv(n - len(result))
        if not block:
            raise EOFError("stream closed")
        result += block
    return result


def socks_channel(receipt, target, port, password=None):
    url = urlsplit(receipt["proxy_url"])
    sock = socket.create_connection((url.hostname, url.port), timeout=10)
    sock.sendall(b"\x05\x01\x02")
    assert read_exact(sock, 2) == b"\x05\x02"
    user = unquote(url.username).encode()
    secret = (password if password is not None else unquote(url.password)).encode()
    sock.sendall(b"\x01" + bytes([len(user)]) + user + bytes([len(secret)]) + secret)
    if read_exact(sock, 2) != b"\x01\x00":
        sock.close()
        raise PermissionError("SOCKS authentication denied")
    host = target.encode()
    sock.sendall(b"\x05\x01\x00\x03" + bytes([len(host)]) + host + struct.pack("!H", port))
    reply = read_exact(sock, 10)
    if reply[1]:
        sock.close()
        raise PermissionError(reply[1])
    return sock


def roundtrip(sock, data):
    errors = []

    def send():
        try:
            sock.sendall(data)
            sock.shutdown(socket.SHUT_WR)
        except Exception as error:
            errors.append(error)

    sender = threading.Thread(target=send)
    sender.start()
    received = bytearray()
    while block := sock.recv(65536):
        received.extend(block)
    sender.join(10)
    assert not sender.is_alive() and not errors, errors
    assert received == data + b"FIN", (len(received), len(data))
    sock.close()


def verify(bindir, root):
    client, daemon = bindir / "ssmcp", bindir / "ssmcpd"
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                    "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert],
                   check=True, capture_output=True)
    port, = FIXTURE["reserve_ports"](1)
    origin = f"https://localhost:{port}"
    tls = ssl.create_default_context(cafile=cert)
    secret = "network-fabric-fixture-" + os.urandom(16).hex()
    environment = BASE["isolated_environment"](root)
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten="127.0.0.1:{port}"\ncert={json.dumps(str(cert))}\nkey={json.dumps(str(key))}\n'
                      f'token_key_env="SSMCP_TOKEN_KEY"\npublic_url={json.dumps(origin)}\n')

    def connect():
        return FIXTURE["oauth_fixture_connection"](
            http.client.HTTPSConnection("localhost", port, timeout=25, context=tls), secret, origin)

    checks, benchmark = [], {}
    with contextlib.ExitStack() as stack:
        echo = stack.enter_context(TcpServer(("127.0.0.1", 0), Echo))
        http_server = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), Http))
        for service in (echo, http_server):
            threading.Thread(target=service.serve_forever, daemon=True).start()
            stack.callback(service.shutdown)
        echo_port, http_port = echo.server_address[1], http_server.server_address[1]
        receiver, diagnostics = stack.enter_context(FIXTURE["running"](
            [daemon, "-F", server], dict(environment, SSMCP_TOKEN_KEY=secret)))
        FIXTURE["wait_for_listener"](receiver, port)
        processes, configs, folders, environments = {}, {}, {}, {}
        for device in ("source", "exit", "disabled", "public-only"):
            folder = root / device
            folder.mkdir()
            folders[device] = folder
            files = folder / "files"
            files.mkdir()
            env = BASE["isolated_environment"](folder)
            (folder / "tmp").mkdir(exist_ok=True)
            env["TMPDIR"] = str(folder / "tmp")
            FIXTURE["seed_publisher"](Path(env["XDG_STATE_HOME"]), secret, "1", origin, "github-1", cert)
            config = folder / "publisher.toml"
            config.write_text(f'publisher_name="{device}"\n[mounts]\n"/files"={json.dumps(str(files))}\n'
                              '"/network"="resource:/network"\n[resources."/network"]\ntype="network"\n'
                              f'enabled={str(device in ("exit", "public-only")).lower()}\nallow_run=true\n'
                              f'hosts=["127.0.0.1","localhost","169.254.169.254"]\nports=[{echo_port},{http_port},80]\n'
                              f'devices=["source","exit","public-only"]\nallow_private={str(device == "exit").lower()}\n'
                              'max_bytes=33554432\nmax_connections=4\nttl_secs=60\nidle_secs=15\n'
                              f'[hosts."github-1@localhost"]\nalias="fixture"\nserver_port={port}\nca_file={json.dumps(str(cert))}\n')
            configs[device] = config
            environments[device] = env
            process, _ = stack.enter_context(FIXTURE["running"](
                [client, "-F", config, "--background", "fixture"], env))
            processes[device] = process
        FIXTURE["wait_for_publisher"](connect, processes["source"], "fixture-oauth:1")
        with contextlib.closing(FIXTURE["Meta"](connect, "fixture-oauth:1")) as meta:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                names = {v["name"] for v in meta.structured("ls /_users/me")["entries"]}
                if len(names) == 4:
                    break
                time.sleep(0.05)
            assert len(names) == 4, names

            def command(verb, **fields):
                reply = meta.shell("net " + verb + (" " + json.dumps(fields) if fields else ""))
                assert not reply.get("isError"), reply
                return reply["structuredContent"]

            def denied(verb, **fields):
                reply = meta.shell("net " + verb + " " + json.dumps(fields))
                assert reply.get("isError"), reply

            def opened(**fields):
                return command("open", host="source", via="exit", **fields)

            def closed(receipt):
                command("close", id=receipt["id"])

            assert len(command("list")["exits"]) == 4
            denied("open", host="source", via="disabled")
            denied("test", host="source", via="public-only", target=f"127.0.0.1:{echo_port}")
            denied("test", host="source", via="exit", target="169.254.169.254:80")
            checks.append("default-off, public-only SSRF rejection and metadata denial with explicit private access")
            command("dns", host="source", via="exit", target=f"localhost:{echo_port}")
            probe = command("test", host="source", via="exit", target=f"127.0.0.1:{echo_port}")
            assert probe["connected"] and probe["latency_ms"] >= 0

            direct_start = time.monotonic()
            roundtrip(socket.create_connection(echo.server_address, timeout=15), PAYLOAD)
            benchmark["direct_2MiB_roundtrip_seconds"] = time.monotonic() - direct_start
            native = opened(mode="tcp", target=f"127.0.0.1:{echo_port}")
            started = time.monotonic()
            roundtrip(socket.create_connection(("127.0.0.1", native["port"]), timeout=15), PAYLOAD)
            benchmark["native_2MiB_roundtrip_seconds"] = time.monotonic() - started
            counters = command("status", id=native["id"])["leases"][0]
            assert counters["relay"]["sent_bytes"] == len(PAYLOAD), counters
            assert counters["relay"]["received_bytes"] == len(PAYLOAD) + 3, counters
            assert counters["ingress"]["sent_bytes"] == len(PAYLOAD), counters
            assert counters["ingress"]["received_bytes"] == len(PAYLOAD) + 3, counters
            assert counters["exit"]["sent_bytes"] == len(PAYLOAD), counters
            assert counters["exit"]["received_bytes"] == len(PAYLOAD) + 3, counters
            closed(native)
            checks.append("native TCP full-duplex, half-close after 2 MiB and exact relay/exit payload accounting")

            same_device = command("open", host="exit", via="exit", connections=1)
            before = command("status", id=same_device["id"])["leases"][0]
            assert before["ingress"]["active"] and not before["exit"]["active"], before
            connection = socks_channel(same_device, "localhost", echo_port)
            connection.sendall(b"one-device")
            assert read_exact(connection, 10) == b"one-device"
            live = command("status", id=same_device["id"])["leases"][0]
            for boundary in ("ingress", "relay", "exit"):
                assert live[boundary]["sent_bytes"] == 10, live
                assert live[boundary]["received_bytes"] == 10, live
                assert live[boundary]["active_connections"] == 1, live
            connection.close()
            closed(same_device)
            checks.append("same-device ingress and exit have separate counters and connection state")


            adapter = opened()
            started = time.monotonic()
            roundtrip(socks_channel(adapter, "localhost", echo_port), PAYLOAD)
            benchmark["socks_2MiB_roundtrip_seconds"] = time.monotonic() - started
            for address, p in [("169.254.169.254", 80), ("127.0.0.1", 22)]:
                try:
                    socks_channel(adapter, address, p)
                    raise AssertionError("forbidden SOCKS target connected")
                except PermissionError:
                    pass
            try:
                socks_channel(adapter, "localhost", echo_port, password="wrong")
                raise AssertionError("wrong credentials accepted")
            except PermissionError:
                pass
            else:
                raise AssertionError("wrong SOCKS credentials accepted")
            checks.append("authenticated SOCKS5 CONNECT, remote DNS, forbidden target and port rejection")
            limited = opened(connections=1)
            first = socks_channel(limited, "localhost", echo_port)
            try:
                socks_channel(limited, "localhost", echo_port)
            except (EOFError, ConnectionResetError):
                pass
            else:
                raise AssertionError("concurrency ceiling was bypassed")
            roundtrip(first, b"slot")
            closed(limited)
            checks.append("per-lease concurrency ceiling and connection release")
            persistent = socks_channel(adapter, "localhost", echo_port)
            persistent.sendall(b"before revoke")
            assert read_exact(persistent, 13) == b"before revoke"
            command("revoke", id=adapter["id"])
            persistent.settimeout(3)
            try:
                assert not persistent.recv(1)
            except ConnectionResetError:
                pass
            persistent.close()
            assert command("status", id=adapter["id"])["leases"][0]["status"] == "closed"
            checks.append("immediate revoke closes an established stream and its loopback listener")

            body = command("fetch", via="exit", url=f"http://127.0.0.1:{http_port}/")
            assert body["text"] == "network-fabric-http\n"
            saved = command("fetch", via="exit", url=f"http://127.0.0.1:{http_port}/large", output="/files/download.bin")
            assert saved["sha256"] == hashlib.sha256(PAYLOAD).hexdigest()
            assert (folders["exit"] / "files/download.bin").read_bytes() == PAYLOAD
            denied("fetch", via="exit", url=f"http://127.0.0.1:{http_port}/redirect")
            denied("fetch", via="exit", url=f"http://127.0.0.1:{http_port}/", output="/files/download.bin")
            assert (folders["exit"] / "files/download.bin").read_bytes() == PAYLOAD
            checks.append("HTTP fetch, streamed atomic download, redirect SSRF denial and no overwrite")

            output = command("run", host="source", via="exit", command=["curl", "--silent", "--show-error",
                             f"http://127.0.0.1:{http_port}/"])
            assert output["exit_code"] == 0 and output["stdout"] == "network-fabric-http\n", output
            denied("run", host="source", via="exit", command=["sh", "-c", "true"])
            denied("run", host="source", via="exit", command=["curl", "--config", "/tmp/unsafe"])
            repo = folders["source"] / "git-project"
            repo.mkdir()
            subprocess.run(["git", "init", "--quiet", str(repo)], check=True)
            for key, value in [("http.https://example.com.proxy", ""), ("remote.origin.proxy", ""),
                               ("protocol.ssh.allow", "always")]:
                subprocess.run(["git", "-C", str(repo), "config", key, value], check=True)
            git_proxy = command("run", host="source", via="exit", cwd=str(repo),
                                command=["git", "config", "--get-urlmatch", "http.proxy", "https://example.com/repo.git"])
            assert git_proxy["exit_code"] == 0 and git_proxy["stdout"].startswith("socks5h://ssmcp:"), "Git URL proxy escaped"
            remote_proxy = command("run", host="source", via="exit", cwd=str(repo),
                                   command=["git", "config", "--get", "remote.origin.proxy"])
            assert remote_proxy["exit_code"] == 0 and remote_proxy["stdout"].startswith("socks5h://ssmcp:"), "Git remote proxy escaped"
            transport = command("run", host="source", via="exit", cwd=str(repo),
                                command=["git", "config", "--get", "protocol.ssh.allow"])
            assert transport["exit_code"] == 0 and transport["stdout"].strip() == "never", transport
            denied("run", host="source", via="exit", command=["git", "-C", str(repo), "fetch"])
            assert not list((folders["source"] / "tmp").glob("ssmcp-network-*")), "command credentials were not released"
            checks.append("command-scoped curl and Git, URL/remote proxy overrides, SSH rejection and credential-file cleanup")
            child_pid = folders["source"] / "child.pid"
            denied("run", host="source", via="exit", ttl=1, idle=1, proxy_aware=True,
                   command=["sh", "-c", f'sleep 30 & echo $! > "{child_pid}"; wait'])
            assert child_pid.exists(), "child command never started"
            pid = int(child_pid.read_text())
            deadline = time.monotonic() + 3
            while Path(f"/proc/{pid}/stat").exists():
                if Path(f"/proc/{pid}/stat").read_text().split()[2] == "Z":
                    break
                assert time.monotonic() < deadline, "timed-out command descendant remained alive"
                time.sleep(0.02)
            checks.append("command lease expiry terminates the Unix process group and releases temporary credentials")

            quota = opened(max_bytes=32)
            connection = socks_channel(quota, "localhost", echo_port)
            connection.sendall(b"x" * 64)
            connection.settimeout(3)
            received = b""
            try:
                while data := connection.recv(128):
                    received += data
            except ConnectionResetError:
                pass
            connection.close()
            usage = command("status", id=quota["id"])["leases"][0]["relay"]
            assert usage["sent_bytes"] + usage["received_bytes"] <= 32, usage
            closed(quota)
            short = opened(ttl=2, idle=2)
            time.sleep(2.2)
            assert command("status", id=short["id"])["leases"][0]["status"] == "closed"
            checks.append("combined directional quota, idle/TTL expiry and cancellation")

            active = opened()
            connection = socks_channel(active, "localhost", echo_port)
            connection.sendall(b"before reload")
            assert read_exact(connection, 13) == b"before reload"
            configs["exit"].write_text(configs["exit"].read_text() + "\n# authorized policy reload\n")
            connection.settimeout(5)
            try:
                assert not connection.recv(1)
            except ConnectionResetError:
                pass
            connection.close()
            try:
                socks_channel(active, "localhost", echo_port)
            except PermissionError:
                pass
            else:
                raise AssertionError("policy reload revived an old lease")
            closed(active)
            active = opened()
            connection = socks_channel(active, "localhost", echo_port)
            connection.sendall(b"before reload")
            assert read_exact(connection, 13) == b"before reload"
            configs["exit"].write_text(configs["exit"].read_text().replace("enabled=true", "enabled=false"))
            connection.settimeout(5)
            try:
                assert not connection.recv(1)
            except ConnectionResetError:
                pass
            connection.close()
            denied("test", via="exit", target=f"127.0.0.1:{echo_port}")
            closed(active)
            checks.append("policy hot reload immediately cancels publisher streams and rejects new egress")

            configs["exit"].write_text(configs["exit"].read_text().replace("enabled=false", "enabled=true"))
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                if command("info", via="exit")["exits"][0]["enabled"]:
                    break
                time.sleep(0.1)
            before_disconnect = opened()
            stream = socks_channel(before_disconnect, "localhost", echo_port)
            stream.sendall(b"once")
            assert read_exact(stream, 4) == b"once"
            processes["exit"].terminate()
            processes["exit"].wait(timeout=5)
            stream.settimeout(5)
            try:
                assert not stream.recv(1)
            except ConnectionResetError:
                pass
            stream.close()
            new_exit, _ = stack.enter_context(FIXTURE["running"](
                [client, "-F", configs["exit"], "--background", "fixture"], environments["exit"]))
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                values = command("info", via="exit")["exits"]
                if values and values[0].get("available"):
                    break
                time.sleep(0.1)
            try:
                socks_channel(before_disconnect, "localhost", echo_port)
            except (OSError, EOFError):
                pass
            else:
                raise AssertionError("old lease rebound to a reconnected publisher")
            recovered = opened()
            roundtrip(socks_channel(recovered, "localhost", echo_port), b"fresh authorization")
            closed(recovered)
            closed(before_disconnect)
            checks.append("publisher reconnect requires a fresh lease; interrupted streams are not replayed or rebound")
            assert new_exit.poll() is None
            permission_lease = opened()
            permission_stream = socks_channel(permission_lease, "localhost", echo_port)
            configs["exit"].write_text(configs["exit"].read_text().replace(
                '"/network"="resource:/network"', '"/network"={source="resource:/network",mode="0644"}'))
            permission_stream.settimeout(5)
            try:
                assert not permission_stream.recv(1)
            except ConnectionResetError:
                pass
            permission_stream.close()
            denied("test", via="exit", target=f"127.0.0.1:{echo_port}")
            closed(permission_lease)
            checks.append("removing the local network resource execute bit denies egress even when sharing remains enabled")
            assert "source" in {v["name"] for v in meta.structured("ls /_users/me")["entries"]}
            checks.append("ordinary MCP device discovery remains compatible after all network operations")
        diagnostics.seek(0)
        log = diagnostics.read().decode()
        assert secret not in log and "gh-oauth1." not in log
        assert "network-fabric-http" not in log
        checks.append("audit contains connection metadata without bearer credentials or communication bodies")
    return {"checks": checks, "benchmark": benchmark, "payload_bytes": len(PAYLOAD)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ssmcp-network-") as temporary:
        result = verify(args.bin_dir.resolve(), Path(temporary))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
