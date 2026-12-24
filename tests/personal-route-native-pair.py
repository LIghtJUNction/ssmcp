import json,os,sys,tempfile,subprocess,re,socket,struct,time
from pathlib import Path
from urllib.parse import urlencode,urlsplit
# Usage: python3 tests/personal-route-native-pair.py METER_BINARY SSMCP_LIB_TEST_EXE METER_SOURCE
sys.path.insert(0,str(Path(sys.argv[3]).resolve()/"tests"))
from personal_route_registration import ORIGIN,raw_token
from mount_browser import Meter,signed_cookie
meter=Path(sys.argv[1]);publisher=Path(sys.argv[2]);keys={name:os.urandom(32).hex() for name in ("MOUNT_TEST_SESSION","MOUNT_TEST_RECEIVER","MOUNT_TEST_INTERNAL","MOUNT_TEST_GITHUB")}
with tempfile.TemporaryDirectory(prefix="paired-native-route-") as tmp:
    base=Path(tmp);state=base/"publisher";state.mkdir(mode=0o700);(state/"source").mkdir()
    def phase(name,device="fixture",init=False):
        output=state/"result.json"
        output.unlink(missing_ok=True)
        env=dict(os.environ,SSMCP_PERSONAL_ROUTE_FIXTURE=str(state),SSMCP_PERSONAL_ROUTE_PHASE=name,SSMCP_PERSONAL_ROUTE_DEVICE=device)
        if init:env["SSMCP_PERSONAL_ROUTE_INIT"]="yes"
        else:env.pop("SSMCP_PERSONAL_ROUTE_INIT",None)
        p=subprocess.run([publisher,"--exact","publisher_oauth::route_identity::tests::paired_meter_fixture","--nocapture"],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        assert p.returncode==0,(p.stdout.decode(),p.stderr.decode())
        assert output.is_file(),p.stdout.decode()
        return json.loads(output.read_text())
    mount=phase("key",init=True)["mount_key"]
    site=Meter(meter,base/"meter",ORIGIN,keys,personal_routes=True)
    try:
        owner=signed_cookie(keys["MOUNT_TEST_SESSION"],"gh-web1","github-123")
        assert site.request("/account",owner)[0]==200
        assert site.request("/account/settings/name",owner,method="POST",body=urlencode({"name":"fixture-owner"}),origin=ORIGIN)[0]==303
        resource=ORIGIN+"/tunnel/fixture-owner"
        token=raw_token(keys["MOUNT_TEST_RECEIVER"],"123","publish",resource)
        lease=dict(connection=os.urandom(16).hex(),channels=2,device="fixture",declared_targets={"/docs":mount},legacy_devices=["default"])
        receiver_env=dict(os.environ,**keys,SSMCP_PERSONAL_ROUTE_RECEIVER_FIXTURE=str(state),
            SSMCP_PERSONAL_ROUTE_TEST_METER=f"127.0.0.1:{site.port}",SSMCP_PERSONAL_ROUTE_TEST_BEARER=token)
        receiver=subprocess.Popen([publisher,"--exact","tunnel::server::personal_route::tests::paired_meter_receiver_fixture","--nocapture"],
            env=receiver_env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        socket_path=state/"receiver.sock"
        for _ in range(100):
            if socket_path.exists():break
            if receiver.poll() is not None:raise AssertionError(receiver.communicate())
            time.sleep(.05)
        assert socket_path.exists()
        def recv_exact(channel,n):
            result=b""
            while len(result)<n:
                data=channel.recv(n-len(result))
                if not data:raise AssertionError("receiver fixture closed")
                result+=data
            return result
        def command(value):
            encoded=json.dumps(value).encode()
            with socket.socket(socket.AF_UNIX) as channel:
                channel.settimeout(10)
                channel.connect(str(socket_path))
                channel.sendall(struct.pack(">I",len(encoded))+encoded)
                result=json.loads(recv_exact(channel,struct.unpack(">I",recv_exact(channel,4))[0]))
            return result
        def call(request,snap=lease):
            result=command(dict(kind="call",declared=snap["declared_targets"],operation=request))
            return result["status"],result.get("data")
        def prove(snap):
            status,offer=call(dict(op="issue",target="/docs"),snap);assert status==200,(status,offer)
            (state/"offer.json").write_text(json.dumps(offer))
            proof=phase("proof",snap["device"])
            assert proof["manifest"]["mount_key"]==snap["declared_targets"]["/docs"]
            assert proof["manifest"]["device"]==snap["device"]
            status,reply=call(dict(op="submit",**proof),snap);assert status==200,(status,reply)
            return proof["nonce"],reply,proof["manifest"]
        def confirm(reply):
            path=urlsplit(reply["review_url"]).path
            status,_,html=site.request(path,owner);assert status==200
            fields={"csrf":re.search(r'name="csrf" value="([^"]+)"',html)[1],"receipt":re.search(r'name="receipt" value="([^"]+)"',html)[1],"confirm":"yes"}
            assert site.request(path,owner,method="POST",body=urlencode(fields),origin=ORIGIN)[0]==200
        def remember(result,device):
            (state/"commit.json").write_text(json.dumps(result))
            assert phase("remember",device)["remembered"]
        nonce,reply,manifest=prove(lease)
        assert reply["review_required"] and manifest["route_id"] is None
        assert call(dict(op="commit",nonce=nonce),lease)==(200,{"pending_owner":True})
        confirm(reply)
        status,result=call(dict(op="commit",nonce=nonce),lease);assert status==200
        # Simulate a lost commit response before the publisher persisted its
        # returned route ID. A fresh actual signer proof recovers the exact
        # existing registration, no reapproval and no new durable write.
        route=result["route_id"]
        nonce,reply,manifest=prove(lease)
        assert manifest["route_id"] is None and reply["recovery_available"]
        assert call(dict(op="commit",nonce=nonce),lease)==(200,{"recovery_required":True})
        status,result=call(dict(op="recover",nonce=nonce),lease)
        assert status==200 and result["route_id"]==route
        remember(result,"fixture")
        # The actual native signer reopens persisted key and mount under new process/lease/device.
        assert phase("key","renamed")["mount_key"]==mount
        assert command(dict(kind="reconnect",device="renamed"))["status"]==200
        renamed=dict(lease,connection=os.urandom(16).hex(),device="renamed")
        nonce,reply,manifest=prove(renamed)
        assert not reply["review_required"] and manifest["route_id"]==route
        status,result=call(dict(op="commit",nonce=nonce),renamed);assert status==200 and result["route_id"]==route
        remember(result,"renamed")
        # Physical source replacement on same declared target, after proof.
        nonce,reply,_=prove(renamed)
        (state/"source").rename(state/"old-source");(state/"source").mkdir()
        replacement_key=phase("key","renamed")["mount_key"]
        assert replacement_key!=mount
        replaced=dict(renamed,declared_targets={"/docs":replacement_key})
        assert call(dict(op="commit",nonce=nonce),replaced)[0]==403
        assert call(dict(op="commit",nonce=nonce),renamed)[0]==404
        nonce,reply,manifest=prove(replaced)
        assert manifest["route_id"] is None and reply["review_required"]
        confirm(reply)
        assert call(dict(op="commit",nonce=nonce),replaced)[0]==403
        registry=json.loads((base/"meter/state/personal-route-registry.json").read_text())
        assert list(registry["routes"])==[route] and registry["aliases"]=={}
        assert command(dict(kind="stop"))["status"]==200
        out,err=receiver.communicate(timeout=10)
        assert receiver.returncode==0,(out.decode(),err.decode())
        print("PASS actual SSMCP native directory signer + receiver Meter HTTP client/live-generation guard + Meter owner review; scoped auth, reconnect/rename, real source replacement, no alias/access grant.")
    finally:
        if "receiver" in locals() and receiver.poll() is None:
            receiver.terminate();receiver.wait(timeout=5)
        site.close()
