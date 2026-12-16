"""E5. 在独立临时目录中用本机 SSMCP CLI 执行五种顺序和四种决策。
python3 run_order_trials.py > trials.json
Q 是试验驱动按固定事件顺序注入的终态信号，D 是调用方作决定的时刻。
仅在临时记录文件上运行，使用独立配置，全程离线。
"""
import hashlib, json, os, platform, subprocess, tempfile
from pathlib import Path
from datetime import datetime, timezone

EXE = Path("/usr/bin/ssmcp")
EXPECTED = "81b065a60c339fd6d37dbd4216c77f2a5211248c371035046df8ec7f590c5333"
SEED, MARK = "earlier-record\n", "inspection-001\n"
ORDERS = ["WRQD", "WQRD", "RWQD", "RQD", "QRD"]
RULES = ["first", "after", "hold", "select"]
def sha(x):
    return hashlib.sha256(x).hexdigest()
def check(ok):
    if not ok:
        raise ValueError("E5 verification failed")
def decide(policy, first, late, reread):
    if late and (policy == "after" or (policy == "select" and first == 0)):
        return "confirm" if reread() else "retry"
    if first:
        return "confirm"
    return "hold" if (late and policy == "hold") else "retry"
def trial(order, policy):
    with tempfile.TemporaryDirectory(prefix="ssmcp-e5-") as d:
        root = Path(d)
        log = root/"journal.txt"
        log.write_text(SEED, encoding="ascii")
        cfg = root/"config.toml"
        cfg.write_text('publisher_name = "paper-e5"\n[mounts]\n'
                       '"/journal" = { source = "journal.txt", mode = "0600" }\n')
        env = {"HOME": d, "XDG_CONFIG_HOME": d, "PATH": "/usr/bin:/bin"}
        trace = []
        def call(command):
            p = subprocess.run([str(EXE), "-F", str(cfg), "shell", command],
                               cwd=d, env=env, timeout=10, capture_output=True, text=True)
            check(p.returncode == 0)
            result = json.loads(p.stdout)
            check(result["path"] == "/journal")
            return result
        def append(label):
            r = call("append " + json.dumps(dict(path="/journal", text=MARK)))
            check((r["status"],r["bytes_written"]) == ("appended",len(MARK)))
            trace.append(label)
        def read():
            value = call("read /journal")["text"]
            n = {SEED:0, SEED+MARK:1}[value]
            trace.append("r"+str(n))
            return n
        got_q = False
        for event in order:
            if event == "W":
                append("w")  # 对策略屏蔽原写入和回执
            if event == "Q":
                got_q = True
                trace.append("q")
            if event == "R":
                first, late = read(), not got_q
            if event == "D":
                check(got_q)
                decision = decide(policy, first, late, read)
                trace.append(decision)
                if decision == "retry":
                    append("s")
        raw = log.read_bytes()
        n = raw.count(MARK.encode("ascii"))
        check(raw == (SEED+MARK*n).encode("ascii") and n in (0,1,2))
        return [" ".join(trace), len(raw), n, sha(raw)]
def run():
    digest = sha(EXE.read_bytes())
    check(digest == EXPECTED)
    t0 = datetime.now(timezone.utc).isoformat()
    with tempfile.TemporaryDirectory() as home:
        version = subprocess.check_output([str(EXE),"--version"],text=True,
            cwd=home,env={"HOME":home,"XDG_CONFIG_HOME":home,"PATH":"/usr/bin:/bin"}).strip()
    rows = []
    for rep in range(1,4):
        for order in ORDERS:
            for rule in RULES:
                rows.append([rep,order,rule,*trial(order,rule)])
    check(sha(EXE.read_bytes()) == digest)
    return dict(version=version,binary_sha256=digest,t0_utc=t0,
                t1_utc=datetime.now(timezone.utc).isoformat(),
                os=platform.system(),kernel=platform.release(),arch=platform.machine(),
                python=platform.python_version(),scope="Local CLI with synthetic schedule and no relay",
                columns=["rep","order","rule","trace","bytes","copies","sha256"],rows=rows)
if __name__ == "__main__":
    print(json.dumps(run(),ensure_ascii=False,indent=2))
