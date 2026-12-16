"""E6. 按检查编号、结论和记录条数开展配对试验。仅使用临时文件中的合成记录。
python3 run_identity_trials.py > identity.json
"""
import hashlib, json, platform, subprocess, tempfile
from pathlib import Path
from datetime import datetime, timezone

EXE=Path("/usr/bin/ssmcp")
EXPECTED="81b065a60c339fd6d37dbd4216c77f2a5211248c371035046df8ec7f590c5333"
SEED="I00,old\n"
TARGET=("I02","ok")
DATA={"J1":[],"J2":[("I02","ok")],"J3":[("I01","ok")],
      "J4":[("I02","review")],"J5":[("I02","ok"),("I02","ok")]}
RULES=["value","key","strict"]
def row(pair):
    return ",".join(pair)+"\n"
def sha(x):
    return hashlib.sha256(x).hexdigest()
def check(ok):
    if not ok:
        raise ValueError("E6 verification failed")
def decide(records,rule):
    if rule=="value":
        return "confirm" if any(status==TARGET[1] for _,status in records) else "retry"
    same=[r for r in records if r[0]==TARGET[0]]
    if not same:
        return "retry"
    if rule=="key":
        return "confirm"
    return "confirm" if same==[TARGET] else "hold"
def trial(case,rule):
    with tempfile.TemporaryDirectory(prefix="ssmcp-e6-") as d:
        root=Path(d)
        log=root/"journal.txt"
        original=SEED+"".join(map(row,DATA[case]))
        log.write_text(original,encoding="ascii")
        cfg=root/"config.toml"
        cfg.write_text('publisher_name = "paper-e6"\n[mounts]\n'
                       '"/journal" = { source = "journal.txt", mode = "0600" }\n')
        env={"HOME":d,"XDG_CONFIG_HOME":d,"PATH":"/usr/bin:/bin"}
        def call(command):
            p=subprocess.run([str(EXE),"-F",str(cfg),"shell",command],
                             cwd=d, env=env, timeout=10, capture_output=True, text=True)
            check(p.returncode==0)
            result=json.loads(p.stdout)
            check(result["path"]=="/journal")
            return result
        text=call("read /journal")["text"]
        check(text==original)
        action=decide([tuple(s.split(",")) for s in text.splitlines()],rule)
        if action=="retry":
            r=call("append "+json.dumps(dict(path="/journal",text=row(TARGET))))
            check((r["status"],r["bytes_written"])==("appended",len(row(TARGET))))
        raw=log.read_bytes()
        check(raw==(original+(row(TARGET) if action=="retry" else "")).encode("ascii"))
        return [action,original,raw.decode("ascii"),sha(raw)]
def run():
    digest=sha(EXE.read_bytes())
    check(digest==EXPECTED)
    t0=datetime.now(timezone.utc).isoformat()
    rows=[]
    for rep in range(1,4):
        for case in DATA:
            for rule in RULES:
                rows.append([rep,case,rule,*trial(case,rule)])
    check(sha(EXE.read_bytes())==digest)
    return dict(binary_sha256=digest,t0_utc=t0,t1_utc=datetime.now(timezone.utc).isoformat(),
                os=platform.system(),kernel=platform.release(),arch=platform.machine(),
                python=platform.python_version(),scope="Predefined local logs, no pending original request",
                columns=["rep","case","rule","action","input","output","sha256"],rows=rows)
if __name__=="__main__":
    print(json.dumps(run(),ensure_ascii=False,indent=2))
