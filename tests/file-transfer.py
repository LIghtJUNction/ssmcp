#!/usr/bin/env python3
"""Exercise binary transfer capabilities over real TLS and the publisher tunnel.

Only loopback listeners and synthetic credentials are used. The fixture checks
published files on disk, so success requires the transfer to reach the publisher.
Run after building both binaries:
    python3 tests/file-transfer.py --bin-dir /path/to/debug
"""
import argparse
import base64
import contextlib
import hashlib
import hmac
import http.client
import io
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

FIXTURE = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
DEVICE = "transfer-device"
PREFIX = f"/_users/me/{DEVICE}"
LARGE_BYTES = 17 * 1024 * 1024


def digest(data):
    return hashlib.sha256(data).hexdigest()


def oauth(secret, subject, resource, expires):
    def b64(data):
        return base64.urlsafe_b64encode(data).decode().rstrip("=")
    audience = b64(hashlib.sha256(resource.encode()).digest())
    payload = f"gh-oauth1.{subject}~mcp~{audience}.{expires}"
    return payload + "." + b64(hmac.digest(secret.encode(), payload.encode(), "sha256"))


def isolated_environment(root):
    env = {"PATH": os.defpath, "LANG": "C.UTF-8", "TZ": "UTC"}
    for key, name in [
        ("XDG_STATE_HOME", "state"), ("XDG_CONFIG_HOME", "config"),
        ("XDG_CACHE_HOME", "cache"), ("XDG_RUNTIME_DIR", "run"),
        ("TMPDIR", "tmp"),
    ]:
        directory = root / name
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    return env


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
    secret = "file-transfer-loopback-signing-key-" + os.urandom(16).hex()
    env = isolated_environment(root)
    server_env = dict(env, SSMCP_TOKEN_KEY=secret)
    FIXTURE["seed_publisher"](root / "state", secret, "1", origin, "github-1", cert)
    files, readonly = root / "files", root / "readonly"
    files.mkdir()
    readonly.mkdir()
    (readonly / "note.txt").write_bytes(b"read-only fixture\n")
    (root / "outside.txt").write_bytes(b"outside mount\n")
    if os.name != "nt":
        (files / "escape").symlink_to(root / "outside.txt")
        (files / "escape-dir").symlink_to(root, target_is_directory=True)
    server = root / "server.toml"
    server.write_text(f'''
[server]
listen = "127.0.0.1:{port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
public_url = "{origin}"
''')
    config = root / "publisher.toml"
    config.write_text(f'''
publisher_name = "{DEVICE}"

[mounts]
"/files" = "{files}"
"/readonly" = {{ source = "{readonly}", mode = "0555" }}

[hosts."github-1@localhost"]
alias = "fixture"
server_port = {port}
ca_file = "{cert}"
''')

    def raw():
        return http.client.HTTPSConnection("localhost", port, timeout=15, context=tls)

    def control():
        return FIXTURE["oauth_fixture_connection"](raw(), secret, origin)

    def public_path(url):
        parsed = urlsplit(url)
        assert parsed.scheme == "https" and parsed.netloc == urlsplit(origin).netloc
        assert not parsed.username and not parsed.password and not parsed.fragment
        assert parsed.path.startswith("/mcp/_transfer/"), parsed.path
        return parsed.path + ("?" + parsed.query if parsed.query else "")

    def request(method, url, body=None, headers=None):
        with contextlib.closing(raw()) as connection:
            connection.request(method, public_path(url), body=body, headers=headers or {})
            with connection.getresponse() as response:
                return response.status, response.headers, response.read()

    def ticket(meta, action, path, **fields):
        result = meta.shell(action + " " + json.dumps(dict(path=path, **fields)))
        assert not result.get("isError"), result
        info = result["structuredContent"]
        public_path(info["url"])
        assert info["method"] == ("PUT" if action == "upload" else "GET"), info
        assert 0 < info["expires_in"] <= 900, info
        # No source bearer or file bytes may leak into the small MCP result.
        encoded = json.dumps(info)
        assert "gh-oauth1." not in encoded and len(encoded) < 8192
        return info

    def upload(meta, name, payload, **fields):
        return ticket(meta, "upload", PREFIX + "/files/" + name,
                      size=len(payload), sha256=digest(payload), **fields)

    def denied(meta, action, path, **fields):
        result = meta.shell(action + " " + json.dumps(dict(path=path, **fields)))
        assert result.get("isError"), result

    checks = []
    with FIXTURE["running"]([daemon, "-F", server], server_env) as (receiver, _):
        FIXTURE["wait_for_listener"](receiver, port)
        with FIXTURE["running"]([client, "-F", config, "--background", "fixture"], env) as (publisher, _):
            FIXTURE["wait_for_publisher"](control, publisher, "fixture-oauth:1")
            with contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")) as meta:
                names = {e["name"] for e in meta.structured("ls /_users/me")["entries"]}
                assert DEVICE in names, names

                # One MCP ticket carries metadata; a single HTTPS body carries 17 MiB.
                payload = bytes(range(256)) * (LARGE_BYTES // 256)
                item = upload(meta, "large.bin", payload)
                start = time.monotonic()
                status, _, body = request("PUT", item["url"], payload, {
                    "Content-Type": "application/octet-stream",
                    "Content-Length": str(len(payload)),
                })
                assert status == 200, (status, body)
                receipt = json.loads(body)
                assert receipt["status"] == "complete" and receipt["offset"] == len(payload), receipt
                assert receipt["sha256"] == digest(payload), receipt
                assert (files / "large.bin").read_bytes() == payload
                upload_seconds = round(time.monotonic() - start, 3)
                status, headers, body = request("HEAD", item["url"])
                assert status == 200 and not body
                assert int(headers["Upload-Offset"]) == len(payload)
                assert int(headers["Upload-Length"]) == len(payload)
                assert headers["Upload-Complete"] == "true"
                # Replaying a completed capability cannot apply a second write.
                assert request("PUT", item["url"], b"replacement")[0] == 409
                assert (files / "large.bin").read_bytes() == payload
                checks.append("17 MiB single raw HTTPS upload; completed replay rejected")

                # Real cloud-sandbox helper uses one file handle, a root MCP
                # metadata ticket and binary HTTPS, not a base64 shell write.
                helper = Path(__file__).resolve().parents[1] / "scripts/ssmcp_upload.py"
                api = runpy.run_path(str(helper))
                uploader = api["Uploader"](origin + "/mcp",
                    oauth(secret, "1", origin + "/mcp", int(time.time()) + 600), context=tls)
                sandbox = root / "sandbox"
                sandbox.mkdir()
                source = sandbox / "generated file.bin"
                source.write_bytes(payload)
                destination = PREFIX + "/files/helper-large.bin"
                result = uploader.upload_file(source, destination)
                assert result == {"route": "https_put", "status": "complete",
                    "destination": destination, "size": len(payload),
                    "offset": len(payload), "sha256": digest(payload)}, result
                assert (files / "helper-large.bin").read_bytes() == payload

                empty = sandbox / "empty.bin"
                empty.write_bytes(b"")
                cli_env = {**env, "SSL_CERT_FILE": str(cert),
                    "SSMCP_MCP_TOKEN": oauth(secret, "1", origin + "/mcp", int(time.time()) + 600)}
                cli = subprocess.run([sys.executable, str(helper),
                    str(empty), PREFIX + "/files/helper-empty.bin", "--remote", origin + "/mcp", "--progress"],
                    check=True, capture_output=True, text=True, env=cli_env)
                assert json.loads(cli.stdout)["status"] == "complete"
                cli_progress = [json.loads(line) for line in cli.stderr.splitlines()]
                assert cli_progress[-1] == {"stage": "complete", "total_bytes": 0, "offset": 0}
                assert not any(secret in cli.stderr for secret in (cli_env["SSMCP_MCP_TOKEN"], origin, str(empty)))
                assert (files / "helper-empty.bin").read_bytes() == b""
                for target in (destination, PREFIX + "/readonly/helper.bin"):
                    try:
                        uploader.upload_file(source, target)
                    except api["UploadError"]:
                        pass
                    else:
                        raise AssertionError("helper accepted a forbidden overwrite or readonly destination")
                assert (files / "helper-large.bin").read_bytes() == payload
                assert not (readonly / "helper.bin").exists()

                # Interrupt the first attempted response after a real partial
                # upload. The same ticket's HEAD provides the accepted offset.
                class Partial(api["Uploader"]):
                    interrupted = False
                    resumed = False

                    def _request(self, method, url, body=None, headers=None):
                        if method == "PUT" and not self.interrupted:
                            self.interrupted = True
                            block = body.read(4096)
                            status, _, receipt = super()._request(method, url, block,
                                {**headers, "Content-Length": str(len(block))})
                            assert status == 200 and json.loads(receipt)["status"] == "partial"
                            raise OSError("fixture lost partial response")
                        if method == "PUT":
                            assert headers["Upload-Offset"] == "4096"
                            self.resumed = True
                        return super()._request(method, url, body, headers)

                partial = Partial(origin + "/mcp",
                    oauth(secret, "1", origin + "/mcp", int(time.time()) + 600), context=tls, progress=True)
                captured = io.StringIO()
                with contextlib.redirect_stderr(captured):
                    result = partial.upload_file(source, PREFIX + "/files/helper-resumed.bin")
                events = [json.loads(line) for line in captured.getvalue().splitlines()]
                assert any(e["stage"] == "retrying_same_ticket" and e["offset"] == 0 for e in events)
                assert any(e["stage"] == "server_confirmed" and e["offset"] == 4096 for e in events)
                assert events[-1] == {"stage": "complete", "total_bytes": len(payload), "offset": len(payload)}
                assert not any(secret in captured.getvalue() for secret in (str(source), origin, partial.token))
                assert partial.resumed and result["status"] == "complete"
                assert (files / "helper-resumed.bin").read_bytes() == payload
                checks.append("cloud helper actual CLI zero-byte and 17 MiB upload; no overwrite/readonly; interrupted PUT resumed via HEAD on same ticket with redacted progress")

                # An expanded-looking reference still cannot bypass the relay's
                # SSRF restrictions: exercise the real receive_file branch
                # without downloading any external/public file in this fixture.
                try:
                    denied_reference = uploader.upload_file(
                        {"download_url": "https://127.0.0.1/forbidden", "file_id": "file_private_fixture"},
                        PREFIX + "/files/forbidden-reference.bin")
                except api["UploadError"]:
                    pass
                else:
                    until = time.monotonic() + 10
                    while time.monotonic() < until:
                        info = uploader.transfer_status(denied_reference["job_id"])
                        if info["status"] in ("failed", "cancelled"):
                            break
                        assert info["status"] != "complete", info
                        time.sleep(0.05)
                    else:
                        raise AssertionError("private source was not rejected")
                assert not (files / "forbidden-reference.bin").exists()
                checks.append("helper platform-reference route retains genuine receiver SSRF restrictions")



                fetched = ticket(meta, "download", PREFIX + "/files/large.bin")
                assert fetched["size"] == len(payload) and fetched["sha256"] == digest(payload)
                status, headers, content = request("GET", fetched["url"])
                assert status == 200 and content == payload
                assert int(headers["Content-Length"]) == len(payload)
                offset = 5 * 1024 * 1024 + 17
                status, headers, content = request(
                    "GET", fetched["url"], headers={"Range": f"bytes={offset}-"}
                )
                assert status == 206 and content == payload[offset:]
                assert headers["Content-Range"] == f"bytes {offset}-{len(payload)-1}/{len(payload)}"
                status, headers, content = request(
                    "GET", fetched["url"], headers={"Range": "bytes=10-100"}
                )
                assert status == 206 and content == payload[10:101]
                assert request("GET", fetched["url"],
                               headers={"Range": f"bytes={len(payload)}-"})[0] == 416
                assert request("GET", fetched["url"],
                               headers={"Range": "bytes=0-1,4-5"})[0] == 416
                checks.append("full and ranged download; invalid ranges rejected")

                status, _, body = request("DELETE", item["url"])
                assert status == 200 and json.loads(body)["cancelled"] is False, (status, body)
                assert (files / "large.bin").read_bytes() == payload
                checks.append("deleting a completed upload receipt preserves the published file")

                (files / "changing.bin").write_bytes(b"original source")
                changed = ticket(meta, "download", PREFIX + "/files/changing.bin")
                (files / "changing.bin").write_bytes(b"source modified after preparation")
                assert request("GET", changed["url"])[0] == 409
                assert request("GET", changed["url"], headers={"Range": "bytes=0-4"})[0] == 409
                checks.append("source changes invalidate full and ranged downloads")

                item = upload(meta, "resumed.bin", payload)
                first = 3 * 1024 * 1024 + 13
                status, _, body = request("PUT", item["url"], payload[:first])
                assert status == 200 and json.loads(body)["status"] == "partial", (status, body)
                assert not (files / "resumed.bin").exists()
                status, headers, _ = request("HEAD", item["url"])
                assert status == 200 and int(headers["Upload-Offset"]) == first
                assert headers["Upload-Complete"] == "false"
                assert request("PUT", item["url"], b"x",
                               {"Upload-Offset": str(first - 1)})[0] == 409
                status, headers, _ = request("HEAD", item["url"])
                assert status == 200 and int(headers["Upload-Offset"]) == first
                status, _, body = request("PUT", item["url"], payload[first:], {
                    "Upload-Offset": str(first), "Content-Length": str(len(payload) - first),
                })
                assert status == 200 and json.loads(body)["status"] == "complete", (status, body)
                assert (files / "resumed.bin").read_bytes() == payload
                checks.append("resumable PUT and HEAD; offset conflicts preserve prefix")

                empty = upload(meta, "empty.bin", b"")
                status, _, body = request("PUT", empty["url"], b"")
                assert status == 200 and json.loads(body)["status"] == "complete", (status, body)
                assert (files / "empty.bin").read_bytes() == b""
                empty_download = ticket(meta, "download", PREFIX + "/files/empty.bin")
                assert request("GET", empty_download["url"])[::2] == (200, b"")
                checks.append("zero-byte upload and download")

                (files / "preserved.bin").write_bytes(b"original")
                item = ticket(meta, "upload", PREFIX + "/files/preserved.bin",
                              size=4, sha256="0" * 64, overwrite=True)
                status, _, _ = request("PUT", item["url"], b"oops")
                assert 400 <= status < 500, status
                assert (files / "preserved.bin").read_bytes() == b"original"
                item = upload(meta, "too-long.bin", b"1234")
                assert 400 <= request("PUT", item["url"], b"12345")[0] < 500
                assert not (files / "too-long.bin").exists()
                request("DELETE", item["url"])
                denied(meta, "upload", PREFIX + "/files/large.bin",
                       size=1, sha256=digest(b"x"))
                denied(meta, "upload", PREFIX + "/files/invalid-digest.bin",
                       size=1, sha256="bad")
                denied(meta, "upload", PREFIX + "/files/oversize.bin",
                       size=8 * 1024 ** 3 + 1, sha256="0" * 64)
                checks.append("length and digest failure preserve destination; declared limit enforced")

                item = upload(meta, "create-race.bin", b"transfer")
                (files / "create-race.bin").write_bytes(b"concurrent creator")
                status, _, _ = request("PUT", item["url"], b"transfer")
                assert 400 <= status < 500
                assert (files / "create-race.bin").read_bytes() == b"concurrent creator"
                (files / "replace-race.bin").write_bytes(b"baseline")
                item = upload(meta, "replace-race.bin", b"transfer", overwrite=True)
                (files / "replace-race.bin").write_bytes(b"concurrent editor")
                status, _, _ = request("PUT", item["url"], b"transfer")
                assert 400 <= status < 500
                assert (files / "replace-race.bin").read_bytes() == b"concurrent editor"
                checks.append("concurrent create and overwrite races preserve other writer")

                item = upload(meta, "interrupted.bin", payload)
                connection = raw()
                connection.putrequest("PUT", public_path(item["url"]))
                connection.putheader("Content-Type", "application/octet-stream")
                connection.putheader("Content-Length", str(len(payload)))
                connection.endheaders()
                connection.send(payload[:65536])
                connection.close()
                assert not (files / "interrupted.bin").exists()
                # An in-flight PUT owns the transfer until its interrupted body
                # has been observed. HEAD may report that bounded busy period.
                deadline = time.monotonic() + 5
                while True:
                    status, headers, _ = request("HEAD", item["url"])
                    if status != 409 or time.monotonic() >= deadline:
                        break
                    time.sleep(0.05)
                assert status == 200, status
                received = int(headers["Upload-Offset"])
                assert 0 <= received <= 65536
                status, _, body = request("PUT", item["url"], payload[received:], {
                    "Upload-Offset": str(received),
                    "Content-Length": str(len(payload) - received),
                })
                assert status == 200 and json.loads(body)["status"] == "complete", (status, body)
                assert (files / "interrupted.bin").read_bytes() == payload
                checks.append("interrupted HTTP body remains unpublished and can resume")

                item = upload(meta, "cancelled.bin", payload)
                assert request("PUT", item["url"], payload[:1024])[0] == 200
                assert 200 <= request("DELETE", item["url"])[0] < 300
                assert request("HEAD", item["url"])[0] in (404, 410)
                assert not (files / "cancelled.bin").exists()
                checks.append("cancellation invalidates capability and removes partial upload")

                item = upload(meta, "cancel-in-flight.bin", payload)
                active = raw()
                active.putrequest("PUT", public_path(item["url"]))
                active.putheader("Content-Type", "application/octet-stream")
                active.putheader("Content-Length", str(len(payload)))
                active.endheaders()
                active.send(payload[:65536])
                deadline = time.monotonic() + 3
                while request("HEAD", item["url"])[0] != 409:
                    assert time.monotonic() < deadline, "partial PUT never became active"
                    time.sleep(0.02)
                assert request("DELETE", item["url"])[0] == 204
                with contextlib.suppress(OSError):
                    active.send(b"additional bytes after cancellation")
                active.close()
                assert request("HEAD", item["url"])[0] in (404, 410)
                assert not (files / "cancel-in-flight.bin").exists()
                checks.append("cancellation during an active HTTP body cannot publish a file")

                readonly_ticket = ticket(meta, "download", PREFIX + "/readonly/note.txt")
                assert request("GET", readonly_ticket["url"])[2] == b"read-only fixture\n"
                denied(meta, "upload", PREFIX + "/readonly/new.bin", size=1, sha256=digest(b"x"))
                for path in [
                    PREFIX + "/files/../outside.txt",
                    PREFIX + "/files/../../outside.txt",
                    "/_users/another/~" + DEVICE + "/files/large.bin",
                    "/files/large.bin",
                    "https://example.invalid/file",
                ]:
                    denied(meta, "download", path)
                if os.name != "nt":
                    denied(meta, "download", PREFIX + "/files/escape")
                    denied(meta, "download", PREFIX + "/files/escape-dir/outside.txt")
                    denied(meta, "upload", PREFIX + "/files/escape",
                           size=1, sha256=digest(b"x"), overwrite=True)
                    denied(meta, "upload", PREFIX + "/files/escape-dir/new.bin",
                           size=1, sha256=digest(b"x"))
                with contextlib.closing(raw()) as connection:
                    connection.request("POST", "/mcp/_users/me/" + DEVICE + "/_/transfer",
                                       body="{}", headers={"Content-Type": "application/json"})
                    with connection.getresponse() as response:
                        assert response.status == 404
                        response.read()
                with contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:2")) as other:
                    denied(other, "download", PREFIX + "/files/large.bin")
                checks.append("read-only, own-device scope, symlinks and traversal denied")

                # The transfer URL is not a replacement for the lifetime of its
                # original authorization. Do not wait 15 minutes in an E2E test.
                expiry = int(time.time()) + 4
                short_token = oauth(secret, "1", origin + "/mcp", expiry)
                short = FIXTURE["Meta"](raw, short_token)
                short_ticket = ticket(short, "download", PREFIX + "/files/empty.bin")
                short.close()
                time.sleep(max(0, expiry - time.time()) + 0.1)
                assert request("GET", short_ticket["url"])[0] in (401, 403, 404, 410)
                checks.append("expired issuing authorization invalidates a live transfer URL")

                # Existing transfer capabilities must not survive a publisher
                # change that removes write permission from their mount.
                item = upload(meta, "reload-denied.bin", b"blocked")
                original = config.read_text()
                config.write_text(original.replace(
                    '"/files" = "' + str(files) + '"',
                    '"/files" = { source = "' + str(files) + '", mode = "0555" }',
                ))
                deadline = time.monotonic() + 5
                while time.monotonic() < deadline:
                    rows = meta.structured("ls " + PREFIX)["entries"]
                    row = next(entry for entry in rows if entry["name"] == "files")
                    if int(row["mode"], 8) & 0o200 == 0:
                        break
                    time.sleep(0.05)
                else:
                    raise AssertionError("publisher did not apply directory mode reload")
                assert 400 <= request("PUT", item["url"], b"blocked")[0] < 500
                assert not (files / "reload-denied.bin").exists()
                checks.append("mount reload revokes pending write capability")

    print(json.dumps({
        "status": "passed", "checks": checks, "large_bytes": LARGE_BYTES,
        "large_sha256": digest(payload), "single_put_seconds": upload_seconds,
        "large_upload_http_requests": 1, "large_upload_mcp_ticket_requests": 1,
        "scope": "Real loopback TLS, receiver, tunnel and publisher; no production accounts",
        "not_covered_here": ["Meter permission/lock revocation", "15-minute ticket TTL"],
    }, indent=2))


def verify_access(client, daemon, meter, root):
    """Reuse real Meter's isolated account/action fixture; never edit user state."""
    access = runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))
    root.mkdir(mode=0o700)
    processes = access["Processes"](root)
    checks = []
    try:
        with contextlib.ExitStack() as stack:
            site = access["Site"]("transfer-access", root / "site", processes,
                                  {"ssmcp": client, "ssmcpd": daemon, "meter": meter})
            owner = access["Mcp"](site, access["OWNER"])
            other_client = access["Mcp"](site, access["OWNER"])
            stack.callback(owner.close)
            stack.callback(other_client.close)
            site.start_publishers(owner)
            path = "/_users/me/light/docs/outside.txt"
            assert owner.read(path) == "outside the shared directory\n"

            def request(method, url, body=None):
                parsed = urlsplit(url)
                assert f"{parsed.scheme}://{parsed.netloc}" == site.origin
                assert parsed.path.startswith("/mcp/_transfer/")
                with contextlib.closing(http.client.HTTPSConnection(
                        "localhost", site.tls_port, timeout=15, context=site.tls)) as connection:
                    connection.request(method, parsed.path, body=body)
                    with connection.getresponse() as response:
                        return response.status, response.read()

            prepared = owner.command("download " + json.dumps({"path": path}))
            assert not prepared.get("isError"), prepared
            item = prepared["structuredContent"]
            assert request("GET", item["url"]) == (200, b"outside the shared directory\n")
            action = access["request_action"](owner, "lock", {"path": path})
            access["approve"](site, action, access["OWNER"],
                              password=access["FIRST_PASSWORD"],
                              repeat_password=access["FIRST_PASSWORD"])
            assert 400 <= request("GET", item["url"])[0] < 500
            blocked = owner.command("download " + json.dumps({"path": path}))
            access["denied"](blocked, "locked file transfer")
            unlock = access["human_required"](blocked)
            access["approve"](site, unlock, access["OWNER"], password=access["FIRST_PASSWORD"])
            allowed = owner.structured("download " + json.dumps({"path": path}))
            assert request("GET", allowed["url"]) == (200, b"outside the shared directory\n")
            access["denied"](
                other_client.command("download " + json.dumps({"path": path})),
                "transfer unlock is confined to its issuing MCP client",
            )
            checks.append("issued download capability rechecks lock and its original client identity")

            payload = b"must remain unpublished"
            upload_path = "/_users/me/light/docs/blocked-new.bin"
            item = owner.structured("upload " + json.dumps({
                "path": upload_path, "size": len(payload),
                "sha256": digest(payload), "overwrite": False,
            }))
            access["configure"](owner, "/_users/me/light/docs", mode="0500")
            assert 400 <= request("PUT", item["url"], payload)[0] < 500
            assert not (site.root / "docs" / "blocked-new.bin").exists()
            access["denied"](
                owner.command("upload " + json.dumps({
                    "path": "/_users/me/light/docs/also-blocked.bin",
                    "size": len(payload), "sha256": digest(payload),
                })), "upload cannot bypass receiver parent-directory read-only policy",
            )
            checks.append("issued upload capability rechecks parent-directory permissions")
    except Exception:
        processes.diagnostics()
        raise
    finally:
        processes.close()
    print(json.dumps({
        "status": "passed", "checks": checks,
        "scope": "Real loopback TLS, SSMCPD, publisher and Meter with synthetic human actions",
    }, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--meter", type=Path, help="also check real isolated Meter lock and permission revocation")
    args = parser.parse_args()
    directory = args.bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="file-transfer-", dir=scratch) as name:
        verify(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix),
               Path(name).resolve())
        if args.meter:
            verify_access(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix),
                          args.meter.resolve(), Path(name).resolve() / "meter-access")


if __name__ == "__main__":
    main()
