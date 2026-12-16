"""本地挂载试验，默认使用系统中的 ssmcp。仅创建临时文件与本机 stdio 服务。"""
import json,os,hashlib,tempfile,pathlib,sys,subprocess,time,random,platform,shutil,datetime
from pathlib import Path
backend=r'''
import json,sys
station=sys.argv[1]
value=station+"/I02/OK"
for line in sys.stdin:
    q=json.loads(line)
    if "id" not in q: continue
    m=q["method"]
    if m=="initialize": result={"protocolVersion":"2025-11-25","serverInfo":{"name":"inspection","version":"1"},"capabilities":{"tools":{},"resources":{}}}
    elif m=="tools/list": result={"tools":[{"name":"status","description":"Return the station and inspection status","inputSchema":{"type":"object","properties":{}}}]}
    elif m=="tools/call":
        assert q["params"]["name"]=="status"
        result={"content":[{"type":"text","text":value}]}
    elif m=="resources/list": result={"resources":[{"uri":"test://reading","name":"reading","mimeType":"text/plain"}]}
    elif m=="resources/templates/list": result={"resourceTemplates":[]}
    elif m=="resources/read":
        assert q["params"]["uri"]=="test://reading"
        result={"contents":[{"uri":"test://reading","mimeType":"text/plain","text":value}]}
    elif m=="ping": result={}
    else:
        print(json.dumps({"jsonrpc":"2.0","id":q["id"],"error":{"code":-32601,"message":"Method not found"}}),flush=True)
        continue
    print(json.dumps({"jsonrpc":"2.0","id":q["id"],"result":result}),flush=True)
'''
binary=shutil.which("ssmcp")
def digest():
    return hashlib.sha256(Path(binary).read_bytes()).hexdigest()
with tempfile.TemporaryDirectory(prefix="ssmcp-mount-study-") as root:
    p=Path(root)
    env=dict(PATH=os.getenv("PATH"),HOME=root,XDG_CONFIG_HOME=root,XDG_STATE_HOME=root,LANG="C.UTF-8")
    (p/"backend.py").write_text(backend)
    for st in ("A","B"):
        (p/(st+'.txt')).write_text(st+'/I02/OK')
        (p/(st+'.toml')).write_text(f'''[resources."/local/station"]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(p/"backend.py"))}, "{st}"]
[mounts]
"/station" = {{ source = "resource:/local/station", mode = "0555" }}
"/snapshot.txt" = {{ source = "{st}.txt", mode = "0400" }}
''')
    cmds=['read /snapshot.txt','read /station/reading','exec /station/status {}']
    def run(st,i):
        cmd=[binary,"-F",str(p/(st+".toml")),"shell",cmds[i]]
        start=time.perf_counter_ns()
        r=subprocess.run(cmd,cwd=root,env=env,capture_output=True,text=True,timeout=5)
        dt=time.perf_counter_ns()-start
        return r,dt
    pairs=[(s,i) for s in ['A','B'] for i in range(3)]
    seed=20261217
    rng=random.Random(seed)
    def sample(st,i):
        r,t=run(st,i)
        obj=json.loads(r.stdout)
        val=obj['text'] if i!=2 else obj['content'][0]['text']
        return [r.returncode,val,t]
    start_hash=digest()
    summary={'version':subprocess.check_output([binary,'--version'],env=env,cwd=root,text=True).strip(),
        'binary':start_hash,'kernel':platform.release(),'arch':platform.machine(),'python':platform.python_version(),
        'seed':seed,'commands':cmds,'columns':['round','station','method','exit','value','time_ns'],'rows':[]}
    for st,i in pairs:
        assert sample(st,i)[:2]==[0,st+'/I02/OK']
    summary['start_utc']=datetime.datetime.now(datetime.timezone.utc).isoformat()
    for rep in range(1,31):
        rng.shuffle(pairs)
        for st,i in pairs:
            summary['rows'].append([rep,st,i,*sample(st,i)])
    summary['end_utc']=datetime.datetime.now(datetime.timezone.utc).isoformat()
    assert start_hash==digest()
    print(json.dumps(summary,separators=(',',':')))
