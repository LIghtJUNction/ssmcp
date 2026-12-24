#!/usr/bin/env python3
"""Real loopback TLS SSMCPD + Meter public resources and administrator entry."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import runpy
import tempfile

f=runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))
OWNER, GUEST=f["OWNER"], f["GUEST"]


def main(binaries):
    with tempfile.TemporaryDirectory(prefix="ssmcp-system-e2e-") as tmp:
        root=Path(tmp)
        processes=f["Processes"](root)
        try:
            site=f["Site"]("system",root/"system",processes,binaries,admins=(OWNER,))
            with ExitStack() as stack:
                admin=f["Mcp"](site,OWNER)
                normal=f["Mcp"](site,GUEST)
                other=f["Mcp"](site,"303")
                for c in (admin,normal,other):
                    stack.callback(c.close)
                public="/_users/public"
                for actor in (admin,normal,other):
                    names=actor.structured("ls /_users")["entries"]
                    assert any(e["path"]==public for e in names),names
                    assert actor.structured("ls "+public)["kind"]=="directory"
                    assert actor.structured("stat "+public+"/announcement")["mode"]=="0444"
                    result=actor.structured("exec "+public+"/health {}")
                    assert set(result)=={"status","version","service"} and result["status"]=="ok",result
                    f["denied"](actor.command("exec "+public+"/health "+json.dumps({"command":"id"})),"arbitrary public execution")
                    for action in ("write "+json.dumps({"path":public+"/announcement","text":"bad"}),
                        "create "+json.dumps({"path":public+"/arbitrary","text":"bad"}),
                        "exec "+public+"/arbitrary {}", "chmod "+json.dumps({"path":public+"/announcement","mode":"0777"}),
                        "read /_users/Public/announcement"):
                        f["denied"](actor.command(action),"protected public namespace")
                assert any(e["path"]=="/_admin" for e in admin.structured("ls /")["entries"])
                for actor in (normal,other):
                    assert not any(e["path"]=="/_admin" for e in actor.structured("ls /")["entries"])
                    f["denied"](actor.command("ls /_admin"),"ordinary admin listing")
                    f["denied"](actor.command("exec /_admin/manage {}"),"ordinary admin tool")
                schema=admin.structured("read /_admin/manage")["inputSchema"]
                assert len(schema["oneOf"])==4
                preview=admin.structured("exec /_admin/manage "+json.dumps({"action":"ban","subject":GUEST,"banned":True}))
                assert preview["status"]=="management_authorization_required" and preview["preview"]["subject"]==GUEST
                assert preview["management_url"]==site.origin+"/account/admin"
                f["denied"](admin.command("write "+json.dumps({"path":"/_admin/manage","text":"bad"})),"MCP admin mutation")
                assert normal.structured("exec "+public+"/health {}")["status"]=="ok"
                assert site.web("/account/admin/announcement",GUEST,method="POST",fields={"text":"bad"})[0]==403
                assert site.web("/account/admin/announcement",OWNER,method="POST",fields={"text":"Public fixture announcement"})[0]==303
                for actor in (admin,normal,other):
                    assert actor.read(public+"/announcement")=="Public fixture announcement"
                for denied_token in ("invalid-token",site.token("public")):
                    f["raw_denied"](site.request("POST","/mcp",denied_token,{"jsonrpc":"2.0","id":1,
                    "method":"initialize","params":{"protocolVersion":f["PROTOCOL"],"capabilities":{},"clientInfo":{"name":"unauth","version":"1"}}}),
                    "unauthenticated public")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print("PASS real TLS public/admin system resources: owner vs two ordinary accounts, protected namespace, explicit management")


if __name__=="__main__":
    p=argparse.ArgumentParser()
    for k in ("ssmcp","ssmcpd","meter"):
        p.add_argument("--"+k,required=True,type=Path)
    a=p.parse_args()
    main({k:getattr(a,k).resolve(strict=True) for k in ("ssmcp","ssmcpd","meter")})
