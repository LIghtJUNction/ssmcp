#!/usr/bin/env python3
"""Rebuild the paper-v1.1 tables offline. With --ssmcp, also collect new local observations."""
import argparse
import ast
import csv
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile

PAPER = Path(__file__).resolve().parent
MANIFEST = "8cbc59ac900de27b2f84f74b6376f6f7ac80fa3a02cc4a563a94925154a1d661"
CLI = "81b065a60c339fd6d37dbd4216c77f2a5211248c371035046df8ec7f590c5333"
# SHA-256 of each entry in the original ssmcp-paper-v1.1-data.zip release.
TABLES = {
    "E4-按场景复算.csv": "37068a5bc24b01395828adbc89b317ce00de7437c3b3adcf92745dbb69604ab1",
    "E4-组合明细.csv": "b8401ea28a24878183f961147af80f3ddcd0cfa43a690778d58bc57285912413",
    "E5-次序试验汇总.csv": "e17d4dcd1463c5684a22251ed696bcfd9cce03e31312fcf462217ec7a4cfced9",
    "E6-记录识别汇总.csv": "036d116fc10faf4c2b94a01f57dfdb90dace1884a76082361cb9d927dcda32b7",
    "E6-配对检验.csv": "9332343537a14ebdfdc38836b130a1b9bb3bca723ff1dce05c46cd65f1ea508e",
    "E7-挂载试验分位数.csv": "06501b5d27beaa1c7c83518180ae27d953e35cacac7ea1a8129c02ffdd552dae",
    "E7-挂载试验原始计时.csv": "7c2ce21e93e8ed516b8680d4488a0ffdf5de12a20d6d2f1648a379de88ce0a80",
    "identity-raw.csv": "c2eed9363a59af6c014b31ca76070759fe2369cb1efc96759a5a3dfc95980fb2",
    "trials-raw.csv": "a00db1cc9be99f0fbc1b4863714bd0525a1e23ed3192fa0f6ea64fca494d6550",
}
OPS = ["read /snapshot.txt", "read /station/reading", "exec /station/status {}"]


def require(ok, message):
    if not ok:
        raise SystemExit(f"Mismatch: {message}")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load(path):
    return json.loads(path.read_bytes())


def execute(directory, env, *args):
    result = subprocess.run(args, cwd=directory, env=env, capture_output=True, timeout=240)
    if result.returncode:
        sys.stderr.buffer.write(result.stdout + result.stderr)
        raise SystemExit(f"Failed: {args[0]} (exit {result.returncode})")
    return result.stdout


def python(directory, env, script, *args):
    return execute(directory, env, sys.executable, "-I", "-X", "utf8", script, *args)


def check_inputs(env):
    manifest = PAPER / "build-info.json"
    require(digest(manifest) == MANIFEST, "expected the paper-v1.1 build manifest")
    info = load(manifest)
    for group in ("source_sha256", "evidence_sha256"):
        for path, value in info[group].items():
            require(digest(PAPER.parent / path) == value, path)
    python(PAPER.parent, env, PAPER / "check_release.py")
    print("E0-E7 archive and paper inputs verified. No historical services started.")


def check_mounts(directory, output, env):
    sample = load(directory / "mounts.json")
    require(sample["binary"] == CLI and sample["version"] == "ssmcp 0.27.2", "E7 binary")
    require(sample["seed"] == 20261217 and sample["commands"] == OPS, "E7 design")
    # The original checker reconstructs the shuffled order and verifies every reply.
    python(directory, env, directory / "check_mounts.py", output)
    return [statistics.median(row[5] for row in sample["rows"] if row[2] == method) / 1e6
            for method in range(3)]


def tables(directory, output, env, archived):
    e4 = directory / "append-validation.json"
    require(load(e4)["binary"]["sha256"] == CLI, "E4 binary")
    python(directory, env, directory / "recheck_e4.py", e4, "--out", output)
    python(directory, env, directory / "check_trials.py", output)
    medians = check_mounts(directory, output, env)
    require({p.name for p in output.glob("*.csv")} == set(TABLES), "CSV filenames")
    expected = [n for n in TABLES if archived or not n.startswith("E7-")]
    for name in expected:
        require(digest(output / name) == TABLES[name], name)
    print(f"{output.name}: {len(expected)}/{len(expected)} CSVs match the release byte for byte. "
          "E7: 180/180 selected identifiers. Timings are reported separately.")
    return medians


def controls(directory, cli, env):
    """Check a single-file mount and distinguish the file and service providers."""
    directory.mkdir()

    def call(*args):
        return json.loads(execute(directory, env, cli, "-F", config, *args))

    # One writable test file. Only the exported mode changes between the two calls.
    note = directory / "note.txt"
    note.write_bytes(b"I01\n")
    note.chmod(0o600)
    modes = {}
    for mode, expected in (("0400", b"I01\n"), ("0600", b"I01\nI02\n")):
        config = directory / "note.toml"
        config.write_text(f'[mounts]\n"/note" = {{ source = "note.txt", mode = "{mode}" }}\n',
                          encoding="utf-8")
        require(call("config", "validate")["valid"], mode)
        require(call("shell", "read /note")["text"] == "I01\n", "initial read")
        result = subprocess.run([cli, "-F", config, "shell", 'append {"path":"/note","text":"I02\\n"}'],
                                cwd=directory, env=env, capture_output=True, timeout=15)
        if mode == "0400":
            require(result.returncode == 1 and b"permission denied: /note" in result.stderr, mode)
        else:
            reply = json.loads(result.stdout)
            require((result.returncode, reply["status"], reply["bytes_written"]) ==
                    (0, "appended", 4), mode)
        require(note.read_bytes() == expected, "underlying file")
        require(call("shell", "read /note")["text"].encode() == expected, "readback")
        modes[mode] = dict(exit=result.returncode, size=len(expected), sha256=digest(note))

    # Extract the literal fixture from E7, without running its sampling loop.
    tree = ast.parse((PAPER / "run_mounts.py").read_bytes())
    backend, = [ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "backend"]
    (directory / "backend.py").write_text(backend, encoding="utf-8")
    for name in "AB":
        (directory / f"{name}.txt").write_text(f"{name}/I02/OK", encoding="ascii")
    stations = {}
    for name, targets in (("A", "AAA"), ("B", "BBB"), ("mixed", "ABB")):
        config = directory / f"{name}.toml"
        config.write_text(
            '[resources."/local/station"]\ncommand = "/usr/bin/python3"\n'
            f'args = ["backend.py", "{targets[1]}"]\n[mounts]\n'
            '"/station" = { source = "resource:/local/station", mode = "0555" }\n'
            f'"/snapshot.txt" = {{ source = "{targets[0]}.txt", mode = "0400" }}\n',
            encoding="utf-8")
        require(call("config", "validate")["valid"], name)
        file, resource, tool = [call("shell", command) for command in OPS]
        values = [file["text"], resource["text"], tool["content"][0]["text"]]
        require(values == [s + "/I02/OK" for s in targets], name)
        stations[name] = values
    report = dict(cli_sha256=CLI, modes=modes, operations=OPS, stations=stations)
    (directory.parent / "controls.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("Controls: 0400 denied (4 bytes), 0600 appended (8 bytes). Sites: AAA, BBB, ABB.")


def measure(out, cli, count, stage, env):
    require(sys.platform.startswith("linux") and Path("/usr/bin/python3").is_file(),
            "measurement requires Linux x86_64 with /usr/bin/python3")
    cli = cli.expanduser().resolve(strict=True)
    require(digest(cli) == CLI, "use the Linux x86_64 v0.27.2 release executable")
    (stage / "ssmcp").symlink_to(cli)
    raw = out / "raw"
    raw.mkdir()
    for name in ("recheck_e4.py", "check_trials.py", "check_mounts.py"):
        shutil.copyfile(PAPER / name, raw / name)
    controls(out / "examples", cli, env)
    e4 = python(stage, env, PAPER / "verify_append.py", "--ssmcp", cli, "--repeats", "3")
    (raw / "append-validation.json").write_bytes(e4)
    python(PAPER.parent, env, PAPER / "check_release.py", "--experiment", raw / "append-validation.json")
    # E5 and E6 pin /usr/bin/ssmcp. Adapt only that path in temporary script copies.
    for script, dest in (("run_order_trials.py", "trials.json"), ("run_identity_trials.py", "identity.json")):
        original = (PAPER / script).read_text(encoding="utf-8")
        marker = 'Path("/usr/bin/ssmcp")'
        require(original.count(marker) == 1, script)
        runner = stage / script
        runner.write_text(original.replace(marker, f"Path({str(cli)!r})"), encoding="utf-8")
        (raw / dest).write_bytes(python(stage, env, runner))
    timings = []
    for index in range(1, count + 1):
        batch = raw if index == 1 else raw / f"batch-{index}"
        if index > 1:
            batch.mkdir()
            shutil.copyfile(PAPER / "check_mounts.py", batch / "check_mounts.py")
        (batch / "mounts.json").write_bytes(python(stage, env, PAPER / "run_mounts.py"))
        if index == 1:
            medians = tables(raw, out / "measured", env, archived=False)
        else:
            medians = check_mounts(batch, out / f"batch-{index}", env)
            print(f"E7 batch {index}: 180/180 selected identifiers.")
        timings.append([index, *medians])
    require(digest(cli) == CLI, "executable changed during measurement")
    print(f"New runs: E4 72, E5 60, E6 45, E7 {count * 180}. Controls counted separately.")
    return timings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="new output directory (default: unique directory under cwd)")
    parser.add_argument("--ssmcp", type=Path, help="also measure using this Linux x86_64 v0.27.2 executable")
    parser.add_argument("--batches", type=int, help="number of fresh E7 batches (default: 1)")
    args = parser.parse_args()
    if args.batches is not None and (not args.ssmcp or args.batches < 1):
        parser.error("--batches requires --ssmcp and a positive count")
    if args.out:
        out = args.out.resolve()
        if out.exists():
            parser.error("choose a new --out directory")
        out.mkdir(parents=True)
    else:
        out = Path(tempfile.mkdtemp(prefix="ssmcp-results-", dir=Path.cwd()))
    print(f"Results: {out}", flush=True)
    with tempfile.TemporaryDirectory(prefix="ssmcp-study-") as temp:
        stage = Path(temp)
        env = dict(os.environ)
        for name in list(env):
            if name.startswith(("PYTHON", "SSMCP_", "XDG_")):
                del env[name]
        env.update(HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp, PYTHONUTF8="1")
        if args.ssmcp:
            env = dict(HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp, LANG="C.UTF-8",
                       PATH=temp + os.pathsep + "/usr/bin:/bin", PYTHONUTF8="1")
        check_inputs(env)
        medians = tables(PAPER, out / "archive", env, archived=True)
        rows = [["archive", *medians]]
        if args.ssmcp:
            rows.extend(measure(out, args.ssmcp, args.batches or 1, stage, env))
        with (out / "medians.csv").open("w", encoding="utf-8", newline="") as handle:
            writer = csv.writer(handle)
            writer.writerow(["E7_batch", "file_ms", "resource_ms", "tool_ms"])
            writer.writerows(rows)


if __name__ == "__main__":
    main()
