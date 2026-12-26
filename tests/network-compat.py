#!/usr/bin/env python3
"""Check mixed-version discovery, unsupported network capability and fail-closed filesystem transition."""
import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import tempfile

BASE = runpy.run_path(str(Path(__file__).with_name("file-transfer.py")))
FX = BASE["FIXTURE"]


class CompatMeta(FX["Meta"]):
    def __init__(self, connect, token, endpoint="/mcp"):
        self.connect, self.endpoint, self.next_id = connect, endpoint, 0
        self.headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json",
                        "Accept": "application/json, text/event-stream"}
        status, headers, payload = self.request("initialize", {"protocolVersion": "2025-11-25"})
        assert status == 200 and payload["result"]["serverInfo"]["name"] in {"ssmcp-meta", "ssmcp-filesystem"}, payload
        self.headers["Mcp-Session-Id"] = headers["Mcp-Session-Id"]
        self.headers["MCP-Protocol-Version"] = payload["result"]["protocolVersion"]
        assert self.request("notifications/initialized", notification=True)[0] == 202
        assert "shell" in {tool["name"] for tool in self.request("tools/list")[2]["result"]["tools"]}


def pair(client, daemon, root, expect_network):
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                    "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert],
                   check=True, capture_output=True)
    port, = FX["reserve_ports"](1)
    origin = f"https://localhost:{port}"
    tls = ssl.create_default_context(cafile=cert)
    secret = "network-compat-" + os.urandom(16).hex()
    env = BASE["isolated_environment"](root)
    FX["seed_publisher"](Path(env["XDG_STATE_HOME"]), secret, "1", origin, "github-1", cert)
    files = root / "files"
    files.mkdir()
    (files / "compat.txt").write_text("ordinary mounts still work\n")
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten="127.0.0.1:{port}"\ncert={json.dumps(str(cert))}\nkey={json.dumps(str(key))}\n'
                      f'token_key_env="SSMCP_TOKEN_KEY"\npublic_url={json.dumps(origin)}\n')
    config = root / "publisher.toml"
    config.write_text(f'publisher_name="compat"\n[mounts]\n"/files"={json.dumps(("dir:" if expect_network else "") + str(files))}\n'
                      f'[hosts."github-1@localhost"]\nalias="fixture"\nserver_port={port}\nca_file={json.dumps(str(cert))}\n')

    def connection():
        return FX["oauth_fixture_connection"](
            http.client.HTTPSConnection("localhost", port, timeout=15, context=tls), secret, origin)

    with contextlib.ExitStack() as stack:
        receiver, _ = stack.enter_context(FX["running"]([daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret)))
        FX["wait_for_listener"](receiver, port)
        publisher, _ = stack.enter_context(FX["running"]([client, "-F", config, "--background", "fixture"], env))
        FX["wait_for_publisher"](connection, publisher, "fixture-oauth:1")
        with contextlib.closing(CompatMeta(connection, "fixture-oauth:1")) as meta:
            assert "compat" in {v["name"] for v in meta.structured("ls /_users/me")["entries"]}
            response = meta.shell("read /_users/me/compat/files/compat.txt")
            # v0.20's separate filesystem grammar/catalog change requires a
            # paired receiver/publisher upgrade. Mixed catalogs must fail closed;
            # never reinterpret legacy tool execution as native file execution.
            if expect_network:
                assert response.get("isError") and "catalog" in json.dumps(response), response
            else:
                assert "ordinary mounts still work" in json.dumps(response), response
            result = meta.shell("net list")
            if expect_network:
                assert not result.get("isError"), result
                assert result["structuredContent"]["exits"][0]["available"] is False, result
            else:
                assert result.get("isError"), result
            response = meta.shell('write {"path":"/_users/me/compat/files/compat.txt","text":"compatible write"}')
            if expect_network:
                assert response.get("isError") and "catalog" in json.dumps(response), response
                assert (files / "compat.txt").read_text() == "ordinary mounts still work\n"
            else:
                assert not response.get("isError"), response
                assert (files / "compat.txt").read_text() == "compatible write"


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin-dir", type=Path, required=True)
    p.add_argument("--old-client", type=Path, required=True)
    p.add_argument("--old-daemon", type=Path, required=True)
    args = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="ssmcp-network-compat-") as temp:
        root = Path(temp)
        for name in ("new-server", "old-server"):
            (root / name).mkdir()
        pair(args.old_client.resolve(), args.bin_dir.resolve() / "ssmcpd", root / "new-server", True)
        pair(args.bin_dir.resolve() / "ssmcp", args.old_daemon.resolve(), root / "old-server", False)
    print(json.dumps({"checks": [
        "old publisher with new receiver: authenticated discovery works; network reported unavailable",
        "new publisher with old receiver: discovery and basic file read/write work; net rejected explicitly",
        "new receiver with old publisher: filesystem catalog mismatch rejects file operations without changing files"
    ], "limitations": ["The v0.20 filesystem API requires both peers to upgrade; this is not full file API backward compatibility."],
        "old_client": subprocess.check_output([args.old_client, "--version"], text=True).strip(),
        "old_daemon": subprocess.check_output([args.old_daemon, "--version"], text=True).strip()}, indent=2))


if __name__ == "__main__":
    main()
