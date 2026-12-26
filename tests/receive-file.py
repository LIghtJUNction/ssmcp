#!/usr/bin/env python3
"""Receive a public HTTPS file through real MCP and isolated publishers.

The source is this repository's immutable MIT license. TLS to the receiver and
publisher uses existing synthetic OAuth fixtures; outbound HTTPS uses normal
public certificate/IP validation. No production bypass or private-URL allowlist
is used. This verifies the MCP contract, not ChatGPT's file-reference injection.
"""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import tempfile
import time

BASE = runpy.run_path(str(Path(__file__).with_name("file-transfer.py")))
FIXTURE = BASE["FIXTURE"]
SOURCE_URL = "https://raw.githubusercontent.com/LIghtJUNction/ssmcp/92feaac1d6c53c714080495a12e5b738bc38d3d0/LICENSE"
SOURCE_SIZE = 1070
SOURCE_SHA = "97016fcf641f0ebb5c3fb6a0eda2e2bec82aecd443f3acd24a536499d5fa28a4"
SECRET_MARKER = "signed-query-must-not-appear"
DEVICE = "receive-device"
PREFIX = f"/_users/me/{DEVICE}"
TERMINAL = {"complete", "failed", "cancelled"}


def rpc(meta, method, params=None):
    call = getattr(meta, "request", None) or meta.rpc
    status, _, reply = call(method, params)
    assert status == 200 and "result" in reply, (status, reply)
    return reply["result"]


def command(meta, text):
    call = getattr(meta, "shell", None) or meta.command
    reply = call(text)
    assert SECRET_MARKER not in json.dumps(reply), reply
    assert "gh-oauth1." not in json.dumps(reply), reply
    return reply


def catalog(meta):
    tools = rpc(meta, "tools/list")["tools"]
    assert [tool["name"] for tool in tools] == ["shell", "receive_file", "wait_event"], tools
    tool = tools[0]
    assert tool["_meta"]["openai/fileParams"] == ["file"], tool
    schema = tool["inputSchema"]
    assert schema["required"] == ["command"], schema
    file = schema["properties"]["file"]
    assert file["type"] == "object"
    assert set(file["required"]) == {"download_url", "file_id"}
    for field in ("download_url", "file_id", "mime_type", "file_name"):
        assert file["properties"][field]["type"] == "string"
    direct = tools[1]
    assert direct["_meta"]["openai/fileParams"] == ["file"], direct
    assert direct["inputSchema"]["required"] == ["file", "destination"], direct
    assert direct["inputSchema"]["properties"]["file"] == file, direct
    return tool


def receive(meta, destination, *, url=SOURCE_URL, file=None, **options):
    file = file if file is not None else {
        "download_url": url, "file_id": "file_public_fixture",
        "mime_type": "text/plain", "file_name": "LICENSE",
    }
    reply = rpc(meta, "tools/call", {
        "name": "shell",
        "arguments": {
            "command": "receive_file " + json.dumps({"destination":destination, **options}),
            "file": file,
        },
    })
    encoded = json.dumps(reply)
    assert len(encoded) < 8192 and SECRET_MARKER not in encoded, reply
    assert SOURCE_URL not in encoded and "gh-oauth1." not in encoded, reply
    return reply


def wait(meta, identity, expected="complete"):
    deadline = time.monotonic() + 90
    previous = 0
    while time.monotonic() < deadline:
        reply = command(meta, "transfer status " + identity)
        assert not reply.get("isError"), reply
        info = reply["structuredContent"]
        assert info["id"] == identity and info["offset"] >= previous, info
        previous = info["offset"]
        if info["status"] in TERMINAL or info["status"] == "paused":
            assert info["status"] == expected, info
            return info
        time.sleep(0.05)
    raise AssertionError(("receive job did not settle", info))


def complete(meta, reply, path, source_verified=False):
    assert not reply.get("isError"), reply
    info = wait(meta, reply["structuredContent"]["id"])
    assert info["size"] == info["offset"] == SOURCE_SIZE, info
    assert info["sha256"] == SOURCE_SHA, info
    assert info["source_verified"] is source_verified, info
    assert path.stat().st_size == SOURCE_SIZE, path
    assert hashlib.sha256(path.read_bytes()).hexdigest() == SOURCE_SHA, path
    return info


def denied(meta, destination, **options):
    reply = receive(meta, destination, **options)
    if not reply.get("isError"):
        failed = wait(meta, reply["structuredContent"]["id"], "failed")
        assert failed.get("error"), failed
        if "expected_sha256" in options:
            assert failed["source_verified"] is False, failed


def isolated(meta, identity):
    for action in ("status", "resume", "cancel"):
        assert command(meta, f"transfer {action} {identity}").get("isError")
    listing = command(meta, "transfer list")["structuredContent"]["transfers"]
    assert not any(item["id"] == identity for item in listing), listing


def verify(client, daemon, root):
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "ec",
        "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1",
        "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
        "-addext", "basicConstraints=critical,CA:FALSE",
        "-keyout", key, "-out", cert,
    ], check=True, capture_output=True)
    port, = FIXTURE["reserve_ports"](1)
    origin = f"https://localhost:{port}"
    tls = ssl.create_default_context(cafile=cert)
    secret = "receive-file-fixture-" + os.urandom(16).hex()
    env = BASE["isolated_environment"](root)
    FIXTURE["seed_publisher"](root / "state", secret, "1", origin, "github-1", cert)
    files, readonly = root / "files", root / "readonly"
    files.mkdir()
    readonly.mkdir()
    outside = root / "outside.txt"
    outside.write_bytes(b"outside mount remains intact\n")
    if os.name != "nt":
        (files / "escape").symlink_to(outside)
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten = "127.0.0.1:{port}"\ncert = {json.dumps(str(cert))}\nkey = {json.dumps(str(key))}\ntoken_key_env = "SSMCP_TOKEN_KEY"\npublic_url = {json.dumps(origin)}\n')
    config = root / "publisher.toml"
    config.write_text(f'publisher_name = "{DEVICE}"\n[mounts]\n"/files" = {json.dumps(str(files))}\n"/readonly" = {{ source = {json.dumps(str(readonly))}, mode = "0555" }}\n[hosts."github-1@localhost"]\nalias = "fixture"\nserver_port = {port}\nca_file = {json.dumps(str(cert))}\n')

    def control():
        connection = http.client.HTTPSConnection("localhost", port, timeout=20, context=tls)
        return FIXTURE["oauth_fixture_connection"](connection, secret, origin)

    checks = []
    with contextlib.ExitStack() as stack:
        receiver, _ = stack.enter_context(FIXTURE["running"](
            [daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret)))
        FIXTURE["wait_for_listener"](receiver, port)
        publisher, _ = stack.enter_context(FIXTURE["running"](
            [client, "-F", config, "--background", "fixture"], env))
        FIXTURE["wait_for_publisher"](control, publisher, "fixture-oauth:1")
        meta = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")))
        catalog(meta)
        checks.append("both receiver entry points preserve OpenAI file schema and fileParams metadata")
        destination = PREFIX + "/files/"
        direct = {"name": "receive_file", "arguments": {
            "destination": destination + "direct.bin",
            "file": {"download_url": SOURCE_URL, "file_id": "file_direct"},
            "expected_size": SOURCE_SIZE, "expected_sha256": SOURCE_SHA,
        }}
        reply = rpc(meta, "tools/call", direct)
        assert SOURCE_URL not in json.dumps(reply)
        complete(meta, reply, files / "direct.bin", source_verified=True)
        checks.append("dedicated receive_file transfers and verifies a file without exposing its URL")

        # The same client helper chooses the platform-reference path by type.
        # The fixture is a genuinely accessible known public file, not a fake
        # ChatGPT-upload URL or a caller filesystem path.
        helper = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/ssmcp_upload.py"))
        uploader = helper["Uploader"](origin + "/mcp",
            BASE["oauth"](secret, "1", origin + "/mcp", int(time.time()) + 600), context=tls)
        for attempt in range(1, 4):
            receipt = uploader.upload_file({"download_url": SOURCE_URL, "file_id": "file_helper"},
                destination + "helper-reference.bin", expected_size=SOURCE_SIZE,
                expected_sha256=SOURCE_SHA)
            assert receipt["route"] == "receive_file" and SOURCE_URL not in json.dumps(receipt)
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline:
                status = uploader.transfer_status(receipt["job_id"])
                if status["status"] in TERMINAL or status["status"] == "paused":
                    break
                time.sleep(0.05)
            else:
                raise AssertionError("helper receive_file job did not settle")
            if status["status"] == "complete":
                assert status["sha256"] == SOURCE_SHA and status["offset"] == SOURCE_SIZE, status
                break
            transient = (
                attempt < 3
                and status["status"] == "failed"
                and status.get("offset") == 0
                and status.get("source_verified") is False
            )
            assert transient, status
            time.sleep(attempt)
        assert hashlib.sha256((files / "helper-reference.bin").read_bytes()).hexdigest() == SOURCE_SHA
        checks.append("unified helper selects real platform reference and polls the original job")

        with contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")) as scoped:
            # An unqualified path narrows this session. A device-qualified path
            # creates a separate, resumable context and leaves the caller at root.
            scoped.structured("chroot /files")
            assert scoped.structured("pwd")["root"] == "/files"
            assert [t["name"] for t in rpc(scoped, "tools/list")["tools"]] == ["shell", "wait_event"]
            refused = rpc(scoped, "tools/call", direct)
            assert refused.get("isError") and "account root" in json.dumps(refused), refused
        checks.append("chroot sessions neither list nor execute dedicated receive_file")
        target = files / "猫猫 license.txt"
        first = complete(meta, receive(meta, destination + target.name,
            expected_size=SOURCE_SIZE, expected_sha256=SOURCE_SHA), target, source_verified=True)
        checks.append("public HTTPS fetch reaches a real publisher; Unicode destination, exact size and expected digest verified")

        before = command(meta, "transfer list")["structuredContent"]["transfers"]
        for unexpanded in (
            "file_00000000000000000000000000000001",
            "/workspace/private-photo.jpg",
            {"file_id": "file_fixture"},
            {"download_url": SOURCE_URL + "?" + SECRET_MARKER},
        ):
            rejected = receive(meta, destination + "unexpanded.bin", file=unexpanded)
            assert rejected.get("isError"), rejected
            assert "File input was not expanded by the client" in json.dumps(rejected), rejected
            assert not (files / "unexpanded.bin").exists()
        after = command(meta, "transfer list")["structuredContent"]["transfers"]
        assert {job["id"] for job in before} == {job["id"] for job in after}
        checks.append("unexpanded IDs, local paths and incomplete file objects return client guidance without creating jobs")

        opaque_id = "artifact://private/" + SECRET_MARKER + "/视频.mp4"
        opaque_target = files / "opaque-id.bin"
        opaque = complete(meta, receive(meta, destination + opaque_target.name,
            file={"download_url": SOURCE_URL, "file_id": opaque_id},
            expected_size=SOURCE_SIZE, expected_sha256=SOURCE_SHA),
            opaque_target, source_verified=True)
        assert opaque["source"] == "file:sha256:" + hashlib.sha256(opaque_id.encode()).hexdigest()
        checks.append("opaque file identifiers are accepted and fingerprinted without leaking metadata")

        original = b"keep existing file"
        existing = files / "existing.bin"
        existing.write_bytes(original)
        denied(meta, destination + existing.name)
        assert existing.read_bytes() == original
        complete(meta, receive(meta, destination + existing.name, overwrite=True), existing)
        checks.append("default no-overwrite preserves existing bytes; explicit overwrite completes")

        for name, fields in (
            ("bad-hash.bin", {"expected_sha256": "0" * 64}),
            ("bad-size.bin", {"expected_size": SOURCE_SIZE - 1}),
        ):
            denied(meta, destination + name, **fields)
            assert not (files / name).exists()
        checks.append("incorrect expected length or SHA-256 cannot publish a destination")

        for path in (
            PREFIX + "/readonly/blocked.bin", "relative.bin",
            destination + "../outside.txt", "/_users/github-1/files/blocked.bin",
        ):
            denied(meta, path)
        if os.name != "nt":
            denied(meta, destination + "escape", overwrite=True)
        assert outside.read_bytes() == b"outside mount remains intact\n"
        assert not (readonly / "blocked.bin").exists()
        checks.append("readonly, relative, traversal, shared-user and symlink destinations are rejected")

        for url in (
            "http://example.com/file", "file:///etc/passwd", "https://127.0.0.1/file",
            "https://[::1]/file", "https://[::ffff:127.0.0.1]/file",
            "https://169.254.169.254/latest/meta-data/",
            "https://example.com:8443/file", "https://user:pass@example.com/file",
            "https://example.com/file#fragment",
        ):
            denied(meta, destination + "bad-url.bin",
                   url=url + ("?" + SECRET_MARKER if "#" not in url else ""))
        assert not (files / "bad-url.bin").exists()
        checks.append("scheme, private/link-local/mapped addresses, nonstandard port, userinfo and fragments rejected without URL leakage")

        minimal = {"download_url": SOURCE_URL, "file_id": "file_optional_metadata"}
        minimal_reply = command(meta, "receive_file " + json.dumps({
            "file": minimal, "destination": destination + "minimal.bin",
        }))
        complete(meta, minimal_reply, files / "minimal.bin")
        checks.append("root shell alias receives files with optional mime_type and file_name omitted")

        other = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:2")))
        isolated(other, first["id"])
        checks.append("another account cannot list, cancel or resume the receive job")

        for action in ("resume", "cancel"):
            info = command(meta, f"transfer {action} {first['id']}")["structuredContent"]
            assert info["status"] == "complete", info
        assert hashlib.sha256(target.read_bytes()).hexdigest() == SOURCE_SHA
        checks.append("retry and cancellation after publication preserve the completed file")

    print(json.dumps({"status": "passed", "checks": checks,
        "scope": "Real isolated receiver/publisher, synthetic OAuth, immutable public HTTPS fixture; not ChatGPT file injection"},
        indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    args = parser.parse_args()
    directory = args.bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="receive-file-", dir=scratch) as name:
        verify(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix), Path(name).resolve())


if __name__ == "__main__":
    main()
