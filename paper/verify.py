#!/usr/bin/env python3
"""Reproduce historical E0 checks in the pinned Linux source checkout."""
import argparse
import fcntl
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import subprocess
import time
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[1]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target")
    parser.add_argument("--output", type=Path, default=ROOT / ".ssmcp/tmp/paper-validation/e0-rerun.json")
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    if args.output.resolve() == (ROOT / "paper/validation.json").resolve():
        parser.error("Keep the archived E0 record intact. Choose a separate output file.")
    child_env = dict(os.environ)
    child_env.pop("SSMCP_ENV_LOADED", None)
    target = args.target_dir.resolve()
    target.mkdir(parents=True, exist_ok=True)
    logs = ROOT / ".ssmcp/tmp/paper-validation"
    logs.mkdir(parents=True, exist_ok=True)
    def capture(command):
        return subprocess.check_output(command, cwd=ROOT, text=True).strip()
    source_commit = capture(["git", "rev-parse", "HEAD"])
    if source_commit != "a741509c5d371fca9d7c060c79448a9d773a8662":
        parser.error("E0 requires source a741509. See paper/README.md for reproduction steps.")
    source_tree = capture(["git", "rev-parse", "HEAD:src"])
    capture(["git", "diff", "HEAD", "--exit-code", "--", "src", "Cargo.toml", "Cargo.lock", "tests"])
    environment = {
        "os": platform.system(),
        "architecture": platform.machine(),
        "python": platform.python_version(),
        "rustc": capture(["rustc", "--version"]),
        "cargo": capture(["cargo", "--version"]),
        "openssl": capture(["openssl", "version"]),
        "profile": "debug",
        "removed_environment_markers": ["SSMCP_ENV_LOADED"],
    }
    report = {
        "schema_version": 1,
        "checked_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "source_commit": source_commit,
        "source_tree": source_tree,
        "cargo_lock_sha256": hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest(),
        "environment": environment,
        "scope": "Linux local fixtures; external Meter/OAuth provider integration and production deployments are not exercised.",
        "checks": [],
    }
    cargo_options = ["--locked", "--target-dir", str(target)]
    if args.offline:
        cargo_options.append("--offline")
    commands = [
        ("rust-tests", ["cargo", "test", *cargo_options]),
        ("build-binaries", ["cargo", "build", "--bins", *cargo_options]),
    ]
    for name in ["portable-smoke", "server-trust", "lan-tunnel", "https-tunnel"]:
        commands.append((name, ["python3", "tests/" + name + ".py", "--bin-dir", str(target / "debug")]))
    with (target / ".project-z-cargo-owner.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        for name, command in commands:
            started = time.perf_counter()
            logfile = logs / (name + ".log")
            print("RUN " + name, flush=True)
            with logfile.open("w") as output:
                process = subprocess.run(command, cwd=ROOT, env=child_env, stdout=output, stderr=subprocess.STDOUT)
            elapsed = round(time.perf_counter() - started, 3)
            text = logfile.read_text(errors="replace")
            summaries = [
                line for line in text.splitlines()
                if line.startswith(("test result:", "PASS ", "Verified "))
                or ('"status": "passed"' in line and line.startswith("{"))
            ]
            display = [argument.replace(str(target), "<target>") for argument in command]
            row = {
                "name": name, "command": display, "exit_code": process.returncode,
                "elapsed_seconds": elapsed, "summary": summaries,
            }
            if name == "rust-tests":
                row["test_batches"] = [
                    {"passed": int(a), "failed": int(b), "ignored": int(c)}
                    for a, b, c in re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", text)
                ]
            report["checks"].append(row)
            report["status"] = "failed" if process.returncode else "in_progress"
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
            print(json.dumps(row, ensure_ascii=False), flush=True)
            if process.returncode:
                raise SystemExit("Check failed: " + name + "; inspect its private temporary log.")
        if capture(["git", "rev-parse", "HEAD:src"]) != source_tree:
            raise SystemExit("Source changed during validation.")
        capture(["git", "diff", "HEAD", "--exit-code", "--", "src", "Cargo.toml", "Cargo.lock", "tests"])
        report["binary_sha256"] = {
            name: hashlib.sha256((target / "debug" / name).read_bytes()).hexdigest()
            for name in ("ssmcp", "ssmcpd")
        }
        report["status"] = "passed"
        args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print("All paper validation checks passed.", flush=True)

if __name__ == "__main__":
    main()
