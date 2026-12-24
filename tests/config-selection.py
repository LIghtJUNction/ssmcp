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
                        stale_rejected = process.returncode != 0
                        if stale_rejected:
                            assert "changed" in stderr and not stdout, (action, stdout, stderr)
                            assert config.read_text() == original, "stale edit changed main config"
                        assert fragment.read_text() == "# revision two\n", "stale edit changed drop-in"
                    finally:
                        if process.poll() is None:
                            process.terminate()
                            process.wait(timeout=3)
            if stale_rejected:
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
