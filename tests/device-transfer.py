#!/usr/bin/env python3
"""Copy files between real isolated publishers through receiver-owned jobs.

Uses the existing TLS and OAuth fixtures, loopback listeners, and synthetic
credentials. No running installation or external account is modified.
    python3 tests/device-transfer.py --bin-dir /path/to/debug [--meter /path/to/meter]
"""
import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import runpy
import signal
import ssl
import subprocess
import tempfile
import threading
import time

BASE = runpy.run_path(str(Path(__file__).with_name("file-transfer.py")))
FIXTURE = BASE["FIXTURE"]
LARGE_BYTES = BASE["LARGE_BYTES"]
STATES = {"preparing", "running", "paused", "cancelling", "complete", "failed", "cancelled"}
TERMINAL = {"complete", "failed", "cancelled"}


def result(meta, command):
    call = getattr(meta, "shell", None) or meta.command
    reply = call(command)
    encoded = json.dumps(reply)
    # The receiver must stream binary data itself, not put it into MCP results.
    assert len(encoded) < (65536 if command == "transfer list" else 8192), len(encoded)
    assert "gh-oauth1." not in encoded and "access_token" not in encoded, reply
    return reply


def structured(meta, command):
    reply = result(meta, command)
    assert not reply.get("isError"), reply
    assert isinstance(reply.get("structuredContent"), dict), reply
    return reply["structuredContent"]


def job(meta, command):
    info = structured(meta, command)
    assert isinstance(info.get("id"), str) and info["id"], info
    assert info.get("status") in STATES, info
    assert isinstance(info.get("source"), str), info
    assert isinstance(info.get("destination"), str), info
    assert isinstance(info.get("overwrite"), bool), info
    assert isinstance(info.get("offset"), int) and info["offset"] >= 0, info
    assert isinstance(info.get("transferred_bytes"), int) and info["transferred_bytes"] >= 0, info
    if info.get("size") is not None:
        assert 0 <= info["offset"] <= info["size"], info
    return info


def start(meta, source, destination, **fields):
    return job(meta, "transfer " + json.dumps(dict(source=source, destination=destination, **fields)))


def wait_job(meta, identity, expected="complete", seconds=30):
    deadline = time.monotonic() + seconds
    previous = 0
    while time.monotonic() < deadline:
        info = job(meta, "transfer status " + identity)
        assert info["id"] == identity and info["offset"] >= previous, info
        previous = info["offset"]
        if info["status"] in TERMINAL or info["status"] == "paused":
            assert info["status"] == expected, info
            return info
        time.sleep(0.03)
    raise AssertionError(("job did not settle", info))


def completed(meta, info, destination, payload):
    done = wait_job(meta, info["id"])
    assert done["size"] == done["offset"] == len(payload), done
    assert done["sha256"] == BASE["digest"](payload), done
    assert done["transferred_bytes"] == len(payload), done
    assert destination.stat().st_size == len(payload), destination
    assert BASE["digest"](destination.read_bytes()) == done["sha256"], destination
    return done


def denied(meta, source, destination, **fields):
    reply = result(meta, "transfer " + json.dumps(dict(source=source, destination=destination, **fields)))
    if not reply.get("isError"):
        failed = wait_job(meta, reply["structuredContent"]["id"], "failed")
        assert failed.get("error"), failed


def isolated(meta, identity):
    for operation in ("status", "resume", "cancel"):
        reply = result(meta, "transfer " + operation + " " + identity)
        assert reply.get("isError"), (operation, reply)
    listing = structured(meta, "transfer list")["transfers"]
    assert not any(entry["id"] == identity for entry in listing), listing


def lan_network(stack):
    # Require a fresh namespace so the fixture cannot modify host networking.
    child, _ = stack.enter_context(FIXTURE["running"](["unshare", "-n", "sleep", "180"], os.environ))
    for _ in range(100):
        if os.stat(f"/proc/{child.pid}/ns/net").st_ino != os.stat("/proc/self/ns/net").st_ino:
            break
        time.sleep(0.01)
    else:
        raise AssertionError("second network namespace unavailable")
    peer = ["nsenter", "-t", str(child.pid), "-n"]
    subprocess.run(peer + ["ip", "link", "set", "lo", "up"], check=True)
    for name, subnet in [("ctrl", "198.18.1"), ("lan", "192.168.75")]:
        subprocess.run(["ip", "link", "add", name + "0", "type", "veth", "peer",
                        "name", name + "1", "netns", str(child.pid)], check=True)
        for index, prefix in enumerate([[], peer]):
            dev = name + str(index)
            subprocess.run(prefix + ["ip", "address", "add", f"{subnet}.{index+1}/24", "dev", dev], check=True)
            subprocess.run(prefix + ["ip", "link", "set", dev, "up"], check=True)
    return peer


def verify_lan(meta, files, source, destination, payload, large):
    assert large["transport"] == "lan" and large["lan_bytes"] == len(payload), large
    for leg in large["wire"].values():
        assert leg["uncompressed_bytes"] < 4096, large
    assert "192.168.75" not in json.dumps(large)
    returned = completed(meta, start(meta, destination + "large.bin", source + "returned.bin"),
                         files["source"] / "returned.bin", payload)
    assert returned["transport"] == "lan" and returned["lan_bytes"] == len(payload), returned
    # Remove only the data link during a segment. Keep both control tunnels alive.
    subprocess.run(["tc", "qdisc", "add", "dev", "lan0", "root", "netem", "rate", "40mbit"], check=True)
    def tx():
        info = json.loads(subprocess.check_output(["ip", "-s", "-j", "link", "show", "lan0"]))
        return info[0]["stats64"]["tx"]["bytes"]
    before = tx()
    item = start(meta, source + "large.bin", destination + "mixed.bin")
    deadline = time.monotonic() + 12
    while tx() - before < 2 * 1024 * 1024:
        assert time.monotonic() < deadline, job(meta, "transfer status " + item["id"])
        time.sleep(0.01)
    subprocess.run(["ip", "link", "set", "lan0", "down"], check=True)
    mixed = completed(meta, item, files["destination"] / "mixed.bin", payload)
    assert mixed["transport"] == "mixed" and 0 < mixed["lan_bytes"] < len(payload), mixed
    for leg in mixed["wire"].values():
        assert len(payload) - mixed["lan_bytes"] <= leg["uncompressed_bytes"] < len(payload), mixed
    relay = completed(meta, start(meta, source + "large.bin", destination + "relay.bin"),
                      files["destination"] / "relay.bin", payload)
    assert relay["transport"] == "relay" and relay["lan_bytes"] == 0, relay
    print(json.dumps({"status":"passed", "transfers":[
        {key: info[key] for key in ("size","transport","lan_bytes","wire","sha256")}
        for info in (large, returned, mixed, relay)
    ]}, indent=2))


def preparation_provenance(client, daemon):
    repository = Path(__file__).resolve().parent.parent
    paths = ["src/tunnel/server/transfer.rs", "src/tunnel/server/transfer/jobs.rs",
             "tests/device-transfer.py"]
    source_commit = subprocess.check_output(
        ["git", "-C", str(repository), "rev-parse", "HEAD"], text=True).strip()
    source_patch = subprocess.check_output(
        ["git", "-C", str(repository), "diff", "--binary", "HEAD", "--", *paths])
    return {
        "source_commit": source_commit,
        "source_has_local_changes": bool(source_patch),
        "source_patch_sha256": BASE["digest"](source_patch),
        "checks_invocation": ["python3", "tests/device-transfer.py", "--bin-dir",
                              str(client.parent), "--preparation-only"],
        "binary_sha256": {binary.name: BASE["digest"](binary.read_bytes())
                          for binary in (client, daemon)},
        "external_artifact_location": "not applicable: local cloud fixture; no external artifact produced",
    }


def preparation_recovery(meta, client, root, stack, publishers, files,
                         publisher_envs, control, checks):
    source = "/_users/me/source/files/"
    destination = "/_users/me/destination/files/"
    payload = b"ordinary preparation recovery\n" * 256
    (files["source"] / "prepare.txt").write_bytes(payload)

    def offline():
        publishers["source"].terminate()
        publishers["source"].wait(timeout=10)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            names = {entry["name"] for entry in meta.structured("ls /_users/me")["entries"]}
            if "source" not in names:
                return
            time.sleep(0.03)
        raise AssertionError("source publisher did not disconnect")

    def online():
        publishers["source"], _ = stack.enter_context(FIXTURE["running"](
            [client, "-F", root / "source" / "publisher.toml", "--background", "fixture"],
            publisher_envs["source"]))
        FIXTURE["wait_for_publisher"](control, publishers["source"], "fixture-oauth:1",
                                      prefix="/mcp/_users/me/source")

    offline()
    try:
        item = start(meta, source + "prepare.txt", destination + "recovered.txt")
        paused = wait_job(meta, item["id"], "paused", seconds=20)
        assert paused["offset"] == 0 and paused["size"] is None, paused
        assert not (files["destination"] / "recovered.txt").exists()
    finally:
        online()
    resumed = job(meta, "transfer resume " + item["id"])
    assert resumed["id"] == item["id"]
    done = completed(meta, resumed, files["destination"] / "recovered.txt", payload)
    assert done["id"] == item["id"] and done["source"] == paused["source"]
    assert done["destination"] == paused["destination"]
    checks.append("temporary source outage during preparation pauses; same job resumes with exact bytes and SHA-256")

    # Cancellation of an offline preparation remains final after recovery.
    offline()
    try:
        item = start(meta, source + "prepare.txt", destination + "cancelled-preparation.txt")
        wait_job(meta, item["id"], "paused", seconds=20)
        job(meta, "transfer cancel " + item["id"])
        wait_job(meta, item["id"], "cancelled", seconds=20)
    finally:
        online()
    unchanged = job(meta, "transfer resume " + item["id"])
    assert unchanged["status"] == "cancelled" and unchanged["offset"] == 0, unchanged
    assert not (files["destination"] / "cancelled-preparation.txt").exists()
    checks.append("cancelled offline preparation cannot resume or publish after source recovery")

    (files["destination"] / "existing.txt").write_bytes(b"original destination")
    for origin, target in [
        (source + "missing.txt", destination + "missing-result.txt"),
        (source + "prepare.txt", "/_users/me/destination/readonly/blocked.txt"),
        (source + "prepare.txt", destination + "existing.txt"),
    ]:
        item = start(meta, origin, target)
        failed = wait_job(meta, item["id"], "failed")
        assert failed["error"], failed
        assert result(meta, "transfer resume " + item["id"]).get("isError")
    assert not (files["destination"] / "missing-result.txt").exists()
    assert not (root / "destination" / "readonly" / "blocked.txt").exists()
    assert (files["destination"] / "existing.txt").read_bytes() == b"original destination"
    checks.append("missing source, readonly destination and existing target stay terminal and preserve files")
    return {"job_id": done["id"], "size": done["size"], "offset": done["offset"],
            "sha256": done["sha256"], "transferred_bytes": done["transferred_bytes"]}


def verify(client, daemon, root, *, lan=False, preparation_only=False):
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "ec",
        "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1",
        "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:198.18.1.1",
        "-addext", "basicConstraints=critical,CA:FALSE",
        "-keyout", key, "-out", cert,
    ], check=True, capture_output=True)
    if lan:
        links = json.loads(subprocess.check_output(["ip", "-j", "link"]))
        if [link["ifname"] for link in links] != ["lo"]:
            raise RuntimeError("LAN tests require an isolated network namespace")
        subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    port, = FIXTURE["reserve_ports"](1)
    host = "198.18.1.1" if lan else "localhost"
    origin = f"https://{host}:{port}"
    tls = ssl.create_default_context(cafile=cert)
    secret = "device-transfer-loopback-key-" + os.urandom(16).hex()
    environment = BASE["isolated_environment"](root)
    server = root / "server.toml"
    server.write_text(f'''[server]
listen = "{'0.0.0.0' if lan else '127.0.0.1'}:{port}"
cert = {json.dumps(str(cert))}
key = {json.dumps(str(key))}
token_key_env = "SSMCP_TOKEN_KEY"
public_url = {json.dumps(origin)}
''')

    def control():
        connection = http.client.HTTPSConnection(host, port, timeout=15, context=tls)
        return FIXTURE["oauth_fixture_connection"](connection, secret, origin)

    checks = []
    with contextlib.ExitStack() as stack:
        peer = lan_network(stack) if lan else []
        receiver, _ = stack.enter_context(FIXTURE["running"](
            [daemon, "-F", server], dict(environment, SSMCP_TOKEN_KEY=secret)))
        FIXTURE["wait_for_listener"](receiver, port)
        publishers, files, publisher_envs = {}, {}, {}
        for device in ("source", "destination"):
            directory = root / device
            directory.mkdir(mode=0o700)
            env = BASE["isolated_environment"](directory)
            FIXTURE["seed_publisher"](Path(env["XDG_STATE_HOME"]), secret, "1", origin, "github-1", cert)
            files[device] = directory / "files"
            files[device].mkdir()
            readonly = directory / "readonly"
            readonly.mkdir()
            (readonly / "note.txt").write_bytes(b"readonly source\x00\xff\n")
            (directory / "outside.txt").write_bytes(b"outside mount must remain private\n")
            if os.name != "nt":
                (files[device] / "escape").symlink_to(directory / "outside.txt")
                (files[device] / "escape-dir").symlink_to(directory, target_is_directory=True)
            config = directory / "publisher.toml"
            config.write_text(f'''publisher_name = {json.dumps(device)}
[mounts]
"/files" = {json.dumps(str(files[device]))}
"/readonly" = {{ source = {json.dumps(str(readonly))}, mode = "0555" }}
[hosts."github-1@{host}"]
alias = "fixture"
server_port = {port}
ca_file = {json.dumps(str(cert))}
''')
            wrapper = peer if device == "destination" else []
            publisher_envs[device] = env
            publishers[device], _ = stack.enter_context(FIXTURE["running"](
                wrapper + [client, "-F", config, "--background", "fixture"], env))
            FIXTURE["wait_for_publisher"](control, publishers[device], "fixture-oauth:1",
                                          prefix="/mcp/_users/me/" + device)
        meta = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")))
        names = {entry["name"] for entry in meta.structured("ls /_users/me")["entries"]}
        assert {"source", "destination"}.issubset(names), names
        source, destination = "/_users/me/source/files/", "/_users/me/destination/files/"
        if preparation_only:
            evidence = preparation_recovery(meta, client, root, stack, publishers, files,
                                            publisher_envs, control, checks)
            print(json.dumps({"status": "passed", "checks": checks, "recovery": evidence,
                              "scope": "Loopback TLS; normal temporary publisher outage; synthetic files",
                              "provenance": preparation_provenance(client, daemon)}, indent=2))
            return
        payload = bytes(range(256)) * (LARGE_BYTES // 256)
        (files["source"] / "large.bin").write_bytes(payload)
        large = completed(meta, job(meta, "transfer " + source + "large.bin " + destination + "large.bin"),
                          files["destination"] / "large.bin", payload)
        assert large["stream_sha256"] and large["expires_in"] > 900, large
        if lan:
            return verify_lan(meta, files, source, destination, payload, large)
        for leg in ("source", "destination"):
            counters = large["wire"][leg]
            assert counters["compressed_blocks"] > 0, counters
            assert 0 < counters["payload_bytes"] < counters["uncompressed_bytes"], counters
            assert counters["uncompressed_bytes"] >= len(payload), counters
        checks.append("negotiated single-pass transfer records both compressed wire directions")
        completed(meta, start(meta, destination + "large.bin", source + "returned.bin"),
                  files["source"] / "returned.bin", payload)
        checks.append("17 MiB binary including NUL copied both ways through two real isolated publishers; size and SHA-256 match")

        if os.name != "nt":
            # Leave time to interrupt after one committed segment even on fast
            # loopback hosts with inline fast-path completion waiting. Use
            # incompressible bytes and launch start() concurrently so polling
            # observes mid-transfer progress before INLINE_WAIT settles.
            # SIGSTOP retains this publisher's ticket registry and control
            # session; only its in-flight data connection times out.
            resume_payload = os.urandom(64 * 1024 * 1024)
            (files["source"] / "resume.bin").write_bytes(resume_payload)
            target_path = destination + "resumed.bin"
            started, start_err = {}, []

            def run_start():
                try:
                    with contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")) as starter_meta:
                        started["item"] = start(starter_meta, source + "resume.bin", target_path)
                except BaseException as exc:
                    start_err.append(exc)

            starter = threading.Thread(target=run_start, daemon=True)
            starter.start()
            progress = None
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                if start_err:
                    raise start_err[0]
                matches = [
                    entry for entry in result(meta, "transfer list")["structuredContent"]["transfers"]
                    if entry.get("destination") == target_path
                ]
                if matches:
                    progress = matches[0]
                    assert progress["status"] not in TERMINAL, ("copy finished before interruption", progress)
                    if progress["status"] == "running" and 0 < progress["offset"] < len(resume_payload):
                        break
                time.sleep(0.005)
            else:
                raise AssertionError(("copy did not expose committed progress", progress))
            item_id = progress["id"]
            publishers["source"].send_signal(signal.SIGSTOP)
            try:
                paused = wait_job(meta, item_id, "paused", seconds=45)
                assert progress["offset"] <= paused["offset"] < len(resume_payload), paused
                assert not (files["destination"] / "resumed.bin").exists()
            finally:
                publishers["source"].send_signal(signal.SIGCONT)
            starter.join(timeout=15)
            assert not starter.is_alive(), "concurrent transfer start did not return"
            if start_err:
                raise start_err[0]
            assert paused["retry_in_ms"] is not None, paused
            # No resume command. Let the relay recheck the destination and
            # continue from the accepted offset after the publisher recovers.
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                resumed = job(meta, "transfer status " + item_id)
                if resumed["status"] in TERMINAL:
                    break
                time.sleep(0.05)
            assert resumed["status"] == "complete" and 1 <= resumed["retry_count"] <= 6, resumed
            assert resumed["size"] == resumed["offset"] == len(resume_payload), resumed
            assert resumed["sha256"] == BASE["digest"](resume_payload), resumed
            assert resumed["transferred_bytes"] >= len(resume_payload), resumed
            assert (files["destination"] / "resumed.bin").read_bytes() == resume_payload
            checks.append("real publisher interruption pauses after committed bytes; automatic retry finishes with exact content and no duplicated committed bytes")

        (files["source"] / "empty.bin").write_bytes(b"")
        completed(meta, start(meta, source + "empty.bin", destination + "empty.bin"),
                  files["destination"] / "empty.bin", b"")
        small = b"small binary\x00\xff\n"
        unicode_name = "猫猫 视频 one.bin"
        (files["source"] / unicode_name).write_bytes(small)
        completed(meta, start(meta, source + unicode_name, destination + unicode_name),
                  files["destination"] / unicode_name, small)
        checks.append("zero-byte commit and JSON paths containing Unicode and spaces")

        target = files["destination"] / "existing.bin"
        target.write_bytes(b"original destination\n")
        denied(meta, source + "empty.bin", destination + "existing.bin")
        assert target.read_bytes() == b"original destination\n"
        completed(meta, start(meta, source + unicode_name, destination + "existing.bin", overwrite=True), target, small)
        same = result(meta, "transfer " + json.dumps(dict(source=source + "large.bin",
                                                         destination=source + "large.bin", overwrite=True)))
        assert same.get("isError"), same
        assert (files["source"] / "large.bin").read_bytes() == payload
        checks.append("existing target protected by default; explicit overwrite succeeds; identical source and destination rejected")

        for operation in ("resume", "cancel"):
            reply = result(meta, "transfer " + operation + " " + large["id"])
            if not reply.get("isError"):
                assert reply["structuredContent"]["status"] == "complete", reply
            again = job(meta, "transfer status " + large["id"])
            assert again["status"] == "complete" and again["offset"] == LARGE_BYTES, again
            assert again["transferred_bytes"] == LARGE_BYTES, again
            assert (files["destination"] / "large.bin").read_bytes() == payload
        checks.append("resume/cancel of completed job neither retransmits nor deletes the published destination")

        for token in ("fixture-oauth:2", BASE["oauth"](secret, "1", origin + "/mcp", int(time.time()) + 500)):
            foreign = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, token)))
            isolated(foreign, large["id"])
        other = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:2")))
        # In standalone mode these names are unavailable in the caller's
        # namespace. The receiver must not distinguish an offline own device
        # from an identical name published exclusively by another account.
        scoped = start(other, source + "large.bin", destination + "foreign.bin")
        for attempt in range(2):
            unavailable = wait_job(other, scoped["id"], "paused")
            assert unavailable["offset"] == unavailable["transferred_bytes"] == 0, unavailable
            assert unavailable["size"] is None and unavailable["retry_in_ms"] is None, unavailable
            assert unavailable["error"] == "download preparation: Device is offline or unavailable", unavailable
            assert not (files["destination"] / "foreign.bin").exists()
            if attempt == 0:
                job(other, "transfer resume " + scoped["id"])
        job(other, "transfer cancel " + scoped["id"])
        wait_job(other, scoped["id"], "cancelled")
        isolated(meta, scoped["id"])
        checks.append("foreign device names remain unavailable with zero bytes before and after resume; jobs and receipts remain account- and credential-scoped")

        readonly_data = (root / "source" / "readonly" / "note.txt").read_bytes()
        completed(meta, start(meta, "/_users/me/source/readonly/note.txt", destination + "from-readonly.bin"),
                  files["destination"] / "from-readonly.bin", readonly_data)
        denied(meta, source + "empty.bin", "/_users/me/destination/readonly/blocked.bin")
        assert not (root / "destination" / "readonly" / "blocked.bin").exists()
        for invalid in ("relative.bin", source + "../outside.txt", "/_users/github-1/~source/files/large.bin"):
            denied(meta, invalid, destination + "blocked.bin")
        for invalid in ("relative.bin", destination + "../outside.txt", "/_users/github-2/~destination/files/blocked.bin"):
            denied(meta, source + "empty.bin", invalid)
        if os.name != "nt":
            denied(meta, source + "escape", destination + "blocked.bin")
            denied(meta, source + "empty.bin", destination + "escape", overwrite=True)
            denied(meta, source + "empty.bin", destination + "escape-dir/new.bin")
        assert not (files["destination"] / "blocked.bin").exists()
        assert (root / "destination" / "outside.txt").read_bytes() == b"outside mount must remain private\n"
        assert not (root / "destination" / "new.bin").exists()
        checks.append("readonly source can be read; readonly destination, relative/traversal/user routes and symlinks cannot be written")

        # Deliberately discard the start receipt and delete its MCP session.
        # The new session must recover the receiver-owned job from its paths.
        lost = FIXTURE["Meta"](control, "fixture-oauth:1")
        result(lost, "transfer " + source + "large.bin " + destination + "lost-receipt.bin")
        lost.close()
        recovered = stack.enter_context(contextlib.closing(FIXTURE["Meta"](control, "fixture-oauth:1")))
        matches = [entry for entry in structured(recovered, "transfer list")["transfers"]
                   if entry["source"] == source + "large.bin" and entry["destination"] == destination + "lost-receipt.bin"]
        assert len(matches) == 1, matches
        completed(recovered, matches[0], files["destination"] / "lost-receipt.bin", payload)
        checks.append("discarded start receipt and closed MCP session recovered by transfer list in a new session")

        if os.name != "nt":
            # Pause only this fixture's process. This makes cancellation before
            # publication repeatable without racing a fast loopback copy.
            target = files["destination"] / "cancel-existing.bin"
            target.write_bytes(b"preserve existing target\n")
            publishers["destination"].send_signal(signal.SIGSTOP)
            try:
                item = start(meta, source + "large.bin", destination + target.name, overwrite=True)
                before = job(meta, "transfer status " + item["id"])
                assert before["status"] not in TERMINAL, before
                cancelling = job(meta, "transfer cancel " + item["id"])
                assert cancelling["status"] in ("cancelling", "cancelled"), cancelling
            finally:
                publishers["destination"].send_signal(signal.SIGCONT)
            wait_job(meta, item["id"], "cancelled")
            assert target.read_bytes() == b"preserve existing target\n"
            checks.append("cancelling a stalled publisher job preserves an existing overwrite target")

    print(json.dumps({"status": "passed", "checks": checks,
                      "scope": "Real loopback TLS, receiver and two isolated publishers; metadata-only MCP results"}, indent=2))


def verify_access(client, daemon, meter, root):
    wag = runpy.run_path(str(Path(__file__).with_name("wag-e2e.py")))
    access = wag["fx"]
    binaries = {"ssmcp": client, "ssmcpd": daemon, "meter": meter}
    root.mkdir(mode=0o700)
    processes = access.Processes(root)
    checks = []
    try:
        site = access.Site("device-transfer-access", root / "site", processes, binaries)
        provider = wag["Provider"](site)
        config = site.root / "meter.toml"
        access.private_text(config, "wag_file = " + json.dumps(str(provider.config)) + "\n" + config.read_text())
        wag["restart_meter"](site, binaries)
        with contextlib.ExitStack() as stack:
            owner = stack.enter_context(contextlib.closing(access.Mcp(site, access.OWNER)))
            site.start_publishers(owner)
            source = "/_users/me/light/docs/shared/report.txt"
            destination = "/_users/me/light/docs/transfers/agent-copy.txt"
            (site.root / "docs" / "transfers").mkdir()
            target = site.root / "docs" / "transfers" / "agent-copy.txt"
            token, _ = provider.token("agent/source-only")
            source_only = stack.enter_context(contextlib.closing(access.Mcp(site, access.OWNER, token=token)))
            assert source_only.read(source) == access.REPORT
            denied(source_only, source, destination)
            assert not target.exists()
            checks.append("WAG source read permission does not authorize destination create")

            # Creation is authorized against the parent directory. Grant only
            # this fixture's dedicated destination, not the source directory.
            permission = '''[[providers.permissions]]
device = "light"
path = "/docs/transfers"
operations = ["create", "write", "inspect", "traverse"]
'''
            policy = provider.config.read_text()
            marker = 'operations = ["read", "list", "inspect", "traverse"]\n'
            assert policy.count(marker) == 2
            access.private_text(provider.config, policy.replace(marker, marker + permission))
            first_token, _ = provider.token("agent/first")
            second_token, _ = provider.token("agent/second")
            first = stack.enter_context(contextlib.closing(access.Mcp(site, access.OWNER, token=first_token)))
            second = stack.enter_context(contextlib.closing(access.Mcp(site, access.OWNER, token=second_token)))
            done = completed(first, start(first, source, destination), target, access.REPORT.encode())
            isolated(second, done["id"])
            isolated(owner, done["id"])
            checks.append("explicit source and destination WAG grants permit copy; another workload and owner bearer cannot control that job")

            access.configure(owner, "/_users/me/light/docs", mode="0500")
            denied(owner, source, "/_users/me/light/docs/shared/parent-blocked.txt")
            assert not (site.root / "docs" / "shared" / "parent-blocked.txt").exists()
            denied(first, source, destination, overwrite=True)
            assert target.read_text() == access.REPORT
            checks.append("receiver parent readonly policy prevents create and overwrite even with WAG path permissions")
    except Exception:
        processes.diagnostics()
        raise
    finally:
        processes.close()
    print(json.dumps({"status": "passed", "checks": checks,
                      "scope": "Real isolated Meter, receiver and publishers with synthetic WAG credentials"}, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--lan", action="store_true", help="exercise LAN and failover inside isolated Linux network namespaces")
    parser.add_argument("--preparation-only", action="store_true",
                        help="only exercise preparation outage recovery, cancellation and permanent errors")
    parser.add_argument("--meter", type=Path, help="also check real isolated WAG and parent-directory permissions")
    args = parser.parse_args()
    if args.lan and args.preparation_only:
        parser.error("--lan and --preparation-only select different test scenarios")
    if args.lan and os.environ.get("SSMCP_LAN_TEST_PID") != str(os.getpid()):
        import sys
        os.environ["SSMCP_LAN_TEST_PID"] = str(os.getpid())
        os.execvp("unshare", ["unshare", "--user", "--map-root-user", "--net", sys.executable, *sys.argv])
    directory = args.bin_dir.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="device-transfer-", dir=scratch) as name:
        root = Path(name).resolve()
        verify(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix),
               root, lan=args.lan, preparation_only=args.preparation_only)
        if args.meter:
            verify_access(directory / ("ssmcp" + suffix), directory / ("ssmcpd" + suffix),
                          args.meter.resolve(), root / "meter-access")


if __name__ == "__main__":
    main()
