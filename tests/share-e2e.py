#!/usr/bin/env python3
"""Exercise public downloads and named shares between two isolated TLS relays.

Run with --bin-dir /path/to/debug --meter /path/to/meter. Uses only loopback,
temporary native files, synthetic accounts, test certificates and local binaries.
No permissions, shares, devices, or credentials from an existing site are used.
"""
import argparse
import base64
import hashlib
import contextlib
import http.client
import json
import os
from pathlib import Path
import runpy
import tempfile
import time
from types import SimpleNamespace
from urllib.parse import quote, urlsplit


fx = SimpleNamespace(**runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py"))))
require = fx.require
DIR = "/_users/alice-e2e/light/docs/shared"
FILE = DIR + "/report.txt"
INDEX = "/mcp/_shares/"


def authority(site):
    return urlsplit(site.origin).netloc


def restart(site, binaries, label):
    site.meter_process.terminate()
    site.meter_process.wait(timeout=5)
    site.meter_process = site.processes.start(
        f"{site.label}-meter-{label}", [binaries["meter"], site.root / "meter.toml"],
        site.environment, site.root)
    site.processes.wait_listener(site.meter_process, site.meter_port)


def pair(source, target, binaries):
    key = os.urandom(32).hex()
    for site, remote in ((source, target), (target, source)):
        site.environment.update(
            METER_SHARE_PEERS=json.dumps({authority(remote): "TEST_PAIR_KEY"}),
            METER_SHARE_CA=str(remote.cert), TEST_PAIR_KEY=key)
        restart(site, binaries, "paired")


def approved(client, verb, **fields):
    action = client.structured(verb + " " + json.dumps(fields))
    require(action.get("status") == "human_action_required", f"{verb} skipped confirmation")
    require(client.structured("action " + action["action_id"])["status"] == "pending",
            "unconfirmed change already took effect")
    fx.approve(client.site, action, client.subject)
    result = client.structured("action " + action["action_id"])
    require(result.get("status") == "completed", "approved action did not complete")
    return result


def anonymous(site, url, method="GET", headers=None):
    parsed = urlsplit(url)
    require(not parsed.netloc or f"{parsed.scheme}://{parsed.netloc}" == site.origin,
            "generated URL does not point at the resource's own relay")
    require(parsed.path.startswith(INDEX) and not parsed.fragment and not parsed.query,
            "unexpected share URL")
    conn = http.client.HTTPSConnection("localhost", site.tls_port, timeout=15, context=site.tls)
    try:
        conn.request(method, parsed.path, headers=headers or {})
        reply = conn.getresponse()
        data = reply.read(2 * 1024 * 1024 + 1)
        require(len(data) <= 2 * 1024 * 1024, "response exceeds fixture bound")
        return reply.status, reply.headers, data
    finally:
        conn.close()


def content(site, url):
    status, headers, body = anonymous(site, url)
    require(status == 200, f"expected anonymous read to succeed, got {status}")
    require("no-store" in headers.get("Cache-Control", ""), "share response is cacheable")
    require(headers.get("Set-Cookie") is None, "anonymous access required a session")
    return body


def unavailable(site, url, method="GET"):
    status, _, body = anonymous(site, url, method)
    require(status in (400, 401, 403, 404, 405, 410), f"{method} should be denied, got {status}")
    require(fx.REPORT.encode() not in body and fx.SECRET.encode() not in body,
            "denied response contained file contents")


def revoke_link(owner, path, item):
    approved(owner, "access", kind="revoke_link", path=path, share_id=item["share_id"])
    unavailable(owner.site, item["url"])


def browser(owner, checks):
    site = owner.site
    url = owner.structured("ls " + FILE)["entries"][0]["access_url"]
    status, _, page = site.web(url, fx.OWNER)
    require(status == 200 and 'name="visibility"' in page, "missing link controls")
    form = next(f for f in fx.Forms(page).forms if f["fields"].get("kind") == "grant")
    fields = {**form["fields"], "visibility": "unlisted", "expires_in": 3600, "directory": "false"}
    status, headers, _ = site.web(form["action"], fx.OWNER, method="POST", fields=fields)
    require(status == 303, "browser creation did not request human approval")
    fx.approve(site, {"url":headers["Location"]}, fx.OWNER)
    status, _, page = site.web(url, fx.OWNER)
    form = fx.Forms(page).for_button("kind", "revoke_link")
    address = INDEX + form["fields"]["share_id"]
    require(address in page, "managed link is not displayed")
    status, _, mine = site.web("/_/shares", fx.OWNER)
    require(status == 200 and address in mine, "owner dashboard does not display link")
    status, _, theirs = site.web("/_/shares", fx.GUEST)
    require(status == 200 and address not in theirs, "another account saw a private link")
    form = fx.Forms(mine).for_button("kind", "revoke_link")
    status, headers, data = anonymous(site, address, headers={"Range":"bytes=0-3"})
    require(status == 206 and data == fx.REPORT.encode()[:4], "partial download failed")
    status, headers, data = anonymous(site, address, method="HEAD")
    require(status == 200 and int(headers["Content-Length"]) == len(fx.REPORT.encode()) and not data,
            "HEAD did not preserve file metadata")
    fields = {**form["fields"], "kind":"revoke_link"}
    status, headers, _ = site.web(form["action"], fx.OWNER, method="POST", fields=fields)
    require(status == 303, "browser revoke did not request human approval")
    fx.approve(site, {"url":headers["Location"]}, fx.OWNER)
    unavailable(site, address)
    require(address not in site.web("/_/shares", fx.OWNER)[2], "revoked link stayed on dashboard")
    checks.append("browser create and revoke, HEAD, range download")


def links(owner, binaries, checks):
    site = owner.site
    share = approved(owner, "share", path=FILE, visibility="unlisted", expires_in=3600)
    url = share["url"]
    require(url.startswith(site.origin + INDEX), "link omitted site origin")
    require(content(site, url) == fx.REPORT.encode(), "anonymous download changed the file")
    unavailable(site, url, "DELETE")
    unavailable(site, url, "POST")
    unavailable(site, url + "/extra")
    unavailable(site, url + "/%2e%2e")
    unavailable(site, url + "/path%2Ffile")
    require(content(site, url) == fx.REPORT.encode(), "visitor cancelled the owner's link")
    require(urlsplit(url).path.encode() not in content(site, INDEX), "unlisted share appeared publicly")
    restart(site, binaries, "persistence")
    require(content(site, url) == fx.REPORT.encode(), "share lost across Meter restart")
    revoke_link(owner, FILE, share)
    checks.append("confirmed unlisted file, independent of login, persisted and owner-revoked")

    folder = site.root / "docs" / "shared"
    name = "演示 #1&+.bin"
    payload = bytes(range(256)) * 1024
    (folder / name).write_bytes(payload)
    fx.private_text(folder / ".hidden", "local only")
    fx.private_text(folder / "executable.sh", "#!/bin/sh\nexit 1\n", executable=True)
    (folder / "alias").symlink_to(site.root / "docs" / "outside.txt")
    link = approved(owner, "share", path=DIR, visibility="public", expires_in=3600)
    root = link["url"].rstrip("/")
    listing = content(site, root)
    require(urlsplit(root).path.encode() in content(site, INDEX), "public link absent from index")
    require(b"report.txt" in listing and b"outside.txt" not in listing, "wrong directory contents")
    require(content(site, root + "/" + quote(name)) == payload, "binary download changed bytes")
    for child in (".hidden", "executable.sh", "alias"):
        require(child.encode() not in listing, "unsupported entry exposed in index")
        unavailable(site, root + "/" + child)
    lock = fx.request_action(owner, "lock", {"path": DIR + "/secret.txt"})
    fx.approve(site, lock, fx.OWNER, password=fx.FIRST_PASSWORD, repeat_password=fx.FIRST_PASSWORD)
    require(b"secret.txt" not in content(site, root), "locked entry listed")
    unavailable(site, root + "/secret.txt")
    require(content(site, root + "/report.txt") == fx.REPORT.encode(), "sibling became unavailable")
    new_file = folder / "new.txt"
    new_file.write_bytes(b"live file")
    require(content(site, root + "/new.txt") == b"live file", "added directory entry unavailable")
    fx.configure(owner, DIR + "/new.txt", mode="0700")
    unavailable(site, root + "/new.txt")
    require(b"new.txt" not in content(site,root), "restricted entry remained in listing")
    revoke_link(owner, DIR, link)
    unavailable(site, root + "/report.txt")
    require(urlsplit(root).path.encode() not in content(site, INDEX), "revoked item stayed in index")
    checks.append("public index, binary and Unicode paths, native file restrictions, locks, revocation")

    short = approved(owner, "share", path=FILE, visibility="unlisted", expires_in=2)
    require(content(site, short["url"]) == fx.REPORT.encode(), "new short-lived link unavailable")
    time.sleep(2.1)
    unavailable(site, short["url"])
    checks.append("expiry stops a previously working download")


def federation(owner, guest, other, checks):
    approved(guest, "user", visible=True)
    approved(owner, "user", visible=True)
    recipient = fx.GUEST_NAME + "@" + authority(guest.site)
    directory = f"/_users/{fx.OWNER_NAME}@{authority(owner.site)}/~light/docs/shared"
    path = directory + "/report.txt"
    fx.denied(guest.command("read " + path), "unapproved remote access")
    file_grant = approved(owner, "share", path=FILE, user=recipient, permissions="r--", expires_in=3600)
    require(file_grant.get("path") == path and "url" not in file_grant, "wrong named share result")
    unavailable(owner.site, INDEX + file_grant["share_id"])
    require(guest.read(path) == fx.REPORT, "wrong federated file")
    with contextlib.closing(fx.Mcp(owner.site, fx.GUEST)) as local:
        local_path = f"/_users/{fx.OWNER_NAME}/~light/docs/shared/report.txt"
        fx.denied(local.command("read " + local_path), "same numeric subject on source relay")
    require(guest.structured("stat " + path)["kind"] == "file", "remote stat failed")
    page = guest.structured("read " + json.dumps({"path": path, "offset": 1, "limit": 4}))
    require(page["text"] == fx.REPORT[1:5], "federated read lost byte range")
    fx.denied(other.command("read " + path), "different subject on approved relay")
    fx.denied(guest.command("ls " + directory), "file grant expanded to parent")
    sibling = directory + "/演示 #1&+.bin"
    fx.denied(guest.command("read " + json.dumps({"path": sibling, "encoding": "base64"})),
              "file grant expanded to sibling")
    fx.denied(guest.command("append " + json.dumps({"path": path, "text": "x"})), "remote append")
    fx.denied(guest.command("exec " + path + " {}"), "remote execution")
    approved(owner, "access", kind="revoke", path=FILE, user=recipient)
    fx.denied(guest.command("read " + path), "revoked remote read in existing session")
    checks.append("named grant between two TLS relays, stat and ranged read, identity and scope, revocation")

    approved(owner, "share", path=DIR, user=recipient, permissions="r-x", expires_in=3600)
    hosts = guest.structured("ls /_shared")["entries"]
    root = "/_shared/" + authority(owner.site)
    require([h["path"] for h in hosts] == [root], "unexpected peer directory")
    mounts = guest.structured("ls " + root)["entries"]
    require(len(mounts) == 1 and mounts[0]["source"] == directory, "grant not projected")
    mount = mounts[0]["path"]
    require(other.structured("ls " + root)["entries"] == [], "mount visible to different account")
    guest.structured("cd " + mount)
    require(guest.read("report.txt") == fx.REPORT, "mounted relative read failed")
    guest.structured("cd /")
    entries = guest.structured("ls " + directory)["entries"]
    entry = next(e for e in entries if e["name"] == "report.txt")
    require(not any(e["name"] in {"secret.txt", "alias", ".hidden", "executable.sh"} for e in entries),
            "remote directory exposed an excluded child")
    require(entry["path"] == path, "listing did not preserve the federated path")
    require(guest.read(entry["path"]) == fx.REPORT, "shared directory child unreadable")
    fx.denied(guest.command("write " + json.dumps({"path": path, "text": "no"})),
              "read-only directory allowed writes")
    fx.denied(guest.command("exec " + directory + "/executable.sh {}"),
              "directory traversal permission allowed execution")
    fx.denied(guest.command("read " + directory + "/secret.txt"), "locked directory child")
    approved(owner, "access", kind="revoke", path=DIR, user=recipient)
    require(guest.structured("ls " + root)["entries"] == [], "revoked grant stayed in mount list")
    fx.denied(guest.command("read " + mount + "/report.txt"), "revoked mount")
    fx.denied(guest.command("ls " + directory), "revoked remote listing")
    fx.denied(guest.command("read " + path), "revoked remote child")
    checks.append("directory listing and child reads across relays, followed by recursive revocation")


def active_shares(owner, guest, other, checks):
    site = owner.site
    recipient = fx.GUEST_NAME + "@" + authority(guest.site)
    root = "/_shared/" + authority(site)
    source = f"/_users/{fx.OWNER_NAME}@{authority(site)}/~light"

    def deliver(client, path, **data):
        return client.command("write " + json.dumps({"path": path, **data}))

    def rejected(path, **data):
        fx.denied(owner.command("share " + json.dumps({"path": path, **data})),
                  "invalid grant " + path)

    def shared_path(target):
        entries = guest.structured("ls " + root)["entries"]
        return next(item["path"] for item in entries if item["source"] == target)

    file = site.root / "docs/shared/memo"
    file.write_text("original")
    local = DIR + "/memo"
    remote = source + "/docs/shared/memo"
    rejected(local, permissions="rw-", visibility="public")
    rejected(DIR, permissions="rw-", user=recipient)
    rejected(local, permissions="--x", user=recipient)
    entry = approved(owner, "share", path=local, user=recipient, permissions="rw-", expires_in=600)
    require("url" not in entry, "named writable grant became a public link")
    unavailable(site, INDEX + entry["share_id"])
    mount = shared_path(remote)
    require(guest.structured("stat " + remote)["mode"] == "0600", "incorrect write grant mode")
    fx.denied(deliver(other, remote, text="wrong subject"), "write from wrong subject")
    fx.denied(deliver(guest, remote + "-other", text="sibling"), "write outside grant")
    fx.denied(deliver(guest, mount, text="a", base64="YQ=="), "ambiguous write")
    fx.denied(guest.command("append " + json.dumps({"path": remote, "text": "no"})), "append")
    fx.denied(guest.command("exec " + remote + " {}"), "write implied execution")
    require(file.read_text() == "original", "a denied operation changed the source")
    result = deliver(guest, remote, text="first · 你好")
    require(result.get("structuredContent", {}).get("status") == "written"
            and file.read_text() == "first · 你好", "text replacement failed")
    require(guest.read(mount) == file.read_text(), "read after replacement failed")
    payload = bytes(range(256)) * 1024
    result = deliver(guest, mount, base64=base64.b64encode(payload).decode())
    require(result.get("structuredContent", {}).get("bytes_written") == len(payload)
            and file.read_bytes() == payload, "binary replacement failed")
    fx.denied(deliver(guest, mount, base64=base64.b64encode(payload + b"x").decode()), "oversized write")
    file.chmod(0o700)
    fx.denied(deliver(guest, remote, text="no"), "file became executable")
    file.chmod(0o600)
    require(file.read_bytes() == payload, "denied replacement altered file")
    file.unlink()
    fx.denied(deliver(guest, remote, text="no"), "write recreated missing file")
    require(not file.exists(), "a write grant recreated a file")
    file.symlink_to(site.root / "docs/shared/report.txt")
    fx.denied(deliver(guest, remote, text="no"), "write followed a symbolic link")
    require((site.root / "docs/shared/report.txt").read_text() == fx.REPORT,
            "write changed linked source")
    file.unlink()
    file.write_text("restored")
    approved(owner, "access", kind="revoke", path=local, user=recipient)
    fx.denied(deliver(guest, remote, text="no"), "revoked write")
    require(file.read_text() == "restored", "revocation failed")
    checks.append("exact named writes through both paths, binary bound, no create or execute, revocation")

    tool = "/_users/alice-e2e/light/tool"
    remote = source + "/tool"
    rejected(tool, user=recipient, permissions="--x")
    rejected("/_users/alice-e2e/light/sh", user=recipient, permissions="--x")
    # Replace only the isolated fixture's executable name, leaving its other
    # hard links untouched. Neither helper accepts input from the remote user.
    binary = site.root / "fixture-cli"

    def install(name):
        replacement = site.root / "new-fixture-cli"
        replacement.write_bytes(Path("/bin", name).read_bytes())
        replacement.chmod(0o500)
        replacement.replace(binary)

    install("echo")
    nested = file.with_name("nested-program")
    nested.write_bytes(binary.read_bytes())
    nested.chmod(0o500)
    rejected(DIR + "/nested-program", user=recipient, permissions="--x")
    rejected("/_users/alice-e2e/light/tool-ro", user=recipient, permissions="--x")
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    rejected(tool, visibility="unlisted", permissions="--x", sha256=digest)
    rejected(tool, user=recipient, permissions="--x", sha256="0" * 64)
    action = fx.request_action(owner, "share", dict(path=tool, user=recipient, permissions="--x", expires_in=600))
    require(digest in site.web(action["url"], fx.OWNER)[2], "confirmation omitted program hash")
    fx.denied(guest.command("exec " + remote + " {}"), "execution before human approval")
    fx.approve(site, action, fx.OWNER)
    entry = owner.structured("action " + action["action_id"])
    unavailable(site, INDEX + entry["share_id"])
    mount = shared_path(remote)
    require(guest.structured("stat " + mount)["mode"] == "0100", "incorrect execution mode")
    fx.denied(guest.command("read " + mount), "reading an execution-only mount")
    fx.denied(deliver(guest, remote, text="no"), "replacing an execution-only mount")
    fx.denied(other.command("exec " + remote + " {}"), "execution from wrong subject")
    for args in ({"args": ["unexpected"]}, {"stdin": "input"}, {"env": {}}):
        fx.denied(guest.command("exec " + remote + " " + json.dumps(args)), "remote command input")
    for target in (remote, mount):
        result = guest.structured("exec " + target + " {}")
        require(result.get("exitCode") == 0 and result["stdout"] == "\n", "approved command failed")
    install("true")
    fx.denied(guest.command("exec " + remote + " {}"), "program replaced after approval")
    install("echo")
    approved(owner, "access", kind="revoke", path=tool, user=recipient)
    fx.denied(guest.command("exec " + remote + " {}"), "revoked command")
    checks.append("fixed named binary, explicit confirmation and hash, no remote input, replacement and revocation")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--meter", type=Path, required=True)
    args = parser.parse_args()
    binaries = {name: fx.binary(args.bin_dir / name, name) for name in ("ssmcp", "ssmcpd")}
    binaries["meter"] = fx.binary(args.meter, "meter")
    checks = []
    with tempfile.TemporaryDirectory(prefix="ssmcp-share-") as temp:
        root = Path(temp)
        processes = fx.Processes(root)
        try:
            source = fx.Site("source", root / "source", processes, binaries)
            target = fx.Site("target", root / "target", processes, binaries, issuer_path="/ssmcp")
            pair(source, target, binaries)
            with contextlib.ExitStack() as stack:
                owner = stack.enter_context(contextlib.closing(fx.Mcp(source, fx.OWNER)))
                guest = stack.enter_context(contextlib.closing(fx.Mcp(target, fx.GUEST)))
                other = stack.enter_context(contextlib.closing(fx.Mcp(target, fx.OWNER)))
                source.start_publishers(owner)
                browser(owner, checks)
                links(owner, binaries, checks)
                federation(owner, guest, other, checks)
                active_shares(owner, guest, other, checks)
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print(json.dumps({"result": "PASS", "network": "loopback only", "checks": checks}))


if __name__ == "__main__":
    main()
