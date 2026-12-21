#!/usr/bin/env python3
"""Validate a committed E4-E7 independent reproduction batch."""
from __future__ import annotations
import hashlib, json, random, sys
from itertools import product
from pathlib import Path

CLI = "81b065a60c339fd6d37dbd4216c77f2a5211248c371035046df8ec7f590c5333"
CASES = {"A": ("now", True, True), "B": ("drop", False, True),
         "C": ("now", False, True), "D": ("late", False, True),
         "E": ("drop", False, False), "F": ("now", False, False)}
E5_ORDERS = ["WRQD", "WQRD", "RWQD", "RQD", "QRD"]
E5_RULES = ["first", "after", "hold", "select"]
E6_DATA = {"J1": [], "J2": [("I02", "ok")], "J3": [("I01", "ok")],
           "J4": [("I02", "review")], "J5": [("I02", "ok"), ("I02", "ok")]}

def fail(message: str) -> None:
    raise SystemExit(f"reproduction check failed: {message}")

def check(value: bool, message: str) -> None:
    if not value:
        fail(message)

def load(root: Path, name: str) -> dict:
    try:
        return json.loads((root / name).read_text(encoding="utf-8"))
    except Exception as exc:
        fail(f"{name}: {exc}")

def digest(value: str) -> str:
    return hashlib.sha256(value.encode("ascii")).hexdigest()

def check_e4(root: Path) -> None:
    obj = load(root, "e4-raw.json")
    rows = obj.get("rows", [])
    expected = set(product(range(1, 4), CASES, ("retry", "stop", "read", "settled")))
    check(obj.get("binary_sha256") == CLI, "E4 client digest")
    check(len(rows) == 72 and {(r["rep"], r["case"], r["policy"]) for r in rows} == expected,
          "E4 grid")
    for row in rows:
        dispatch, receipt, readable = CASES[row["case"]]
        policy, observation = row["policy"], "none"
        if receipt:
            action = "ack"
        elif policy == "retry":
            action = "resubmit"
        elif policy == "stop":
            action = "hold"
        elif not readable:
            observation, action = "denied", "hold"
        elif dispatch == "now":
            observation, action = "present", "confirm"
        else:
            observation = "absent"
            action = "hold" if policy == "settled" and dispatch == "late" else "resubmit"
        copies = int(dispatch != "drop") + int(action == "resubmit")
        final = "earlier-record\n" + "inspection-001\n" * copies
        check((row["observation"], row["decision"], row["copies"],
               row["initial"], row["final"], row["sha256"]) ==
              (observation, action, copies, "earlier-record\n", final, digest(final)),
              f"E4 {row['rep']}/{row['case']}/{policy}")

def check_e5(root: Path) -> None:
    obj = load(root, "trials.json")
    rows = obj.get("rows", [])
    expected = set(product(range(1, 4), E5_ORDERS, E5_RULES))
    check(obj.get("binary_sha256") == CLI, "E5 client digest")
    check(len(rows) == 60 and {(r[0], r[1], r[2]) for r in rows} == expected, "E5 grid")
    for rep, order, rule, trace, size, copies, sha in rows:
        count, got_q, first, late = 0, False, None, None
        tokens = []
        for event in order:
            if event == "W":
                count += 1
                tokens.append("w")
            elif event == "Q":
                got_q = True
                tokens.append("q")
            elif event == "R":
                first, late = count, not got_q
                tokens.append(f"r{count}")
            elif event == "D":
                check(got_q and first is not None, f"E5 order {order}")
                if late and (rule == "after" or (rule == "select" and first == 0)):
                    tokens.append(f"r{count}")
                    action = "confirm" if count else "retry"
                elif first:
                    action = "confirm"
                elif late and rule == "hold":
                    action = "hold"
                else:
                    action = "retry"
                tokens.append(action)
                if action == "retry":
                    count += 1
                    tokens.append("s")
        final = "earlier-record\n" + "inspection-001\n" * count
        check((trace, size, copies, sha) ==
              (" ".join(tokens), len(final), count, digest(final)),
              f"E5 {rep}/{order}/{rule}")

def check_e6(root: Path) -> None:
    obj = load(root, "identity.json")
    rows = obj.get("rows", [])
    expected = set(product(range(1, 4), E6_DATA, ("value", "key", "strict")))
    check(obj.get("binary_sha256") == CLI, "E6 client digest")
    check(len(rows) == 45 and {(r[0], r[1], r[2]) for r in rows} == expected, "E6 grid")
    for rep, case, rule, action, initial, output, sha in rows:
        original = "I00,old\n" + "".join(f"{key},{value}\n" for key, value in E6_DATA[case])
        records = [tuple(line.split(",")) for line in initial.splitlines()]
        same = [record for record in records if record[0] == "I02"]
        check(initial == original, f"E6 input {rep}/{case}/{rule}")
        if rule == "value":
            expected_action = "confirm" if any(value == "ok" for _, value in records) else "retry"
        elif not same:
            expected_action = "retry"
        elif rule == "key":
            expected_action = "confirm"
        else:
            expected_action = "confirm" if same == [("I02", "ok")] else "hold"
        expected_output = original + ("I02,ok\n" if expected_action == "retry" else "")
        check((action, output, sha) == (expected_action, expected_output, digest(expected_output)),
              f"E6 {rep}/{case}/{rule}")

def check_e7(root: Path) -> None:
    obj = load(root, "mounts.json")
    rows = obj.get("rows", [])
    check(obj.get("binary") == CLI and obj.get("seed") == 20261217, "E7 metadata")
    pairs = list(product("AB", range(3)))
    rng = random.Random(20261217)
    order = []
    for rep in range(1, 31):
        rng.shuffle(pairs)
        order.extend((rep, station, method) for station, method in pairs)
    check(len(rows) == 180 and [tuple(row[:3]) for row in rows] == order, "E7 order")
    for rep, station, method, exit_code, value, elapsed_ns in rows:
        check(exit_code == 0 and value == f"{station}/I02/OK" and elapsed_ns > 0,
              f"E7 {rep}/{station}/{method}")

def main() -> None:
    root = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else Path(__file__).parent / "reproductions/2026-12-21"
    check_e4(root)
    check_e5(root)
    check_e6(root)
    check_e7(root)
    print("E4 72/72, E5 60/60, E6 45/45, E7 180/180 records verified.")

if __name__ == "__main__":
    main()
