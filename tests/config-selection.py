"""Offline CLI regression: explicit configuration files must exist.

Run: python3 tests/config-selection.py target/debug/ssmcp
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


client = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory(prefix="ssmcp-config-selection-") as temporary:
    root = Path(temporary)
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / "xdg"))

    def run(*args):
        return subprocess.run(
            [client, *map(str, args)], cwd=root, env=env,
            capture_output=True, text=True, timeout=5,
        )

    missing = root / "missing.toml"
    for args in (("--check-config",), ("config", "validate"),
                 ("config", "list"), ("config", "get", "publisher_name")):
        result = run("-F", missing, *args)
        assert result.returncode == 1 and not result.stdout, result
        assert str(missing) in result.stderr, result

    # Missing implicit defaults retain their existing empty-config behavior.
    for args in (("--check-config",), ("config", "validate")):
        result = run(*args)
        assert result.returncode == 0 and not result.stderr, result
        if args == ("config", "validate"):
            assert json.loads(result.stdout)["valid"] is True, result

    # The shared snapshot reader also supports fragment-only configurations.
    # Exercise it via an isolated default path, never the real system path.
    default = root / "xdg/ssmcp/config.toml"
    default_fragments = default.with_suffix(".d")
    default_fragments.mkdir(parents=True)
    later = default_fragments / "20-name.toml"
    earlier = default_fragments / "10-host.toml"
    later.write_text('publisher_name = "fragment-only"\n')
    earlier.write_text('[hosts."alice@example.test"]\nalias = "dev"\n')
    result = run("config", "validate")
    assert result.returncode == 0 and not result.stderr, result
    assert json.loads(result.stdout) == {
        "valid": True, "sources": [str(default), str(earlier), str(later)],
    }, result
    result = run("config", "get", "publisher_name")
    assert result.returncode == 0 and json.loads(result.stdout) == "fragment-only", result
    assert not default.exists()

    main = root / "custom.toml"
    main.write_text("")
    fragments = root / "custom.d"
    fragments.mkdir()
    fragment = fragments / "10-name.toml"
    fragment.write_text('publisher_name = "fixture"\n')
    result = run("-F", main, "config", "validate")
    assert result.returncode == 0, result
    assert json.loads(result.stdout)["sources"] == [str(main), str(fragment)], result
    result = run("-F", main, "config", "get", "publisher_name")
    assert result.returncode == 0 and json.loads(result.stdout) == "fixture", result

    # The dedicated files-only template must work without sign-in or an existing
    # config. A user explicitly selecting it never overwrites the other file.
    example = Path(__file__).resolve().parents[1] / "examples/file-first.toml"
    selected = root / "onboarding"
    selected.mkdir()
    config = selected / "config.toml"
    config.write_bytes(example.read_bytes())
    original = config.read_bytes()
    shared = selected / "shared"
    shared.mkdir()
    note = shared / "note.txt"
    note.write_text("harmless synthetic text")
    if os.name != "nt":
        # The root directory mode is not recursive: select a natively read-only,
        # non-executable test file instead of relying on the mount to rewrite it.
        note.chmod(0o400)
    unrelated = main.read_bytes()
    assert run("-F", config, "--check-config").returncode == 0
    info = run("-F", config, "mount", "show", "/files")
    assert info.returncode == 0 and json.loads(info.stdout)["mode"] == "0500", info
    listing = run("-F", config, "shell", "ls /files")
    assert listing.returncode == 0 and "note.txt" in listing.stdout, listing
    if os.name != "nt":
        observed = run("-F", config, "shell", "stat /files/note.txt")
        assert observed.returncode == 0 and json.loads(observed.stdout)["mode"] == "0400", observed
    assert run("-F", config, "mount", "show", "/inbox").returncode != 0
    assert config.read_bytes() == original and main.read_bytes() == unrelated
    # Syntax validity does not claim the source or the account is ready.
    missing_source = selected / "broken.toml"
    missing_source.write_bytes(original.replace(b'source = "shared"', b'source = "missing"'))
    assert run("-F", missing_source, "--check-config").returncode == 0
    assert run("-F", missing_source, "shell", "ls /files").returncode != 0
    unsupported = selected / "unsupported.toml"
    unsupported.write_bytes(original.replace(b'mode = "0500"', b'mode = "0500", read_only = true'))
    assert run("-F", unsupported, "--check-config").returncode != 0

    # Leading-slash mount keys are rooted in the publisher, not the global
    # consumer namespace or the native filesystem. One shared configuration
    # can select explicit per-relay names without rewriting its mount keys.
    device = root / "device-relative.toml"
    device.write_text(
        'publisher_name = "phk110"\n'
        '[mounts]\n"/docs" = { source = "synthetic-readonly.txt", mode = "0444" }\n'
        '[hosts."alice@example.test"]\nalias = "local-device"\n'
        '[hosts."alice@other.example"]\nalias = "other-device"\npublisher_name = "other-phone"\n'
    )
    before_device = device.read_bytes()
    assert run("-F", device, "--check-config").returncode == 0
    for target, name in (("local-device", "phk110"), ("other-device", "other-phone")):
        result = run("-F", device, "config", "layout-check", target)
        assert result.returncode == 0 and not result.stderr, result
        receipt = json.loads(result.stdout)
        assert receipt["declared_mounts"] == [
            {"device_target": "/docs", "virtual_target": f"/mnt/{name}/docs"}
        ], receipt
        assert receipt["runtime_layout_enabled"] is False
        assert "synthetic-readonly.txt" not in result.stdout
        assert device.read_bytes() == before_device

    # The existing mount-specific editor checks canonical conflicts before
    # writing. The same target on distinct host scopes remains valid.
    scoped = root / "scoped-mounts.toml"
    scoped.write_text('publisher_name = "fixture"\n'
                      '[hosts."alice@example.test"]\nalias = "one"\n'
                      '[hosts."alice@other.example"]\nalias = "two"\n'
                      '[hosts."alice@example.test".mounts]\n'
                      '"/notes/" = { source = "", mode = "0500" }\n')
    before_scoped = scoped.read_bytes()
    for scope in ((), ("--host", "one")):
        result = run("-F", scoped, "mount", "add", "/notes", "", "--mode", "0500", *scope)
        assert result.returncode != 0 and "conflicting scope" in result.stderr, result
        assert scoped.read_bytes() == before_scoped
    result = run("-F", scoped, "mount", "add", "/notes", "", "--host", "two", "--mode", "0500")
    assert result.returncode == 0, result
    for scope in ("one", "two"):
        result = run("-F", scoped, "config", "layout-check", scope)
        assert result.returncode == 0 and json.loads(result.stdout)["declared_mounts"] == [
            {"device_target":"/notes", "virtual_target":"/mnt/fixture/notes"}], result

    # Prefix preview is declaration-only, bounded, non-mutating and revision-bound.
    prefix_config = root / "prefix-preview.toml"
    prefix_config.write_text(
        'publisher_name = "${HOSTNAME}"\n'
        '[mounts]\n"/notes" = "/not-present/private-source-marker"\n'
        '"/empty" = ""\n"/tool" = "resource:/tool"\n'
        '[resources."/tool"]\ntype = "streamable-http"\nurl = "http://127.0.0.1:9/mcp"\n'
        '[hosts."alice@example.test"]\nalias = "fixture"\n'
        '[hosts."alice@example.test".mounts]\n"/documents" = "not-present-dir"\n'
    )
    original = prefix_config.read_bytes()
    def prefix_plan(*args):
        return run("-F", prefix_config, "config", "layout-migrate", "fixture", "--dry-run", *args)
    previous = json.loads(prefix_plan().stdout)
    proposal = prefix_plan("--prefix", "/work")
    assert proposal.returncode == 0 and not proposal.stderr, proposal
    receipt = json.loads(proposal.stdout)
    assert receipt["declared_mounts"] == previous["declared_mounts"]
    assert receipt["publisher_identity"] == previous["publisher_identity"] == "symbolic"
    assert receipt["runtime_layout_enabled"] is False and receipt["migration"]["writes"] == 0
    assert receipt["publication_prefix"] == {
        "prefix":"/work", "status":"proposed_only", "mappings":[
            {"device_target":"/notes","proposed_display_path":"/work/notes"},
            {"device_target":"/documents","proposed_display_path":"/work/documents"},
        ], "non_native_or_root_skipped":2, "native_types_verified":False,
        "registered_identity_verified":False, "server_collision_check_pending":True,
    }, receipt
    assert "private-source-marker" not in proposal.stdout and "not-present-dir" not in proposal.stdout
    revision = receipt["migration"]["revision"]
    assert revision != previous["migration"]["revision"]
    assert prefix_plan("--prefix", "/work", "--expect", revision).returncode == 0
    same_target = run("-F", prefix_config, "config", "layout-migrate", "alice@example.test", "--dry-run", "--prefix", "/work", "--expect", revision)
    assert same_target.returncode == 0, same_target
    other_target = run("-F", prefix_config, "config", "layout-migrate", "bob@example.test", "--dry-run", "--prefix", "/work", "--expect", revision)
    assert other_target.returncode != 0 and not other_target.stdout, other_target
    assert prefix_plan("--prefix", "/other", "--expect", revision).returncode != 0
    assert prefix_plan("--expect", revision).returncode != 0
    assert prefix_plan("--prefix", "/work", "--prefix", "/other").returncode != 0
    for bad in ("/", "relative", "/work/", "/work//x", "/work/../x", "/_admin", "/_shared", "/home/alice", "/mnt/device", "/srv/groups", "/${HOSTNAME}", "/~name", "/" + "x" * 256):
        bad_result = prefix_plan("--prefix", bad)
        assert bad_result.returncode != 0 and not bad_result.stdout, bad_result
    assert run("-F", prefix_config, "config", "layout-check", "fixture", "--prefix", "/work").returncode != 0
    assert run("-F", prefix_config, "config", "layout-migrate", "fixture", "--prefix", "/work").returncode != 0
    assert prefix_config.read_bytes() == original
    assert not (root / "client-layout.toml").exists()
    assert json.loads(prefix_plan().stdout) == previous
    for conflicting in ('"/notes/" = "other"\n', '"/notes/sub" = "nested"\n'):
        prefix_config.write_bytes(original + conflicting.encode())
        rejected = prefix_plan("--prefix", "/work")
        assert rejected.returncode != 0 and not rejected.stdout, rejected
    prefix_config.write_bytes(original)

    # The virtual layout preview neither resolves identity nor opens resources.
    preview = root / "layout.toml"
    preview.write_text(
        'publisher_name = "${HOSTNAME}"\n'
        '[mounts]\n"/home" = "/private-source-marker"\n'
        '[hosts."alice@example.test"]\nalias = "fixture"\n'
        '[hosts."alice@example.test".mounts]\n'
        '"/etc" = "/other-source-marker"\n'
    )
    before = preview.read_bytes()
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 0 and not result.stderr, result
    receipt = json.loads(result.stdout)
    assert receipt == {
        "schema": 1,
        "layout_preference": "legacy",
        "publisher_identity": "symbolic",
        "runtime_layout_enabled": False,
        "declared_mounts": [
            {"device_target": "/home", "virtual_target": "/mnt/${HOSTNAME}/home"},
            {"device_target": "/etc", "virtual_target": "/mnt/${HOSTNAME}/etc"},
        ],
        "imports_not_expanded": 0,
    }, receipt
    assert all(marker not in result.stdout for marker in
               ("private-source-marker", "other-source-marker", "PRIVATE_ENV_MARKER"))
    sidecar = root / "client-layout.toml"
    assert not sidecar.exists()
    sidecar.write_text("schema=1\nlayout='fhs'\n")
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 0 and json.loads(result.stdout)["layout_preference"] == "fhs", result
    assert preview.read_bytes() == before
    assert sidecar.read_text() == "schema=1\nlayout='fhs'\n"
    sidecar.write_text("schema=3\nlayout='fhs'\n")
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 1 and not result.stdout, result
    assert "unsupported client layout schema" in result.stderr, result
    declaration = """schema=2
layout='fhs'
[[aliases]]
target='~/documents'
source='/mnt/${HOSTNAME}/home'
"""
    sidecar.write_text(declaration)
    result = run("-F", preview, "config", "layout-check", "fixture")
    receipt = json.loads(result.stdout)
    assert result.returncode == 0 and receipt["schema"] == 2
    assert receipt["personal_aliases"] == [{"target":"~/documents","device_target":"/home","status":"pending_owner_binding"}]
    assert receipt["alias_registry"] == "not_bound"
    plan = run("-F", preview, "config", "layout-migrate", "fixture", "--dry-run")
    assert plan.returncode == 0, plan
    migration = json.loads(plan.stdout)["migration"]
    assert migration["dry_run"] and migration["writes"] == 0 and migration["proposed_schema"] == 2
    assert run("-F", preview, "config", "layout-migrate", "fixture", "--dry-run", "--expect", migration["revision"]).returncode == 0
    assert run("-F", preview, "config", "layout-migrate", "fixture").returncode != 0
    # The same config snapshot cannot authorize a plan for a different account/relay.
    assert run("-F", preview, "config", "layout-migrate", "alice@example.test", "--dry-run", "--expect", migration["revision"]).returncode == 0
    different = run("-F", preview, "config", "layout-migrate", "bob@example.test", "--dry-run", "--expect", migration["revision"])
    assert different.returncode != 0 and "changed" in different.stderr and not different.stdout, different
    # CAS detects even changes to source snapshots or the sidecar; no writes.
    preview.write_bytes(before + b"\n# changed\n")
    result = run("-F", preview, "config", "layout-migrate", "fixture", "--dry-run", "--expect", migration["revision"])
    assert result.returncode != 0 and "changed" in result.stderr and not result.stdout
    preview.write_bytes(before)
    assert sidecar.read_text() == declaration
    for invalid in (
        declaration.replace("source='/mnt/${HOSTNAME}/home'", "source='/mnt/foreign/home'"),
        declaration.replace("source='/mnt/${HOSTNAME}/home'", "source='/mnt/${HOSTNAME}/missing'"),
        declaration.replace("target='~/documents'", "target='~/../documents'"),
        declaration + "[[aliases]]\ntarget='~/documents/sub'\nsource='/mnt/${HOSTNAME}/etc'\n",
    ):
        sidecar.write_text(invalid)
        result=run("-F",preview,"config","layout-check","fixture")
        assert result.returncode!=0 and not result.stdout, result
    assert preview.read_bytes()==before
    sidecar.write_text("#" * (16 * 1024 + 1))
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 1 and "16 KiB" in result.stderr, result
    if os.name != "nt":
        sidecar.unlink()
        sidecar.symlink_to(preview)
        result = run("-F", preview, "config", "layout-check", "fixture")
        assert result.returncode == 1 and not result.stdout, result
        sidecar.unlink()
        os.mkfifo(sidecar)
        result = run("-F", preview, "config", "layout-check", "fixture")
        assert result.returncode == 1 and not result.stdout, result
        sidecar.unlink()
    else:
        sidecar.unlink()
    sidecar.write_text("schema=1\nlayout='fhs'\n")
    preview.write_text(before.decode() + '"/home/" = "/collision-marker"\n')
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 1 and not result.stdout, result
    assert "duplicate canonical target" in result.stderr, result
    preview.write_text('unknown_secret_field = "PRIVATE_ENV_MARKER"\n')
    result = run("-F", preview, "config", "layout-check", "fixture")
    assert result.returncode == 1 and not result.stdout, result
    assert "PRIVATE_ENV_MARKER" not in result.stderr, result
    assert "invalid declared configuration" in result.stderr, result

# On Linux prove the actual CLI observes a complete revision after acquiring
# the same commit lock as ordinary local configuration tools.
if sys.platform.startswith("linux"):
    import fcntl
    import time

    with tempfile.TemporaryDirectory(prefix="ssmcp-config-commit-") as directory:
        root = Path(directory)
        env = dict(os.environ, HOME=directory, XDG_CONFIG_HOME=directory)
        config = root / "ssmcp/config.toml"
        config.parent.mkdir()
        dropins = config.with_suffix(".d")
        dropins.mkdir()
        fragment = dropins / "fixture.toml"
        original = '[mounts]\n"/local-test" = {mode = "0400"}\n'
        for action, fields in (
            ("mount", dict(previous="/local-test", path="/renamed-test", source="", mode="0400")),
            ("resource", dict(path="/local-fixture", transport="http", source="http://127.0.0.1:19777/mcp")),
            ("resource", dict(path="/local-fixture", transport="http", source="http://127.0.0.1:19777/mcp",
                              mount=dict(path="/local-fixture-view", mode="0400"))),
        ):
            config.write_text(original)
            fragment.write_text("# revision one\n")
            tree = subprocess.run(
                [client, "config", "tree"], env=env, text=True,
                capture_output=True, check=True, timeout=5,
            )
            revision = json.loads(tree.stdout)["revision"]
            with config.with_suffix(".toml.lock").open("a+") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                with subprocess.Popen(
                    [client, "config", action], env=env,
                    text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                ) as process:
                    try:
                        process.stdin.write(json.dumps(dict(revision=revision, **fields)) + "\n")
                        process.stdin.flush()
                        # Wait for the child's commit-lock boundary, not a timed guess.
                        deadline = time.monotonic() + 5
                        while time.monotonic() < deadline:
                            assert process.poll() is None, "config edit exited before commit lock"
                            wait = Path(f"/proc/{process.pid}/wchan").read_text().strip()
                            if "lock" in wait:
                                break
                            time.sleep(0.02)
                        else:
                            raise AssertionError("config edit did not reach the commit lock")
                        fragment.write_text("# revision two\n")
                        fcntl.flock(lock, fcntl.LOCK_UN)
                        stdout, stderr = process.communicate(timeout=5)
                        assert process.returncode != 0 and "changed" in stderr and not stdout, action
                        assert config.read_text() == original, "stale edit changed main config"
                        assert fragment.read_text() == "# revision two\n", "stale edit changed drop-in"
                    finally:
                        if process.poll() is None:
                            process.terminate()
                            process.wait(timeout=3)
            # A fresh complete revision can still be committed normally.
            tree = subprocess.run(
                [client, "config", "tree"], env=env, text=True,
                capture_output=True, check=True, timeout=5,
            )
            fresh_revision = json.loads(tree.stdout)["revision"]
            result = subprocess.run(
                [client, "config", action], env=env,
                input=json.dumps(dict(revision=fresh_revision, **fields)) + "\n",
                text=True, capture_output=True, timeout=5,
            )
            assert result.returncode == 0, result.stderr
            assert config.read_text() != original
            assert fragment.read_text() == "# revision two\n"
    print("PASS structured config commit CAS rejects changed drop-in under lock; fresh retry succeeds")

print("PASS explicit config selection, implicit default compatibility and read-only layout preview")
