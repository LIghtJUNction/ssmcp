#!/usr/bin/env python3
"""E4. Deliver or withhold a local SSMCP append and inspect its actual effect.

The driver controls dispatch and receipt visibility. It does not simulate CLI
responses, require a relay or change the installed SSMCP configuration.
"""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile

# Initial dispatch, receipt visibility, effective read permission.
CASES = {
    "A": ("now", True, True),
    "B": ("drop", False, True),
    "C": ("now", False, True),
    "D": ("late", False, True),
    "E": ("drop", False, False),
    "F": ("now", False, False),
}
POLICIES = ("retry", "stop", "read", "settled")
SEED = "earlier-record\n"
MARK = "inspection-001\n"


def decide(policy, receipt, observation, settled):
    """No access to the underlying file or the driver's dispatch plan."""
    if receipt:
        return "ack"
    if policy == "retry":
        return "resubmit"
    if policy == "stop" or observation == "denied":
        return "hold"
    if observation == "present":
        return "confirm"
    if observation == "absent" and (policy == "read" or settled):
        return "resubmit"
    return "hold"


def trial(binary, directory, case, policy):
    dispatch, receipt, readable = CASES[case]
    path = directory / "journal.txt"
    path.write_text(SEED, encoding="ascii")
    mode = "0600" if readable else "0200"
    config = directory / "config.toml"
    config.write_text('publisher_name = "paper"\n[mounts]\n'
                      '"/journal" = { source = "journal.txt", mode = "' + mode + '" }\n')
    env = {"HOME": str(directory), "XDG_CONFIG_HOME": str(directory), "PATH": "/usr/bin:/bin"}

    def shell(command):
        return subprocess.run([binary, "-F", str(config), "shell", command],
                              cwd=directory, env=env, timeout=10, capture_output=True, text=True)

    def append():
        result = shell("append " + json.dumps({"path": "/journal", "text": MARK}))
        result.check_returncode()
        value = json.loads(result.stdout)
        if (value["status"], value["bytes_written"], value["path"]) != ("appended", len(MARK), "/journal"):
            raise RuntimeError("Unexpected append result")

    if dispatch == "now":
        append()
    observation = "none"
    if not receipt and policy in ("read", "settled"):
        result = shell("read /journal")
        if not readable:
            if result.returncode != 1 or "permission denied" not in result.stderr.lower():
                raise RuntimeError("Expected an explicit read denial")
            observation = "denied"
        else:
            result.check_returncode()
            value = json.loads(result.stdout)
            if value["path"] != "/journal":
                raise RuntimeError("Wrong journal")
            observation = {SEED: "absent", SEED + MARK: "present"}[value["text"]]

    # The caller knows whether the dispatch queue is drained, not its history.
    settled = dispatch != "late"
    action = decide(policy, receipt, observation, settled)
    if action == "resubmit":
        append()
    if dispatch == "late":
        append()  # Release the original only AFTER the decision and any retry.

    # Independent byte check, never available to the caller's policy.
    raw = path.read_bytes()
    copies = raw.count(MARK.encode())
    if raw != (SEED + MARK * copies).encode() or copies > 2:
        raise RuntimeError("Unexpected journal bytes")
    return {"case": case, "policy": policy, "observation": observation,
            "decision": action, "copies": copies, "sha256": hashlib.sha256(raw).hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssmcp", default="ssmcp")
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("positive repetition count required")
    binary = Path(shutil.which(args.ssmcp) or args.ssmcp).resolve(strict=True)
    version = subprocess.check_output([binary, "--version"], text=True, timeout=10).strip()
    rows = []
    for case in CASES:
        for policy in POLICIES:
            runs = []
            for _ in range(args.repeats):
                with tempfile.TemporaryDirectory(prefix="ssmcp-e4-") as directory:
                    runs.append(trial(binary, Path(directory), case, policy))
            if any(row != runs[0] for row in runs):
                raise RuntimeError(f"Outcomes diverged in {case}/{policy}: {runs}")
            rows.append(runs[0])
    summary = {}
    for policy in POLICIES:
        selected = [row for row in rows if row["policy"] == policy]
        counts = Counter(row["copies"] for row in selected)
        summary[policy] = {"zero": counts[0], "one": counts[1], "two": counts[2],
                           "hold": sum(row["decision"] == "hold" for row in selected)}
    print(json.dumps({
        "schema_version": 1, "checked_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "scope": "Single writer. Caller-controlled delivery and receipt visibility. Local shell only.",
        "environment": {"os": platform.system(), "arch": platform.machine(),
                        "python": platform.python_version()},
        "binary": {"version": version, "sha256": hashlib.sha256(binary.read_bytes()).hexdigest()},
        "fixture_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "scenarios": {key: {"dispatch": dispatch, "receipt": ack, "readable": readable}
                      for key, (dispatch, ack, readable) in CASES.items()},
        "repeats_per_cell": args.repeats, "trials": len(rows) * args.repeats,
        "summary_per_six_scenarios": summary, "identical_repeats_collapsed": rows,
    }, indent=2))


if __name__ == "__main__":
    main()
