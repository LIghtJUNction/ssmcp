#!/usr/bin/env python3
"""End-to-end HTTPS verification of server-side wasmcp WebAssembly plugins in ssmcpd."""

from __future__ import annotations

import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parent.parent
WASM_PATH = ROOT / "examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm"


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def generate_tls(work: Path) -> tuple[Path, Path]:
    cert = work / "server.crt"
    key = work / "server.key"
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            str(key),
            "-out",
            str(cert),
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost,IP:127.0.0.1",
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return cert, key


def wait_port(port: int, proc: subprocess.Popen[str]) -> None:
    deadline = time.monotonic() + 15.0
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"ssmcpd exited early with {proc.returncode}")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("timed out waiting for ssmcpd to listen")


def rpc_post(
    port: int,
    token: str,
    body: dict,
    *,
    path: str = "/mcp",
    session_id: str | None = None,
) -> tuple[int, dict[str, str], dict]:
    ctx = ssl._create_unverified_context()
    conn = http.client.HTTPSConnection("127.0.0.1", port, context=ctx, timeout=15)
    headers = {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
        "MCP-Protocol-Version": "2025-11-25",
    }
    if session_id:
        headers["Mcp-Session-Id"] = session_id
    conn.request("POST", path, json.dumps(body).encode("utf-8"), headers)
    resp = conn.getresponse()
    raw = resp.read().decode("utf-8")
    resp_headers = {k.lower(): v for k, v in resp.getheaders()}
    conn.close()
    parsed = json.loads(raw) if raw.strip() else {}
    return resp.status, resp_headers, parsed


def main() -> int:
    ssmcpd = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/debug/ssmcpd"
    if not ssmcpd.is_file():
        raise SystemExit(f"missing ssmcpd binary: {ssmcpd}")
    if not WASM_PATH.is_file():
        raise SystemExit(f"missing compiled reference plugin: {WASM_PATH}")

    sha256 = hashlib.sha256(WASM_PATH.read_bytes()).hexdigest()
    work = Path(tempfile.mkdtemp(prefix="ssmcp-wasmcp-e2e-"))
    proc: subprocess.Popen[str] | None = None
    try:
        cert, key = generate_tls(work)
        accounts_dir = work / "accounts"
        port = free_port()
        cfg = work / "receiver.toml"
        cfg.write_text(
            f"""[server]
listen = "127.0.0.1:{port}"
cert = "{cert}"
key = "{key}"
public_url = "https://wasmcp-test.local:{port}"

[lan]
accounts_dir = "{accounts_dir}"

[[tools.wasm]]
id = "example"
path = "{WASM_PATH}"
sha256 = "{sha256}"
prefix = "wasm_"
max_memory_mib = 16
timeout_ms = 3000
fuel = 20000000

[[tools.wasm]]
id = "root_only"
path = "{WASM_PATH}"
sha256 = "{sha256}"
prefix = "root_"
root_only = true
max_memory_mib = 16
timeout_ms = 3000
fuel = 20000000
""",
            encoding="utf-8",
        )

        # 1. Verify --check-config loads, pins SHA-256, and reports discovered Wasm tools.
        checked = subprocess.run(
            [str(ssmcpd), "-F", str(cfg), "--check-config"],
            check=True,
            capture_output=True,
            text=True,
        )
        assert "wasm_calc" in checked.stdout, checked.stdout
        assert "wasm_json_extract" in checked.stdout, checked.stdout
        assert "root_calc" in checked.stdout, checked.stdout

        # 2. Provision a local LAN account token.
        token_run = subprocess.run(
            [str(ssmcpd), "-F", str(cfg), "accounts", "add", "alice"],
            check=True,
            capture_output=True,
            text=True,
        )
        token = token_run.stdout.strip()
        assert token, "empty LAN token"

        # 3. Start ssmcpd over HTTPS.
        proc = subprocess.Popen(
            [str(ssmcpd), "-F", str(cfg)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        wait_port(port, proc)

        # 4. Initialize MCP session at /mcp.
        status, headers, init = rpc_post(
            port,
            token,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "wasmcp-e2e", "version": "1.0"},
                },
            },
        )
        assert status == 200, (status, init)
        session = headers.get("mcp-session-id")
        assert session, headers

        # 5. List tools and confirm built-in + wasmcp tools appear together.
        status, _, listed = rpc_post(
            port,
            token,
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
            session_id=session,
        )
        assert status == 200, (status, listed)
        names = [tool["name"] for tool in listed["result"]["tools"]]
        assert "shell" in names, names
        assert "wasm_calc" in names, names
        assert "wasm_json_extract" in names, names
        assert "root_calc" in names, names

        # 6. Call wasm_calc over HTTPS MCP.
        status, _, calc = rpc_post(
            port,
            token,
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "wasm_calc",
                    "arguments": {"op": "mul", "a": 9, "b": 8},
                },
            },
            session_id=session,
        )
        assert status == 200, (status, calc)
        result = calc["result"]
        assert result["isError"] is False, result
        assert result["content"][0]["text"] == "72", result
        assert result["structuredContent"]["result"] == 72.0, result

        # 7. Call wasm_json_extract over HTTPS MCP.
        status, _, extracted = rpc_post(
            port,
            token,
            {
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "wasm_json_extract",
                    "arguments": {
                        "input": '{"service":{"runtime":"wasmtime","spec":"wasmcp"}}',
                        "pointer": "/service/spec",
                    },
                },
            },
            session_id=session,
        )
        assert status == 200, (status, extracted)
        ext = extracted["result"]
        assert ext["isError"] is False, ext
        assert ext["structuredContent"]["value"] == "wasmcp", ext

        print("PASS wasmcp HTTPS E2E: check-config, SHA-256 pin, tools/list, calc, json_extract")
        return 0
    finally:
        if proc is not None and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
