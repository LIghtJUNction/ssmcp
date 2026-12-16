"""独立核对 E5、E6 逐次记录。仅使用 Python 3 标准库。用法见核校记录。"""
import json, csv, hashlib, itertools, sys
from pathlib import Path
from collections import Counter
d=Path(__file__).resolve().parent
out=Path(sys.argv[1]) if len(sys.argv)>1 else d/"复核输出"
out.mkdir(parents=True,exist_ok=True)
def check(ok, msg):
    if not ok:
        raise ValueError(str(msg))
def read(p):
    return json.loads((d/p).read_text(encoding="utf-8"))
def table(file,header,rows):
    with (out/file).open("w",encoding="utf-8-sig",newline="") as fp:
        w=csv.writer(fp)
        w.writerow(header)
        w.writerows(rows)
def verify(path, conditions, rules):
    obj=read(path)
    check(obj["binary_sha256"]==read("append-validation.json")["binary"]["sha256"],"CLI SHA-256")
    rows=obj['rows']
    expected=set(itertools.product(range(1,4),conditions,rules))
    check(len(expected)==len(rows) and {tuple(row[:3]) for row in rows}==expected,path)
    table(path.replace('.json','-raw.csv'),obj['columns'],rows)
    return rows
def sha(s):
    return hashlib.sha256(s.encode('ascii')).hexdigest()
q=['WRQD','WQRD','RWQD','RQD','QRD']
rules=['first','after','hold','select']
sums={r:Counter() for r in rules}
for rep,o,r,tr,n,count,h in verify("trials.json",q,rules):
    # 按试验设计独立列出应当观察到的动作。检查读取与追加的先后顺序。
    j=q.index(o)
    expected=['confirm','confirm','confirm','retry','retry']
    if r=='first':expected[2]='retry'
    if r=='hold':expected[2:4]=['hold','hold']
    extra=(r=='after' and j in (0,2,3)) or (r=='select' and j in (2,3))
    steps=['w r1 q','w q r1','r0 w q','r0 q','q r0'][j].split()
    if extra:steps.append('r1' if j in (0,2) else 'r0')
    steps.append(expected[j])
    if expected[j]=='retry':steps.append('s')
    check(steps==tr.split(),(rep,o,r,tr))
    copies=steps.count('w')+steps.count('s')
    raw='earlier-record\n'+copies*'inspection-001\n'
    check((copies,len(raw),sha(raw))==(count,n,h),(rep,o,r))
    sums[r][count]+=1
    sums[r]['hold']+=('hold' in steps)
    sums[r]['read']+=steps.count('r1')+steps.count('r0')
    sums[r]['extra']+=extra
a=[[r,sum(c[k] for k in range(3)),c[0],c[1],c[2],c['hold'],c['read'],c['extra']] for r,c in sums.items()]
print(a)
table("E5-次序试验汇总.csv",["规则","次数","零条","一条","两条","暂缓","全体读取","其中补读"],a)
q=['J1','J2','J3','J4','J5']
policies=['value','key','strict']
counts={r:Counter() for r in policies}
for rep,j,r,act,before,after,h in verify("identity.json",q,policies):
    original="I00,old\n"+["","I02,ok\n","I01,ok\n","I02,review\n","I02,ok\n"*2][q.index(j)]
    check(original==before,(j,rep))
    check(after==before+("I02,ok\n" if act=="retry" else "") and h==sha(after),(j,r))
    same=[s for s in after.splitlines() if s.split(',')[0]=='I02']
    clean=same==['I02,ok']
    expected={'J1':'retry','J2':'confirm','J3':'retry','J4':'hold','J5':'hold'}[j]
    c=counts[r]
    c['match']+=(expected==act)
    c['false']+=(not clean and act=='confirm')
    c['hold']+=(act=='hold')
    c['append']+=(act=='retry')
    c['good']+=clean
    c['count']+=1
b=[[r,c['count'],c['match'],c['false'],c['hold'],c['append'],c['good']] for r,c in counts.items()]
print(b)
table("E6-记录识别汇总.csv",["规则","次数","符合预设处置","误确认","暂缓","补写","最终符合记录要求"],b)
# 从同一轮、相同预置内容开始，逐对比较最终文件和动作。
paired={(rep,j,r):(act,original,final,h) for rep,j,r,act,original,final,h in read('identity.json')['rows']}
diffs=[]
for rep,j in itertools.product(range(1,4),q):
    a1,x1,y1,h1=paired[rep,j,'key']
    a2,x2,y2,h2=paired[rep,j,'strict']
    check(x1==x2 and y1==y2 and h1==h2,(rep,j,'pair'))
    check((a1!=a2)==(j in {'J4','J5'}),(rep,j,'decision'))
    if a1!=a2:
        check((a1,a2)==('confirm','hold'),(rep,j,'hold'))
    diffs.append([rep,j,a1,a2,int(a1!=a2),int(y1==y2),h1])
check(len(diffs)==15 and sum(z[4] for z in diffs)==6,'paired decisions')
table("E6-配对检验.csv",["轮次","条件","只查编号","联合核对","决定不同","输出逐字节一致","共同输出 SHA-256"],diffs)
print("E6 配对检验通过。15 对最终文件一致，其中 6 对决定不同。")
