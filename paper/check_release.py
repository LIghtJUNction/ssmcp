#!/usr/bin/env python3
"""Check the paper, archived evidence and optional E4 reproduction without network access."""
import argparse
import subprocess
import sys
import tempfile
from collections import Counter
import hashlib
import json
from pathlib import Path
import re

PAPER = Path(__file__).resolve().parent
ROOT = PAPER.parent
POLICIES = ("retry", "stop", "read", "settled")


def require(condition, message):
    if not condition:
        raise SystemExit("Check failed: " + message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    return path.read_text(encoding="utf-8")


def verify_e4(evidence, text):
    rows = evidence["identical_repeats_collapsed"]
    matrix = {(row["case"], row["policy"]): row for row in rows}
    expected = {(case, policy) for case in "ABCDEF" for policy in POLICIES}
    require(set(matrix) == expected and len(rows) == 24, "E4 matrix")
    require(evidence["repeats_per_cell"] == 3 and evidence["trials"] == 72, "E4 repetitions")
    require(evidence["fixture_sha256"] == sha(PAPER / "verify_append.py"), "E4 program")
    require(evidence["binary"]["version"] == "ssmcp 0.27.2", "E4 software version")
    for case in "ABCDEF":
        cells = []
        for policy in POLICIES:
            row = matrix[case, policy]
            n = row["copies"]
            require(n in (0, 1, 2), "E4 copy count")
            data = b"earlier-record\n" + b"inspection-001\n" * n
            require(hashlib.sha256(data).hexdigest() == row["sha256"], "E4 journal digest")
            cells.append(str(n) + (r"\*" if row["decision"] == "hold" else ""))
        line = next(line for line in text.splitlines() if line.startswith(f"| {case} |"))
        require(line.split(" | ")[2:] == cells[:-1] + [cells[-1] + " |"], f"E4 row {case}")
    for i, policy in enumerate(POLICIES, 1):
        subset = [matrix[case, policy] for case in "ABCDEF"]
        counts = Counter(row["copies"] for row in subset)
        hold = sum(row["decision"] == "hold" for row in subset)
        summary = dict(zero=counts[0], one=counts[1], two=counts[2], hold=hold)
        require(evidence["summary_per_six_scenarios"][policy] == summary, "E4 summary " + policy)
        line = next(line for line in text.splitlines() if line.startswith(f"| P{i} "))
        held = [sum(row["decision"] == "hold" and row["copies"] == k
                    for row in subset) for k in (0, 1)]
        expected_counts = list(summary.values()) + held + [counts[1] - held[1]]
        require([int(x) for x in line.strip("|").split("|")[1:]] == expected_counts,
                "E4 cross tabulation " + policy)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pdf", type=Path, help="check an existing PDF against the manifest")
    parser.add_argument("--experiment", type=Path, help="compare local E4 results with the archive")
    args = parser.parse_args()
    text = read(PAPER / "ssmcp-paper.md")
    info = json.loads(read(PAPER / "build-info.json"))
    bib, cff = read(PAPER / "citation.bib"), read(ROOT / "CITATION.cff")
    version, date = info["paper_version"], info["paper_date"]
    title, label = info["paper_title"], info["paper_label"]
    require(re.fullmatch(r"\d+\.\d+(?:\.\d+)?", version), "stable release number")
    require(label == "开源论文正式版 v" + version, "publication label")
    require(f'title: "{title}"' in text and f'version: "{label}"' in text
            and f'date: "{date}"' in text and f'# {title}\n' in text, "document header")
    require(f'  version: "{version}"' in cff and f'  title: "{title}"' in cff
            and f"date-released: {date}" in cff, "CFF citation")
    require(title in bib.replace("{MCP}", "MCP") and date in bib
            and re.search(r"version\s*=\s*\{" + re.escape(version) + r"\}", bib), "BibTeX")
    for doc in (text, bib, cff, read(PAPER / "README.md"), read(PAPER / "review.md")):
        require(f"/releases/tag/paper-v{version}" in doc, "stable citation URL")
    for path, digest in info["source_sha256"].items():
        require(sha(ROOT / path) == digest, "build input " + path)
    for path in re.findall(r"!\[.*?\]\((.*?)\)", text):
        require("paper/" + path in info["source_sha256"], "figure " + path)
    body, refs = text.split("## 参考文献\n")
    entries = [int(n) for n in re.findall(r"^\[(\d+)\] ", refs, re.M)]
    cited = {int(n) for n in re.findall(r"\[(\d+)\]", body)}
    require(entries == list(range(1, 35)) and set(entries) == cited, "numbered references")
    constraints = re.findall(r"^\| (SC\d\d) \| (已实现|部分落实|拟议) \|", body, re.M)
    require([key for key, _ in constraints] == [f"SC{i:02d}" for i in range(1, 15)], "SC rows")
    require(Counter(v for _, v in constraints) == {"已实现": 10, "部分落实": 3, "拟议": 1},
            "SC status counts")
    for name in ("paper/validation.json", "docs/validation/mcpfs-2026-12-08.json",
                 "docs/validation/wag-2026-12-09.json", "paper/relay-validation.json"):
        require(sha(ROOT / name) == info["evidence_sha256"][name], "historical evidence " + name)
    archive = json.loads(read(PAPER / "append-validation.json"))
    require(sha(PAPER / "append-validation.json") == info["evidence_sha256"]["paper/append-validation.json"],
            "E4 evidence")
    verify_e4(archive, text)
    rust = archive["rust"]
    require(len(rust["passed"]) == 4 and rust["failed"] == rust["exit_code"] == 0, "Rust results")
    if args.experiment:
        other = json.loads(read(args.experiment))
        verify_e4(other, text)
        for field in ("scenarios", "identical_repeats_collapsed", "summary_per_six_scenarios"):
            require(other[field] == archive[field], "E4 reproduction " + field)
        print("E4 reproduction matches all 24 archived cells.")
    for path, digest in info["evidence_sha256"].items():
        require(sha(ROOT / path) == digest, "evidence " + path)
    require(len(info["evidence_sha256"]) == 8, "E0 through E7")
    require(len(re.findall(r"^!\[图 ", body, re.M)) == 17, "figure count")
    require(len(re.findall(r"^表 \d+\.\d+　", body, re.M)) == 27, "table count")
    with tempfile.TemporaryDirectory() as tmp:
        for script in ("check_trials.py", "check_mounts.py"):
            subprocess.run([sys.executable, str(PAPER / script), tmp], check=True)
    if args.pdf:
        require(args.pdf.stat().st_size == info["pdf"]["bytes"] and sha(args.pdf) == info["pdf"]["sha256"],
                "PDF bytes")
        print("PDF digest verified.")
    print(f"Paper v{version}: metadata, build inputs, 34 references, 14 constraints and E0-E7 verified.")


if __name__ == "__main__":
    main()
