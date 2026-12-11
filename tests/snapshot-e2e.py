#!/usr/bin/env python3
"""Loopback TLS relays and private SigV4 object storage. No cloud account required."""
import argparse
import base64
import contextlib
import hashlib
import hmac
import http.server
import json
import os
from pathlib import Path
import re
import runpy
import ssl
import tempfile
import threading
import time
from types import SimpleNamespace

s = SimpleNamespace(**runpy.run_path(str(Path(__file__).with_name("share-e2e.py"))))
fx, require = s.fx, s.require


class Bucket(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def verify(self, data):
        hdr = self.headers
        stamp = hdr["x-amz-date"]
        date = stamp[:8]
        names = ["host", "x-amz-content-sha256", "x-amz-date"]
        if hdr.get("Range"):
            names.append("range")
        if self.server.session:
            names.append("x-amz-security-token")
        require(hdr.get("x-amz-security-token") == self.server.session, "wrong STS token")
        require(re.fullmatch(r"/fixture/ssmcp/v1/[a-f0-9]{32}", self.path), "unexpected object path")
        require(hdr["Host"] == f"localhost:{self.server.server_port}", "unexpected host")
        payload = hashlib.sha256(data).hexdigest()
        require(hdr["x-amz-content-sha256"] == payload, "payload not signed")
        signed = ";".join(sorted(names))
        lines = [self.command, self.path, ""] + [n + ":" + hdr[n] for n in sorted(names)]
        canonical = "\n".join([*lines, "", signed, payload])
        scope = f"{date}/{self.server.region}/s3/aws4_request"
        sig = ("AWS4" + self.server.secret).encode()
        for part in scope.split("/"):
            sig = hmac.digest(sig, part.encode(), "sha256")
        text = f"AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{hashlib.sha256(canonical.encode()).hexdigest()}"
        signature = hmac.digest(sig, text.encode(), "sha256").hex()
        expected = f"AWS4-HMAC-SHA256 Credential=LOOPBACK/{scope}, SignedHeaders={signed}, Signature={signature}"
        require(hmac.compare_digest(hdr["Authorization"], expected), "bad SigV4 signature")

    def serve(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            self.verify(data)
        except Exception as error:
            self.server.errors.append(str(error))
            self.send_error(403)
            return
        store = self.server
        status, result = 200, b""
        if self.command == "PUT":
            if store.fail_put:
                self.send_error(503)
                return
            store.objects[self.path] = data
        elif self.command == "DELETE":
            if store.fail_delete:
                self.send_error(503)
                return
            store.objects.pop(self.path, None)
            status = 204
        else:
            result = store.objects[self.path]
            if rng := self.headers.get("Range"):
                start, end = map(int, rng.removeprefix("bytes=").split("-"))
                status, result = 206, result[start:end + 1]
            if store.corrupt:
                result = bytes([result[0] ^ 1]) + result[1:]
        self.send_response(status)
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)

    do_GET = do_DELETE = do_PUT = serve


@contextlib.contextmanager
def storage(site, region):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Bucket)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(site.cert, site.key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.objects, server.errors = {}, []
    server.secret, server.region = os.urandom(32).hex(), region
    server.session = os.urandom(16).hex() if region != "auto" else None
    server.fail_put = server.fail_delete = server.corrupt = False
    site.environment.update(
        METER_SNAPSHOT_ENDPOINT=f"https://localhost:{server.server_port}",
        METER_SNAPSHOT_BUCKET="fixture", METER_SNAPSHOT_REGION=region,
        METER_SNAPSHOT_ACCESS_KEY_ID="LOOPBACK", METER_SNAPSHOT_SECRET_ACCESS_KEY=server.secret,
        METER_SNAPSHOT_CA=str(site.cert), METER_SNAPSHOT_RELAY_CA=str(site.cert))
    if server.session:
        site.environment["METER_SNAPSHOT_SESSION_TOKEN"] = server.session
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
        require(not server.errors, str(server.errors))


def wait_for_removal(store):
    for _ in range(80):
        if not store.objects:
            return
        time.sleep(0.05)
    raise AssertionError("private object was not removed")


def test(root, binaries, processes, region):
    a = fx.Site("source", root / "source", processes, binaries)
    b = fx.Site("target", root / "target", processes, binaries, issuer_path="/ssmcp")
    with contextlib.ExitStack() as stack:
        owner = stack.enter_context(contextlib.closing(fx.Mcp(a, fx.OWNER)))
        guest = stack.enter_context(contextlib.closing(fx.Mcp(b, fx.GUEST)))
        a.start_publishers(owner)
        options = dict(path=s.FILE, visibility="unlisted", snapshot=True)
        fx.denied(owner.command("share " + json.dumps(options)), "no snapshot service")
        store = stack.enter_context(storage(a, region))
        s.pair(a, b, binaries)
        s.approved(guest, "user", visible=True)
        s.approved(owner, "user", visible=True)
        who = fx.GUEST_NAME + "@" + s.authority(b)
        for q in [{**options, "path": s.DIR},
                  dict(user=who, path=s.FILE, permissions="rw-", snapshot=True)]:
            fx.denied(owner.command("share " + json.dumps(q)), "incompatible snapshot")
        action = owner.structured("share " + json.dumps({**options, "visibility": "public"}))
        page = a.web(action["url"], fx.OWNER)[2]
        require("离线快照" in page and not store.objects, "copied before approval or missing disclosure")
        fields = {"csrf": fx.Forms(page).csrf(), "decision": "approve"}
        status = a.web(action["url"], fx.OWNER, method="POST",
                       fields={**fields, "csrf": "wrong"})[0]
        require(status == 403 and not store.objects, "invalid confirmation started a copy")
        store.fail_put = True
        status = a.web(action["url"], fx.OWNER, method="POST", fields=fields)[0]
        require(status == 503 and not store.objects and b"report.txt" not in s.content(a, s.INDEX),
                "failed upload was published")
        require(owner.structured("action " + action["action_id"])["status"] == "pending",
                "failed upload consumed approval")
        store.fail_put = False
        location = a.root / "docs" / "shared" / "report.txt"
        location.write_bytes(b"")
        empty = s.approved(owner, "share", path=s.FILE, visibility="public", snapshot=True, expires_in=2)
        require(empty["size"] == 0 and s.content(a, empty["url"]) == b"", "empty snapshot failed")
        require(b"report.txt" in s.content(a, s.INDEX), "public snapshot missing")
        time.sleep(2.1)
        s.unavailable(a, empty["url"])
        s.restart(a, binaries, "expired")
        wait_for_removal(store)
        with location.open("wb") as large:
            large.truncate(32 * 1024 * 1024 + 1)
        big = owner.structured("share " + json.dumps(options))
        page = a.web(big["url"], fx.OWNER)[2]
        status = a.web(big["url"], fx.OWNER, method="POST",
                       fields={"csrf": fx.Forms(page).csrf(), "decision": "approve"})[0]
        require(status == 413 and not store.objects, "oversized snapshot reached storage")
        original = bytes(range(256)) * 5100
        location.write_bytes(original)
        link = s.approved(owner, "share", **options)
        require(link["snapshot"] and link["size"] == len(original), "snapshot metadata missing")
        named = s.approved(owner, "share", user=who, path=s.FILE, permissions="r--", snapshot=True)
        location.write_bytes(b"replacement")
        require(s.content(a, link["url"]) == original, "live replacement reached snapshot")
        a.named_publishers["light"].terminate()
        a.named_publishers["light"].wait(timeout=5)
        s.restart(a, binaries, "offline")
        size = 1024 * 1024
        status, headers, data = s.anonymous(a, link["url"], headers={"Range":f"bytes={size-7}-{size+2}"})
        require(status == 206 and data == original[size-7:size+3], f"cross-block range failed, HTTP {status} bytes={len(data)} objects={len(store.objects)}")
        status, headers, data = s.anonymous(a, link["url"], "HEAD")
        require(status == 200 and int(headers["Content-Length"]) == len(original) and not data, "HEAD failed")
        require(s.anonymous(a, link["url"], headers={"Range":"bytes=10000000-"})[0] == 416, "invalid range")
        store.corrupt = True
        require(s.anonymous(a, link["url"])[0] == 503, "corrupt data returned")
        store.corrupt = False
        require(s.content(a, link["url"]) == original, "offline download failed")
        part = guest.structured("read " + json.dumps({"path":named["path"], "encoding":"base64",
                                                       "offset":size-7, "limit":10}))
        require(base64.b64decode(part["base64"]) == original[size-7:size+3], "offline named read failed")
        s.unavailable(a, s.INDEX + named["share_id"])
        require(guest.structured("stat " + named["path"])["size"] == len(original), "offline stat changed")
        require(b"report.txt" not in s.content(a, s.INDEX), "private snapshot listed")
        store.fail_delete = True
        s.revoke_link(owner, s.FILE, link)
        s.approved(owner, "access", kind="revoke", user=who, path=s.FILE)
        fx.denied(guest.command("read " + named["path"]), "named snapshot after revoke")
        require(len(store.objects) == 2, "failed DELETE did not retain objects for retry")
        store.fail_delete = False
        s.restart(a, binaries, "cleanup")
        wait_for_removal(store)
        s.unavailable(a, link["url"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--meter", type=Path, required=True)
    args = parser.parse_args()
    binaries = {n: fx.binary(args.bin_dir / n, n) for n in ("ssmcp", "ssmcpd")}
    binaries["meter"] = fx.binary(args.meter, "meter")
    for region in ("auto", "us-west-2"):
        with tempfile.TemporaryDirectory(prefix="snapshot-") as temp:
            root = Path(temp)
            processes = fx.Processes(root)
            try:
                test(root, binaries, processes, region)
            except Exception:
                processes.diagnostics()
                raise
            finally:
                processes.close()
        print("PASS", region, "TLS SigV4, failed PUT, range integrity, offline relay, revoke and retry")


if __name__ == "__main__":
    main()
