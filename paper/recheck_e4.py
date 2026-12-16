#!/usr/bin/env python3
"""SSMCP paper-v1.0 E4 归档记录的离线复算。仅需 Python 3 标准库。
用法  python3 recheck_e4.py paper/append-validation.json --out results
数据  https://github.com/LIghtJUNction/ssmcp/tree/paper-v1.0/paper
本脚本仅读取合并后的 24 格结果，不调用 SSMCP，不运行原实验。
"""
import argparse
import csv
import hashlib
import itertools
import json
from pathlib import Path

CASES = {
    "A": ("now", True, True), "B": ("drop", False, True),
    "C": ("now", False, True), "D": ("late", False, True),
    "E": ("drop", False, False), "F": ("now", False, False),
}
POLICIES = {"retry": "P1", "stop": "P2", "read": "P3", "settled": "P4"}
RECORD = b"inspection-001\n"
SEED = b"earlier-record\n"


def require(criterion, message):
    if not criterion:
        raise ValueError(message)


def verify(data):
    """从公布的条件独立推导观察、决策和条数，再对照归档。"""
    require(data["schema_version"] == 1 and data["binary"]["version"] == "ssmcp 0.27.2",
            "请使用 paper-v1.0 的 E4 记录")
    require(set(data["scenarios"]) == set(CASES), "场景集合不符")
    rows = data["identical_repeats_collapsed"]
    keys = {(r["case"], r["policy"]) for r in rows}
    require(keys == set(itertools.product(CASES, POLICIES)) and len(rows) == len(keys),
            "格子有缺失、重复或未声明组合")
    require(data["repeats_per_cell"] == 3 and data["trials"] == 3 * len(rows),
            "档案重复次数或总数不符")
    details = []
    for row in sorted(rows, key=lambda r: (r["case"], POLICIES[r["policy"]])):
        case, strategy = row["case"], row["policy"]
        dispatch, receipt, readable = CASES[case]
        evidence = data["scenarios"][case]
        require(evidence == dict(dispatch=dispatch, receipt=receipt, readable=readable),
                f"{case} 场景设置不符")
        p = POLICIES[strategy]
        obs = "none"
        if receipt:
            choice = "ack"
        elif p == "P1":
            choice = "resubmit"
        elif p == "P2" or not readable:
            choice = "hold"
            if p != "P2":
                obs = "denied"
        elif dispatch == "now":
            obs, choice = "present", "confirm"
        else:
            obs = "absent"
            choice = "hold" if (p == "P4" and dispatch == "late") else "resubmit"
        count = int(dispatch != "drop") + int(choice == "resubmit")
        digest = hashlib.sha256(SEED + RECORD * count).hexdigest()
        for key, expected in (("observation", obs), ("decision", choice),
                              ("copies", count), ("sha256", digest)):
            require(row[key] == expected, f"{case}/{p} 的 {key} 不符")
        details.append([case, p, dispatch, int(receipt), int(readable), obs, choice,
                        count, int(choice == "hold"), digest])
    result = []
    for strategy, p in POLICIES.items():
        sample = [row for row in rows if row["policy"] == strategy]
        counts = [sum(row["copies"] == i for row in sample) for i in range(3)]
        holds = [sum(row["decision"] == "hold" and row["copies"] == i
                     for row in sample) for i in range(3)]
        totals = dict(zip(("zero", "one", "two", "hold"), counts + [sum(holds)]))
        require(totals == data["summary_per_six_scenarios"][strategy],
                f"{p} 复算与原汇总不符")
        result.append([p, *counts, sum(holds), *holds, counts[1] - holds[1]])
    return details, result


def write_csv(path, columns, rows):
    with path.open("w", encoding="utf-8-sig", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(columns)
        writer.writerows(rows)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("json", type=Path, help="paper-v1.0 归档文件 append-validation.json")
    p.add_argument("--out", type=Path, default=Path.cwd(), help="两个 CSV 的输出目录")
    args = p.parse_args()
    details, result = verify(json.loads(args.json.read_text(encoding="utf-8")))
    args.out.mkdir(exist_ok=True, parents=True)
    write_csv(args.out / "E4-组合明细.csv",
              ["场景", "策略", "原请求投递", "回执可见", "允许读回", "读回观察", "决策",
               "最终新增条数", "暂缓标记", "预期字节与归档一致的SHA256"], details)
    write_csv(args.out / "E4-按场景复算.csv",
              ["策略", "零条", "单条", "双条", "暂缓合计", "暂缓且零条", "暂缓且单条",
               "暂缓且双条", "未暂缓且单条"], result)
    print("24 格归档值与复算相符。每种策略分母为 6，暂缓与条数可重叠。")
    print("每格 3 次来自档案说明，原始 72 次逐次记录未随 JSON 提供。")


if __name__ == "__main__":
    main()
