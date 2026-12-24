#!/usr/bin/env python3
"""Feature-off default and explicit isolated TLS read-only FHS projection.

This fixture never enables production configuration or touches a user file.
"""
import argparse
import base64
import json
from pathlib import Path
import runpy
import tempfile
import time
from contextlib import ExitStack

f = runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))


def command(actor, op, path):
    return actor.command("layout read " + json.dumps(
        {"schema": 2, "view": "fhs", "op": op, "path": path}))


def structured(result):
    assert not result.get("isError"), result
    return result["structuredContent"]


def equivalent_listing(actor, display, canonical):
    old = actor.structured("ls " + canonical)
    new = structured(command(actor, "ls", display))
    assert new["path"] == display, new
    assert old["path"] == canonical, old
    assert old["kind"] == new["kind"] == "directory"
    assert old["mode"] == new["mode"]
    assert len(old["entries"]) == len(new["entries"])
    for old_entry, new_entry in zip(old["entries"], new["entries"]):
        old_name = old_entry["name"]
        if canonical.startswith("/_users/") and canonical.count("/") == 2:
            old_name = old_name.removeprefix("~")
        assert new_entry["name"] == old_name
        assert new_entry["path"] == display + "/" + old_name
        for field in ("mode", "kind", "size", "locked"):
            assert new_entry.get(field) == old_entry.get(field), (field, old_entry, new_entry)
    return new


def start_same_named_guest_publisher(site, guest):
    directory = site.root / "guest-light"
    directory.mkdir(mode=0o700)
    environment = f["isolated_environment"](directory / "environment")
    f["seed_publisher"](Path(environment["XDG_STATE_HOME"]),
        site.keys["ACCESS_TEST_RECEIVER"], f["GUEST"], site.origin,
        f["GUEST_NAME"], site.cert)
    docs = directory / "docs"
    docs.mkdir()
    (docs / "guest-only.txt").write_text("Synthetic guest resource\n")
    config = directory / "publisher.toml"
    f["private_text"](config, f'''publisher_name = "light"
[mounts]
"/docs" = {json.dumps(str(docs))}
[hosts."{f["GUEST_NAME"]}@localhost"]
alias = "fixture"
server_port = {site.tls_port}
ca_file = {json.dumps(str(site.cert))}
''')
    process = site.processes.start("guest-light",
        [site.publisher_binary, "-F", config, "fixture"], environment, directory)
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        assert process.poll() is None, "synthetic guest publisher exited"
        if "light" in {e["name"] for e in guest.structured("ls /_hosts")["entries"]}:
            return
        time.sleep(0.1)
    raise AssertionError("synthetic guest publisher did not register")


def run(binaries):
    with tempfile.TemporaryDirectory(prefix="ssmcp-layout-read-e2e-") as temp:
        root = Path(temp)
        processes = f["Processes"](root)
        try:
            for label, enable, file_read, system_meter, system_relay in (
                    ("disabled", False, True, False, False),
                    ("enabled", True, False, False, False),
                    ("meter-only", True, False, True, False),
                    ("conflict", True, True, True, True),
                    ("content-enabled", True, True, False, False)):
                site = f["Site"](label, root / label, processes, binaries,
                                 filesystem_layout_read=enable,
                                 filesystem_layout_file_read=file_read,
                                 system_meter=system_meter, system_relay=system_relay)
                with ExitStack() as stack:
                    owner = f["Mcp"](site, f["OWNER"])
                    guest = f["Mcp"](site, f["GUEST"])
                    stack.callback(owner.close)
                    stack.callback(guest.close)
                    site.start_publishers(owner)
                    before = owner.structured("pwd")
                    cap = owner.structured("layout")
                    assert cap["active"] == "legacy" and cap["supported"] == ["legacy"]
                    if not enable or system_relay:
                        assert "read_only_projection" not in cap
                        assert command(owner, "ls", "/mnt")["isError"]
                        assert owner.structured("ls /_hosts/light/docs")["kind"] == "directory"
                        if system_relay and system_meter:
                            assert owner.structured("ls /_users/public")["kind"] == "directory"
                        continue
                    assert cap["read_only_projection"]["operations"] == (
                        ["ls", "stat", "read"] if file_read else ["ls", "stat"]), cap
                    start_same_named_guest_publisher(site, guest)
                    own = equivalent_listing(owner, "/mnt", "/_hosts")
                    assert "light" in {e["name"] for e in own["entries"]}
                    owner_docs = equivalent_listing(owner, "/mnt/light/docs", "/_hosts/light/docs")
                    guest_docs = equivalent_listing(guest, "/mnt/light/docs", "/_hosts/light/docs")
                    assert "guest-only.txt" not in {e["name"] for e in owner_docs["entries"]}
                    assert {e["name"] for e in guest_docs["entries"]} == {"guest-only.txt"}
                    owner_name = f["OWNER_NAME"]
                    personal = structured(command(owner, "ls", "/home/" + owner_name))
                    assert personal["entries"] == [] and personal["path"] == "/home/" + owner_name
                    assert command(guest, "ls", "/home/" + owner_name)["isError"]
                    equivalent_listing(owner, "/home/" + owner_name + "/light/docs",
                                       "/_users/" + owner_name + "/~light/docs")
                    # Same privacy-filtered user catalog; no independently
                    # enumerated accounts and no visibility setting modified.
                    owner_users = structured(command(owner, "ls", "/home"))
                    guest_users = structured(command(guest, "ls", "/home"))
                    for actor, catalog in ((owner, owner_users), (guest, guest_users)):
                        legacy = actor.structured("ls /_users")
                        assert {e["name"] for e in catalog["entries"]} == {e["name"] for e in legacy["entries"] if e["name"] != "me"}
                    if system_meter and not system_relay:
                        # Meter alone must not negotiate system resources
                        # through a receiver that keeps its flag OFF.
                        for catalog in (owner_users, guest_users):
                            assert "public" not in {entry["name"] for entry in catalog["entries"]}
                        assert owner.command("ls /_users/public")["isError"]
                        assert command(owner, "ls", "/home/public")["isError"]
                    old = owner.structured("stat /_hosts/light/docs/shared/report.txt")
                    new = structured(command(owner, "stat", "/mnt/light/docs/shared/report.txt"))
                    assert new["path"] == "/mnt/light/docs/shared/report.txt"
                    assert {k: v for k, v in old.items() if k != "path"} == {k: v for k, v in new.items() if k != "path"}
                    denied_path = "/_users/" + owner_name + "/~light/docs"
                    assert guest.command("ls " + denied_path)["isError"]
                    assert command(guest, "ls", "/home/" + owner_name + "/light/docs")["isError"]
                    guest_name = f["GUEST_NAME"]
                    equivalent_listing(guest, "/home/" + guest_name + "/light/docs",
                                       "/_users/" + guest_name + "/~light/docs")
                    assert command(owner, "ls", "/home/" + guest_name + "/light/docs")["isError"]
                    # Independently gated bounded file bytes. This source is
                    # created in the disposable publisher fixture, never the host's data.
                    binary = site.root / "docs" / "shared" / "fixture.bin"
                    binary.write_bytes(bytes([0, 255, 128, 65, 66]))
                    def ranged(actor, path, offset=1, limit=2):
                        return actor.command("layout read " + json.dumps({
                            "schema":2,"view":"fhs","op":"read","path":path,
                            "encoding":"base64","offset":offset,"limit":limit}))
                    if file_read:
                        old = owner.structured("read " + json.dumps({
                            "path":"/_hosts/light/docs/shared/fixture.bin",
                            "encoding":"base64","offset":1,"limit":2}))
                        new = structured(ranged(owner, "/mnt/light/docs/shared/fixture.bin"))
                        assert new["base64"] == base64.b64encode(bytes([255,128])).decode()
                        assert new["path"] == "/mnt/light/docs/shared/fixture.bin"
                        assert {k:v for k,v in old.items() if k != "path"} == {k:v for k,v in new.items() if k != "path"}
                        own_home = structured(ranged(owner, "/home/" + owner_name + "/light/docs/shared/fixture.bin"))
                        assert own_home["base64"] == new["base64"]
                        assert ranged(guest, "/home/" + owner_name + "/light/docs/shared/fixture.bin")["isError"]
                        assert ranged(owner, "/mnt/light/docs/shared/fixture.bin", offset=6)["isError"]
                        assert ranged(owner, "/mnt/light/docs/shared/fixture.bin", limit=0)["isError"]
                        assert ranged(owner, "/mnt/light/docs/shared/fixture.bin", limit=262145)["isError"]
                        assert ranged(owner, "/mnt/light/docs")["isError"]
                        eof = structured(ranged(owner, "/mnt/light/docs/shared/fixture.bin", offset=5))
                        assert eof["base64"] == "" and eof["offset"] == eof["next_offset"] == 5 and eof["eof"] is True
                        # Normal explicit synthetic owner consent and revocation.
                        # Reuse the existing guest session throughout; new stat
                        # and read requests must observe the current grant.
                        canonical_file = "/_hosts/light/docs/shared/fixture.bin"
                        shared_file = "/home/" + owner_name + "/light/docs/shared/fixture.bin"
                        assert ranged(guest, shared_file)["isError"]
                        pending = f["grant"](owner, canonical_file, "r--")
                        assert ranged(guest, shared_file)["isError"]
                        f["approve"](site, pending, f["OWNER"])
                        assert structured(ranged(guest, shared_file))["base64"] == new["base64"]
                        assert not command(guest, "stat", shared_file).get("isError")
                        f["revoke"](owner, canonical_file)
                        assert ranged(guest, shared_file)["isError"]
                        assert command(guest, "stat", shared_file)["isError"]
                        assert structured(ranged(owner, "/mnt/light/docs/shared/fixture.bin"))["base64"] == new["base64"]
                    else:
                        assert ranged(owner, "/mnt/light/docs/shared/fixture.bin")["isError"]
                    # No public/admin/transfer/mutation fallback or FHS session.
                    for op,path in (("ls","/etc"),("stat","/_admin/manage"),("write","/mnt/light/docs"),
                                    ("read","/mnt/light/docs/shared/report.txt"),("ls","/proc"),("ls","/home/public")):
                        assert command(owner, op, path)["isError"]
                    assert owner.structured("pwd") == before
                    assert owner.command('layout {"schema":1,"view":"fhs"}')["isError"]
                    scoped = f["Mcp"](site, f["OWNER"], token=owner.token)
                    stack.callback(scoped.close)
                    scoped.structured("chroot /_hosts/light")
                    assert command(scoped, "ls", "/mnt")["isError"]
            print("PASS real TLS gated FHS ls/stat and bounded bytes: disabled, projection-only, Meter-only, incompatible flags, content-enabled; canonical ACL/privacy/session preserved")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for key in ("ssmcp", "ssmcpd", "meter"):
        p.add_argument("--" + key, required=True, type=Path)
    a = p.parse_args()
    run({key: getattr(a,key).resolve(strict=True) for key in ("ssmcp", "ssmcpd", "meter")})
