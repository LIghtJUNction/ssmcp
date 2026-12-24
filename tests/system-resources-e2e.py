#!/usr/bin/env python3
"""Real loopback TLS SSMCPD + Meter public resources and administrator entry."""
import argparse
import base64
import errno
import http.client
import os
import shutil
import subprocess
from contextlib import ExitStack
import json
from pathlib import Path
import runpy
import tempfile

f=runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))
OWNER, GUEST=f["OWNER"], f["GUEST"]
mf=runpy.run_path(str(Path(__file__).with_name("mcpfs.py")))
layout=runpy.run_path(str(Path(__file__).with_name("layout-contract.py")))



def verify_fuse(root,site,binaries,public):
    """Real FUSE with only synthetic test mountpoint and fixture credentials."""
    assert Path("/dev/fuse").exists() and shutil.which("fusermount3")
    connection=lambda:http.client.HTTPSConnection("localhost",site.tls_port,timeout=20,context=site.tls)
    with mf["tls_relay"](connection) as endpoint:
        for actor in (OWNER,GUEST,"303"):
            mount=root/("fuse-"+actor)
            env=dict(site.environment,SSMCP_TEST_CONSUMER=site.token(actor))
            command=[binaries["ssmcp"],"mount",mount,"--remote",endpoint,"--token-env","SSMCP_TEST_CONSUMER"]
            with runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))["running"](command,env) as (proc,_):
                mf["wait_for"](lambda:os.path.ismount(mount),"system FUSE mount",proc)
                pub=mount/public.lstrip("/")
                assert {"announcement","health"}==set(os.listdir(pub))
                assert (pub/"announcement").read_text()=="Public fixture 公告"
                assert json.loads(os.getxattr(pub/"health","user.mcp.input_schema"))["additionalProperties"] is False
                out=subprocess.run([pub/"health","{}"],text=True,capture_output=True,timeout=20)
                assert out.returncode==0 and json.loads(out.stdout)["status"]=="ok",(out.returncode,out.stdout,out.stderr)
                for path in (pub/"announcement",pub/"new"):
                    try:
                        path.write_text("denied")
                    except OSError as e:
                        assert e.errno in (errno.EROFS,errno.EACCES,errno.EPERM),e
                    else:
                        raise AssertionError("public write was accepted")
                if actor==OWNER:
                    manage=mount/"_admin/manage"
                    assert len(json.loads(os.getxattr(manage,"user.mcp.input_schema"))["oneOf"])==4
                    out=subprocess.run([manage,"{}"],text=True,capture_output=True,timeout=20)
                    assert out.returncode==0 and json.loads(out.stdout)["status"]=="management_authorization_required",out
                else:
                    assert "_admin" not in os.listdir(mount)
                    try:
                        os.stat(mount/"_admin")
                    except OSError as e:
                        assert e.errno==errno.EACCES,e
                    else:
                        raise AssertionError("unauthorized admin lookup succeeded")
                mf["stop_mount"](proc,mount)
    print("PASS actual FUSE public/admin modes, reads, schema tool invocation and write denial")


def main(binaries):
    with tempfile.TemporaryDirectory(prefix="ssmcp-system-e2e-") as tmp:
        root=Path(tmp)
        processes=f["Processes"](root)
        try:
            site=f["Site"]("system",root/"system",processes,binaries,admins=(OWNER,),system_meter=True,system_relay=True)
            # Both peers must opt in. Disabled Meter retains historical public account.
            for i,(meter,receiver) in enumerate(((False,False),(False,True),(True,False))):
                mixed=f["Site"](f"mixed-{i}",root/f"mixed-{i}",processes,binaries,admins=(OWNER,),system_meter=meter,system_relay=receiver)
                actor=f["Mcp"](mixed,OWNER)
                try:
                    if not meter:
                        assert mixed.web("/account/settings/name",OWNER,method="POST",fields={"name":"public"})[0]==303
                    names=actor.structured("ls /_users")["entries"]
                    assert any(e["name"]=="public" for e in names)==(not meter),names
                    assert not any(e["name"]=="_admin" for e in actor.structured("ls /")["entries"])
                    f["denied"](actor.command("exec /_users/public/health {}"),"disabled system resources")
                    if not meter and receiver:
                        mixed.start_publishers(actor)
                        assert actor.read("/_users/public/~light/device-name")=="light\n"
                        assert actor.read("/_users/public/~light/docs/shared/report.txt")==f["REPORT"]

                finally:
                    actor.close()
            with ExitStack() as stack:
                admin=f["Mcp"](site,OWNER)
                normal=f["Mcp"](site,GUEST)
                other=f["Mcp"](site,"303")
                for c in (admin,normal,other):
                    stack.callback(c.close)
                public="/_users/public"
                for actor in (admin,normal,other):
                    layout["verify_layout_contract"](actor)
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
                schema=json.loads(admin.read("/_admin/manage"))["inputSchema"]
                assert len(schema["oneOf"])==4
                preview=admin.structured("exec /_admin/manage "+json.dumps({"action":"ban","subject":GUEST,"banned":True}))
                assert preview["status"]=="management_authorization_required" and preview["preview"]["subject"]==GUEST
                assert preview["management_url"]==site.origin+"/account/admin"
                f["denied"](admin.command("write "+json.dumps({"path":"/_admin/manage","text":"bad"})),"MCP admin mutation")
                assert normal.structured("exec "+public+"/health {}")["status"]=="ok"
                assert site.web("/account/admin/announcement",GUEST,method="POST",fields={"text":"bad"})[0]==403
                assert site.web("/account/admin/announcement",OWNER,method="POST",fields={"text":"Public fixture 公告"})[0]==303
                for actor in (admin,normal,other):
                    assert actor.read(public+"/announcement")=="Public fixture 公告"
                for actor in (admin,normal,other):
                    for path in (public+"/announcement",public+"/health"):
                        meta=actor.structured("stat "+path)
                        raw=actor.read(path).encode()
                        assert meta["size"]==len(raw)
                        partial=actor.structured("read "+json.dumps({"path":path,"encoding":"base64","offset":1,"limit":8}))
                        assert base64.b64decode(partial["base64"],validate=True)==raw[1:9]
                        assert partial["offset"]==1 and partial["next_offset"]==9
                    invalid=actor.command("read "+json.dumps({"path":public+"/health","limit":0}))
                    assert invalid["isError"] and invalid["structuredContent"]["errno"]==22
                    missing=actor.command("stat "+public+"/missing")
                    assert missing["isError"] and missing["structuredContent"]["errno"]==2
                    mutation=actor.command("write "+json.dumps({"path":public+"/announcement","text":"bad"}))
                    assert mutation["isError"] and mutation["structuredContent"]["errno"]==30
                assert normal.command("stat /_admin/manage")["structuredContent"]["errno"]==13
                if os.environ.get("SSMCP_TEST_SYSTEM_FUSE"):
                    verify_fuse(root,site,binaries,public)
                for denied_token in ("invalid-token",site.token("public")):
                    f["raw_denied"](site.request("POST","/mcp",denied_token,{"jsonrpc":"2.0","id":1,
                    "method":"initialize","params":{"protocolVersion":f["PROTOCOL"],"capabilities":{},"clientInfo":{"name":"unauth","version":"1"}}}),
                    "unauthenticated public")
                layout["verify_scoped_layout_denial"](site,admin,f["Mcp"],stack)
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print("PASS real TLS public/admin system resources: owner vs two ordinary accounts, protected namespace, explicit management; readonly layout discovery and scoped denial")


if __name__=="__main__":
    p=argparse.ArgumentParser()
    for k in ("ssmcp","ssmcpd","meter"):
        p.add_argument("--"+k,required=True,type=Path)
    a=p.parse_args()
    main({k:getattr(a,k).resolve(strict=True) for k in ("ssmcp","ssmcpd","meter")})
