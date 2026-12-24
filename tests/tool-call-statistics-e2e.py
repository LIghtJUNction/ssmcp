#!/usr/bin/env python3
"""Real metered receiver + Meter admission count; synthetic loopback fixtures only."""
import argparse
import concurrent.futures
import http.client
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

spec = importlib.util.spec_from_file_location("resource_access", Path(__file__).with_name("resource-access-e2e.py"))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
OWNER, GUEST = fixture.OWNER, fixture.GUEST

def count(site, subject=None, path=None):
    status, _, body = site.web(path or ("/account/tool-calls" if subject else "/tool-calls"), subject)
    assert status == 200, (path, status)
    data = json.loads(body)
    assert set(data) == {"accepted_tool_calls", "since_unix"}
    return data["accepted_tool_calls"]

def record(site, subject, event, key=True):
    connection = http.client.HTTPConnection("127.0.0.1", site.meter_port, timeout=10)
    headers = {"Host": urlsplit(site.origin).netloc, "Content-Type": "application/json",
               "Authorization": "Bearer " + site.token(subject, "/mcp")}
    if key:
        headers["x-meter-key"] = site.keys["ACCESS_TEST_INTERNAL"]
    try:
        connection.request("POST", "/internal/tool-calls", body=json.dumps({"event": event}), headers=headers)
        response = connection.getresponse()
        response.read()
        return response.status
    finally:
        connection.close()

def run(binaries):
    with tempfile.TemporaryDirectory(prefix="ssmcp-tool-count-") as temporary:
        root = Path(temporary)
        processes = fixture.Processes(root)
        try:
            site = fixture.Site("counting", root / "counting", processes, binaries, statistics=True, admin_ids=(OWNER,))
            owner, guest = fixture.Mcp(site, OWNER), fixture.Mcp(site, GUEST)
            assert count(site) == count(site,OWNER) == count(site,GUEST) == 0
            assert site.web("/account/tool-calls")[0] == 401
            assert site.web("/account/admin/tool-calls",GUEST)[0] == 403
            owner.rpc("tools/list")
            owner.rpc("tools/call", {"name":"unknown", "arguments":{}})
            owner.rpc("tools/call", {"name":"shell","arguments":{"command":"ls /"}}, notification=True)
            assert count(site)==0
            guest.command("ls /")
            owner.command("ls /")
            status,_,body=owner.rpc("tools/call",{"name":"shell","arguments":{}})
            assert status==200 and body["result"].get("isError") is True
            assert count(site)==3 and count(site,OWNER)==2 and count(site,GUEST)==1
            assert count(site,OWNER,"/account/admin/tool-calls?subject="+GUEST)==1
            assert site.web("/account/admin/tool-calls?subject=99999",OWNER)[0]==404
            # Valid batch syntax is accepted as one outer MCP request, independent of its stages.
            batch=owner.command('batch {"commands":["ls /","ls /"]}')
            assert batch.get("structuredContent",{}).get("attempted")==2,batch
            assert count(site,OWNER)==3
            workers=[fixture.Mcp(site,GUEST) for _ in range(4)]
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                list(pool.map(lambda client: client.command("ls /"), workers))
            assert count(site,GUEST)==5 and count(site)==8
            # The authentication secret is required; direct untrusted callers
            # cannot fabricate a count. Same internal event is idempotent.
            event=f"{int(time.time()):020}:"+os.urandom(16).hex()
            assert record(site,OWNER,event,key=False)==401
            assert record(site,OWNER,event)==204
            assert record(site,OWNER,event)==204
            assert count(site)==9
            site.meter_process.terminate();site.meter_process.wait(timeout=5)
            site.meter_process=processes.start("meter-restarted",[binaries["meter"],site.root/"meter.toml"],site.environment,site.root)
            processes.wait_listener(site.meter_process,site.meter_port)
            assert count(site)==9 and record(site,OWNER,event)==204 and count(site)==9
            assert site.web("/")[0]==200
            _,_,home=site.web("/")
            assert "全站工具调用" in home and "<strong>9</strong>" in home and fixture.OWNER_NAME not in home and fixture.GUEST_NAME not in home
            _,_,own=site.web("/account",GUEST)
            assert "我的工具调用" in own and "<strong>5</strong>" in own
            # Old/default configuration must not invoke the count endpoint.
            disabled=fixture.Site("disabled",root/"disabled",processes,binaries)
            other=fixture.Mcp(disabled,GUEST)
            other.command("ls /")
            assert disabled.web("/tool-calls")[0]==404
            mismatch=fixture.Site("mismatch",root/"mismatch",processes,binaries,receiver_statistics=True)
            no_count=fixture.Mcp(mismatch,GUEST)
            status,_,_=no_count.rpc("tools/call",{"name":"shell","arguments":{"command":"ls /"}})
            assert status==503 and mismatch.web("/tool-calls")[0]==404
            meter_only=fixture.Site("meter-only",root/"meter-only",processes,binaries,meter_statistics=True)
            old_receiver=fixture.Mcp(meter_only,GUEST)
            old_receiver.command("ls /")
            assert count(meter_only)==0
            # Explicit FHS read flags coexist independently with admission counts.
            # One externally accepted layout call counts once, not its internal
            # canonical operation; unauthorized and disabled routes stay denied.
            mixed=fixture.Site("layout-counting",root/"layout-counting",processes,binaries,
                statistics=True,filesystem_layout_read=True,filesystem_layout_file_read=True)
            mix_owner,mix_guest=fixture.Mcp(mixed,OWNER),fixture.Mcp(mixed,GUEST)
            mixed.start_publishers(mix_owner)
            baseline=count(mixed)
            layout=mix_owner.structured("layout")
            assert layout["active"]=="legacy" and layout["read_only_projection"]["operations"]==["ls","stat","read"]
            projected=mix_owner.structured("layout read "+json.dumps({"schema":2,"view":"fhs","op":"ls","path":"/mnt/light/docs"}))
            assert projected["path"]=="/mnt/light/docs"
            denied=mix_guest.command("layout read "+json.dumps({"schema":2,"view":"fhs","op":"ls","path":"/home/"+fixture.OWNER_NAME+"/light/docs"}))
            assert denied.get("isError") is True
            assert count(mixed)==baseline+3
            assert mix_owner.read("/_hosts/light/docs/shared/report.txt")==fixture.REPORT
            assert count(mixed)==baseline+4
            # Turning only FHS on does not activate the independent stats.
            layout_only=fixture.Site("layout-only",root/"layout-only",processes,binaries,
                filesystem_layout_read=True,filesystem_layout_file_read=True)
            legacy=fixture.Mcp(layout_only,OWNER)
            assert legacy.structured("layout")["read_only_projection"]["operations"]==["ls","stat","read"]
            assert layout_only.web("/tool-calls")[0]==404
            print("PASS mixed FHS read-only flags and statistics: external-only counts, owner/guest scope, legacy access, flags remain independent")
            print("PASS real receiver/Meter: admitted requests, exclusions, concurrent counts, subject/admin isolation, durable replay, public aggregate, default-off")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    for name in ("ssmcp","ssmcpd","meter"):
        parser.add_argument("--"+name, default=os.environ.get(name.upper()+"_BIN"))
    args=parser.parse_args()
    run({name:fixture.binary(getattr(args,name),name) for name in ("ssmcp","ssmcpd","meter")})
