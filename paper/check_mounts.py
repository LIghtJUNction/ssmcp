from pathlib import Path
import json,statistics,random,csv,itertools,sys
root=Path(__file__).resolve().parent
def quartiles(x):
    a=sorted(x)
    def q(p):
        pos=(len(a)-1)*p
        k=int(pos)
        return a[k]+(pos-k)*(a[min(k+1,len(a)-1)]-a[k])
    return [len(x),min(x),q(.25),q(.5),q(.75),max(x)]
def check(obj):
    pairs=list(itertools.product('AB',range(3)))
    rng=random.Random(obj['seed'])
    order=[]
    for k in range(1,31):
        rng.shuffle(pairs)
        order.extend([[k,st,i] for st,i in pairs])
    assert [r[:3] for r in obj['rows']]==order
    assert all(code==0 and t>0 and v==s+'/I02/OK' for k,s,i,code,v,t in obj['rows'])
    return [[i,site,*quartiles([r[-1]/1e6 for r in obj['rows'] if r[2]==i and r[1] in site])] for i in range(3) for site in ['A','B','AB']]
if __name__=='__main__':
    o=json.loads((root/'mounts.json').read_text())
    rows=check(o)
    out=Path(sys.argv[1]) if len(sys.argv)>1 else root/'复核输出'
    out.mkdir(parents=True,exist_ok=True)
    for path,header,vals in [('E7-挂载试验原始计时.csv',['轮次','配置','方法序号','退出码','返回值','纳秒'],o['rows']),('E7-挂载试验分位数.csv',['方法序号','配置','次数','最小值(ms)','Q1(ms)','中位数(ms)','Q3(ms)','最大值(ms)'],rows)]:
        with (out/path).open("w",encoding="utf-8-sig",newline="") as f:
            w=csv.writer(f)
            w.writerow(header)
            w.writerows(vals)
    print('180 次挂载访问均返回目标配置对应的值')
    for r in rows:print(r)
