#!/usr/bin/env python3
"""Two independent consumer accounts through one real loopback SSMCP relay."""
import argparse
import base64
import hashlib
import contextlib
from concurrent.futures import ThreadPoolExecutor
import http.client
import http.server
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.parse

fixture = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))
oauth = fixture["oauth_fixture"]


class Issuer(http.server.BaseHTTPRequestHandler):
    """Test-only device authorization issuer; the actual relay verifies tokens."""
    def log_message(self, *_):
        pass

    def reply(self, code, value):
        body = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        site = self.server.origin
        if self.path == "/.well-known/oauth-protected-resource/mcp":
            issuer = site + "/" if not self.server.wrong_issuer else "https://wrong.example/"
            return self.reply(200, {"resource": site + "/mcp", "authorization_servers": [issuer]})
        if self.path == "/.well-known/oauth-authorization-server":
            return self.reply(200, {
                "issuer": site + "/", "authorization_endpoint": site + "/authorize",
                "token_endpoint": site + "/token", "registration_endpoint": site + "/register",
                "device_authorization_endpoint": site + "/device",
            })
        return self.reply(404, {})

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        server = self.server
        with server.lock:
            if self.path == "/register":
                name = "test-client-" + os.urandom(8).hex()
                server.clients[name] = server.selected
                return self.reply(200, {"client_id": name})
            form = dict(urllib.parse.parse_qsl(raw.decode()))
            client = form.get("client_id")
            if client not in server.clients or form.get("resource") != server.origin + "/mcp":
                return self.reply(400, {"error": "invalid_client"})
            if self.path == "/device" and form.get("scope") == "mcp":
                code = os.urandom(32).hex()
                server.devices[code] = client
                return self.reply(200, {
                    "device_code": code, "user_code": "TEST-" + code[:6],
                    "verification_uri": server.origin + "/activate",
                    "expires_in": 30, "interval": 1,
                })
            if self.path != "/token":
                return self.reply(404, {})
            grant = form.get("grant_type")
            if grant == "urn:ietf:params:oauth:grant-type:device_code":
                if server.devices.pop(form.get("device_code"), None) != client:
                    return self.reply(400, {"error": "invalid_grant"})
                subject = server.clients[client]
            elif grant == "refresh_token":
                if server.refresh.get(form.get("refresh_token")) != client:
                    return self.reply(400, {"error": "invalid_grant"})
                server.refreshes += 1
                subject = server.refresh_subject or server.clients[client]
            else:
                return self.reply(400, {"error": "invalid_grant"})
            token_resource = server.origin + ("/wrong-audience" if server.wrong_audience else "/mcp")
            access = oauth(server.secret, subject, "mcp", token_resource)
            refresh = "fixture-refresh-" + os.urandom(32).hex()
            server.refresh[refresh] = client
            return self.reply(200, {"access_token": access, "refresh_token": refresh,
                                    "token_type": "Bearer", "expires_in": 600})


def verify(client, daemon, root):
    front_port, backend_port = fixture["reserve_ports"](2)
    origin = f"https://localhost:{front_port}"
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                    "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE",
                    "-keyout", key, "-out", cert], check=True, capture_output=True)
    secret = os.urandom(32).hex()
    state, home, config_dir = (root / name for name in ("state", "home", "config"))
    for directory in (state, home, config_dir):
        directory.mkdir(mode=0o700)
    env = dict(os.environ, XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(config_dir),
               HOME=str(home), USERPROFILE=str(home), SSMCP_TEST_NO_BROWSER="1")
    for name in ("SSMCP_ENV_LOADED", "SSMCP_TOKEN_KEY"):
        env.pop(name, None)
    server = root / "server.toml"
    server.write_text(f'[server]\nlisten="127.0.0.1:{backend_port}"\ncert="cert.pem"\nkey="key.pem"\ntoken_key_env="SSMCP_TOKEN_KEY"\npublic_url="{origin}"\n')
    for sub in ("1", "2"):
        fixture["seed_publisher"](state, secret, sub, origin, "github-" + sub, cert)
    profiles = ["personal", "work"]
    targets = ["github-1@localhost", "github-2@localhost"]
    def settings(path, device, names=profiles):
        text = f'publisher_name="{device}"\n[background]\ntargets={json.dumps(targets)}\n'
        for i, target in enumerate(targets):
            files = root / (device + "-" + str(i))
            files.mkdir(exist_ok=True)
            if device == "source":
                (files / "file.bin").write_bytes(f"account-{i}".encode())
            text += (f'[hosts.{json.dumps(target)}]\nserver_port={front_port}\nca_file="cert.pem"\n'
                     f'tunnel_connect={{address="127.0.0.1:{backend_port}"}}\n'
                     + (f'consumer_profile="{names[i]}"\n' if names[i] else "")
                     + f'[hosts.{json.dumps(target)}.mounts]\n"/files"={{source={json.dumps(str(files))},mode="0700"}}\n')
        path.write_text(text)
        return path
    source = settings(root / "source.toml", "source")
    destination = settings(root / "destination.toml", "destination")
    def cli(*args, config=source, ok=True):
        result = subprocess.run([client, "-F", config, *args], env=env, capture_output=True,
                                text=True, timeout=45)
        assert (result.returncode == 0) == ok, (args, result.returncode, result.stdout, result.stderr)
        assert all(secret not in result.stdout + result.stderr for secret in ("fixture-refresh-", "gh-oauth1.")), "credential leaked"
        return result
    def list_profiles():
        return {row["consumer_profile"]: row for row in json.loads(cli("route","list","--json").stdout)}
    def record(profile):
        info = list_profiles()[profile]
        return state / "ssmcp" / "consumer-v1" / (info["id"] + ".json")
    def expire(path):
        data = json.loads(path.read_text())
        data["expires"] = 0
        path.write_text(json.dumps(data))
        path.chmod(0o600)
    tls = ssl.create_default_context(cafile=cert)
    def request(method, token, pin=None, path="/mcp"):
        headers = {"Authorization": "Bearer " + token}
        if pin: headers["SSMCP-Account-Identity"] = pin
        with contextlib.closing(http.client.HTTPSConnection("localhost", backend_port,
                                    timeout=10, context=tls)) as connection:
            connection.request(method, path, headers=headers)
            with connection.getresponse() as response:
                response.read()
                return response.status, dict((k.lower(),v) for k,v in response.getheaders())
    with contextlib.ExitStack() as stack:
        issuer = http.server.ThreadingHTTPServer(("127.0.0.1", front_port), Issuer)
        issuer.origin, issuer.secret, issuer.selected = origin, secret, "1"
        issuer.clients, issuer.devices, issuer.refresh, issuer.lock = {}, {}, {}, threading.Lock()
        issuer.refreshes, issuer.refresh_subject, issuer.wrong_audience, issuer.wrong_issuer = 0, None, False, False
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        issuer.socket = context.wrap_socket(issuer.socket, server_side=True)
        thread = threading.Thread(target=issuer.serve_forever, daemon=True)
        thread.start()
        stack.callback(issuer.server_close)
        stack.callback(thread.join, 3)
        stack.callback(issuer.shutdown)
        relay, _ = stack.enter_context(fixture["running"]([daemon, "-F", server], dict(env, SSMCP_TOKEN_KEY=secret)))
        fixture["wait_for_listener"](relay, backend_port)
        assert list_profiles() == {}
        cli("route", "login", targets[0], "--device-code")
        issuer.selected = "2"
        cli("route", "login", targets[1], "--device-code")
        rows = list_profiles()
        assert set(rows) == set(profiles)
        personal, work = rows["personal"]["consumer_identity"], rows["work"]["consumer_identity"]
        assert personal != work and all(len(x) == 43 for x in (personal, work))
        first, second = record("personal"), record("work")
        before_first, before_second = first.read_bytes(), second.read_bytes()
        first_token, second_token = (json.loads(x)["access_token"] for x in (before_first, before_second))
        for token, identity in [(first_token, personal), (second_token, work)]:
            status, headers = request("HEAD", token)
            assert status == 204 and headers["ssmcp-account-identity"] == identity
            assert headers["cache-control"] == "no-store" and token not in str(headers)
        for token in ("invalid", oauth(secret, "1", "publish", origin+"/tunnel/github-1"),
                      oauth(secret, "1", "mcp", origin+"/different")):
            status, headers = request("HEAD", token)
            assert status == 401 and "ssmcp-account-identity" not in headers
        status, headers = request("HEAD", first_token, work)
        assert status == 403 and "ssmcp-account-identity" not in headers
        assert request("POST", second_token, personal)[0] == 403
        print("PASS TLS verified account fingerprints, wrong scope/audience/token and pin rejected")
        # Browser accidentally approves the previous account in a new slot.
        duplicate = settings(root / "duplicate.toml", "source", ["duplicate", "work"])
        issuer.selected = "2"
        cli("route", "login", targets[0], "--device-code", config=duplicate, ok=False)
        assert first.read_bytes() == before_first and second.read_bytes() == before_second
        assert set(list_profiles()) == set(profiles)
        issuer.wrong_audience = True
        cli("route", "login", targets[0], "--device-code", config=duplicate, ok=False)
        issuer.wrong_audience = False
        issuer.wrong_issuer = True
        cli("route", "login", targets[0], "--device-code", config=duplicate, ok=False)
        issuer.wrong_issuer = False
        print("PASS duplicate authenticated identity, wrong audience and issuer fail closed")
        expire(first)
        issuer.refresh_subject = "2"
        bad_snapshot = first.read_bytes()
        cli("route", "login", targets[0], "--device-code", ok=False)
        assert first.read_bytes() == bad_snapshot and second.read_bytes() == before_second
        issuer.refresh_subject = None
        cli("route", "login", targets[0], "--device-code")
        assert json.loads(first.read_bytes())["consumer_identity"] == personal
        assert first.read_bytes() != before_first and second.read_bytes() == before_second
        assert issuer.refreshes == 2
        print("PASS independent refresh; wrong subject never overwrites saved grant")
        # Two accounts may refresh concurrently, and two requests for one
        # account must share the same per-slot refresh lock.
        expire(first); expire(second)
        with ThreadPoolExecutor(max_workers=3) as pool:
            jobs = [pool.submit(cli, "route", "login", target, "--device-code")
                    for target in (targets[0],targets[1],targets[0])]
            for job in jobs: job.result()
        assert issuer.refreshes == 4
        assert list_profiles()["personal"]["consumer_identity"] == personal
        assert list_profiles()["work"]["consumer_identity"] == work
        before_second = second.read_bytes()
        downgraded = root/"downgraded.toml"
        downgraded.write_text(source.read_text().replace(f'127.0.0.1:{backend_port}',f'127.0.0.1:{front_port}'))
        snapshot = first.read_bytes()
        failure = cli("route","login",targets[0],"--device-code",config=downgraded,ok=False)
        assert "cannot verify" in failure.stderr and first.read_bytes()==snapshot
        print("PASS parallel independent refresh and same-slot single refresh; missing receiver identity support fails closed")
        publishers = []
        for path in (source, destination):
            publisher, _ = stack.enter_context(fixture["running"]([client, "-F", path, "--background"], env))
            publishers.append(publisher)
        def account_connection():
            return fixture["oauth_fixture_connection"](http.client.HTTPSConnection("localhost", backend_port,
                                                        timeout=10, context=tls), secret, origin)
        for publisher, device in zip(publishers, ("source", "destination")):
            for sub in ("1", "2"):
                fixture["wait_for_publisher"](account_connection, publisher, f"fixture-oauth:{sub}",
                                              f"/mcp/_users/me/{device}", wait_seconds=15)
        src, dst = "/_users/me/source/files/file.bin", "/_users/me/destination/files/file.bin"
        # Each batch uses the original authenticated MCP session's account.
        # Same publisher names across accounts must never combine their files.
        with contextlib.closing(fixture["Meta"](account_connection, "fixture-oauth:1")) as alice, contextlib.closing(fixture["Meta"](account_connection, "fixture-oauth:2")) as bob:
            def batch(meta, *commands):
                return meta.shell("batch " + json.dumps({"commands": commands}))
            for meta, expected in ((alice, "account-0"), (bob, "account-1")):
                commands = ("stat " + src, "read " + src, "ls /_users/me/destination/files")
                before = meta.next_id
                individual = [meta.structured(command) for command in commands]
                assert meta.next_id - before == 3
                before = meta.next_id
                result = batch(meta, *commands)
                assert meta.next_id - before == 1
                assert result.get("isError") is False, result
                data = result["structuredContent"]
                assert data["attempted"] == 3 and data["remaining"] == 0, data
                assert [row["result"]["structuredContent"] for row in data["results"]] == individual
                assert data["results"][1]["result"]["structuredContent"]["text"] == expected
            new_file = "/_users/me/destination/files/batch-proof.txt"
            create = "create " + json.dumps({"path": new_file, "text": "alice only"})
            result = batch(alice, create, "read " + new_file)
            assert result.get("isError") is False, result
            assert (root/"destination-0"/"batch-proof.txt").read_text() == "alice only"
            assert not (root/"destination-1"/"batch-proof.txt").exists()
            result = batch(alice, "read " + new_file, create,
                           "write " + json.dumps({"path":new_file,"text":"must not run"}))
            assert result.get("isError") is True and result["structuredContent"]["attempted"] == 2, result
            assert result["structuredContent"]["remaining"] == 1
            assert (root/"destination-0"/"batch-proof.txt").read_text() == "alice only"
            result = batch(bob, "read " + new_file, "read " + src)
            assert result.get("isError") is True and result["structuredContent"]["attempted"] == 1, result
            assert result["structuredContent"]["remaining"] == 1
            # Revoke permission between two batches even on the existing session.
            (root/"destination-0"/"batch-proof.txt").chmod(0o200)
            result = batch(alice, "stat " + new_file, "read " + new_file, "read " + src)
            assert result.get("isError") is True and result["structuredContent"]["remaining"] >= 1, result
            (root/"destination-0"/"batch-proof.txt").chmod(0o600)
            # Reject cross-account and human actions before any stage runs.
            for invalid in (
                "read /_users/other/~source/files/file.bin", "human {}",
                "read " + json.dumps({"path":"/bad\x00path"}),
                "read " + json.dumps({"path":"/bad\npath"}),
                "read " + json.dumps({"path":"/bad\\path"}),
                "read /" + "a" * 4096,
                'read {"path":"/valid","path":"/other"}',
                'read {"path":"/valid","target":"/other"}',
                'stat {"path":"/valid","offset":1}',
                "read /_users/me/destination/_teams/secret",
                'write {"path":"/valid","base64":"not valid *"}',
                'read {"path":"/valid","limit":0}',
                'read {"path":"/valid","limit":262145}',
                'edit {"path":"/valid","old_text":"","new_text":"new"}',
                "read /valid:bad",
                "read /docs/.ssmcp-edit-boundary",

            ):
                rejected = batch(alice, "write " + json.dumps({"path":new_file,"text":"must not run"}), invalid)
                assert rejected.get("isError") is True, rejected
                assert (root/"destination-0"/"batch-proof.txt").read_text() == "alice only"
            # A valid saved context and narrowed root cannot rebase batch paths.
            saved = alice.structured("cd /_users/me/source/files")["context"]
            bad = alice.shell("resume " + saved + " batch " + json.dumps({"commands":["stat /"]}))
            assert bad.get("isError") is True, bad
            bob_bad = bob.shell("resume " + saved + " batch " + json.dumps({"commands":["stat /"]}))
            assert bob_bad.get("isError") is True, bob_bad
            narrowed = alice.structured("chroot /files")
            assert narrowed["root"] != "/", narrowed
            rejected = batch(alice, "stat /")
            assert rejected.get("isError") is True, rejected
            assert batch(bob, "read " + src)["structuredContent"]["results"][0]["result"]["structuredContent"]["text"] == "account-1"
        print("PASS real MCP batches: 3 separate calls -> 1 identical-results call per account; stop on denial and no-overwrite; reject human and cross-account actions")
        route = json.loads(cli("route", src, dst, ok=False).stdout)
        assert route["selected"] is None and all(row["eligible"] for row in route["candidates"])
        assert "--via" in route["reason"]
        cli("transfer", src, dst, ok=False)
        for i, target in enumerate(targets):
            selected = json.loads(cli("route",src,dst,"--via",target).stdout)
            assert selected["selected"] == target
        cli("transfer",src,dst,"--via",targets[0])
        deadline = time.monotonic()+12
        while not (root/"destination-0"/"file.bin").exists() and time.monotonic()<deadline:
            time.sleep(.1)
        assert (root/"destination-0"/"file.bin").read_bytes()==b"account-0"
        assert not (root/"destination-1"/"file.bin").exists()
        print("PASS one relay / same device names: ambiguous transfer blocked, explicit --via copies only selected account")
        cli("route","logout",targets[0])
        assert list_profiles()["personal"]["status"]=="logged_out"
        assert second.read_bytes() == before_second and list_profiles()["work"]["status"]=="saved"
        cli("route",src,dst,"--via",targets[0],ok=False)
        cli("route",src,dst,"--via",targets[1])
        result = json.loads(cli("route",src,dst,ok=False).stdout)
        assert result["selected"] is None and "--via" in result["reason"]
        assert sum(row["eligible"] for row in result["candidates"]) == 1
        cli("transfer",src,dst,ok=False)
        # Logged-out slot retains verified identity, so a wrong browser account cannot replace it.
        issuer.selected = "2"
        cli("route","login",targets[0],"--device-code",ok=False)
        assert list_profiles()["personal"]["status"]=="logged_out"
        issuer.selected = "1"
        cli("route","login",targets[0],"--device-code")
        assert list_profiles()["personal"]["consumer_identity"]==personal
        legacy = settings(root/"legacy.toml","source",[None,None])
        cli("route","login",targets[0],"--device-code",config=legacy,ok=False)
        assert len(list((state/"ssmcp"/"oauth").glob("*.json")))==2, "publisher grants changed"
        print("PASS independent consumer logout/relogin, legacy same-relay ambiguity rejected, publisher grants unchanged")
        # A pre-existing, unannotated legacy root credential stays in its exact
        # original location; named profiles were never copied from this grant.
        publisher_files = {p: p.read_bytes() for p in (state/"ssmcp"/"oauth").glob("*.json")}
        named_files = {p: p.read_bytes() for p in (state/"ssmcp"/"consumer-v1").glob("*.json")}
        legacy_unique = root/"legacy-unique.toml"
        legacy_unique.write_text(legacy.read_text().replace(json.dumps(targets),json.dumps(targets[:1])))
        old_resource = origin+"/mcp"
        old_id = base64.urlsafe_b64encode(hashlib.sha256(old_resource.encode()).digest()).decode().rstrip("=")
        old_file = state/"ssmcp"/"oauth"/(old_id+".json")
        old_token = oauth(secret,"1","mcp",old_resource)
        old_file.write_text(json.dumps({"client_id":"legacy","refresh_token":"legacy","access_token":old_token,
                                        "expires":int(time.time())+600}))
        old_file.chmod(0o600)
        cli("route","login",targets[0],config=legacy_unique)
        assert json.loads(old_file.read_bytes())["access_token"] == old_token
        assert list_profiles()["default"]["consumer_identity"] is None
        cli("route","logout",targets[0],config=legacy_unique)
        assert list_profiles()["default"]["status"]=="logged_out"
        assert all(p.read_bytes()==saved for p,saved in publisher_files.items())
        assert all(p.read_bytes()==saved for p,saved in named_files.items())
        print("PASS legacy default exact credential retained, logout isolated from named and publisher grants")


def verify_meter(daemon, meter, root):
    """Optional real hosted receiver policy gate; no production account."""
    tls_port, meter_port = fixture["reserve_ports"](2)
    origin = f"https://localhost:{tls_port}"
    cert, key = root/"cert.pem", root/"key.pem"
    subprocess.run(["openssl","req","-x509","-newkey","ec","-pkeyopt","ec_paramgen_curve:P-256",
                    "-nodes","-days","1","-subj","/CN=localhost","-addext","subjectAltName=DNS:localhost",
                    "-addext","basicConstraints=critical,CA:FALSE","-keyout",key,"-out",cert],
                   check=True,capture_output=True)
    meter_state=root/"meter-data"; meter_state.mkdir(mode=0o700)
    meter_settings=root/"meter.toml"
    meter_settings.write_text(f"""
listen = "127.0.0.1:{meter_port}"
public_url = "{origin}"
state_dir = {json.dumps(str(meter_state))}
session_key_env = "METER_SESSION_KEY"
receiver_key_env = "SSMCP_TOKEN_KEY"
metering_key_env = "METER_INTERNAL_KEY"
banned_github_ids = [456]
admin_github_ids = [123]
[oauth.github]
client_id = "fixture-client"
client_secret_env = "METER_GITHUB_SECRET"
redirect_uri = "{origin}/oauth/callback/github"
""")
    settings=root/"server.toml"
    settings.write_text(f"""
[server]
listen = "127.0.0.1:{tls_port}"
cert = "cert.pem"
key = "key.pem"
token_key_env = "SSMCP_TOKEN_KEY"
public_url = "{origin}"
[meter]
listen = "127.0.0.1:{meter_port}"
key_env = "METER_INTERNAL_KEY"
public_url = "{origin}"
""")
    secret=os.urandom(32).hex()
    env=dict(os.environ,SSMCP_TOKEN_KEY=secret,METER_SESSION_KEY=os.urandom(32).hex(),
             METER_INTERNAL_KEY=os.urandom(32).hex(),METER_GITHUB_SECRET="fixture-secret")
    ctx=ssl.create_default_context(cafile=cert)
    def request(subject, expected=None):
        token=oauth(secret,subject,"mcp",origin+"/mcp")
        headers={"Authorization":"Bearer "+token}
        if expected: headers["SSMCP-Account-Identity"]=expected
        with contextlib.closing(http.client.HTTPSConnection("localhost",tls_port,context=ctx,timeout=7)) as conn:
            conn.request("HEAD","/mcp",headers=headers)
            with conn.getresponse() as response:
                return response.status, response.getheader("SSMCP-Account-Identity"),response.getheader("Cache-Control")
    with fixture["running"]([meter,meter_settings],env) as (billing,_):
        fixture["wait_for_listener"](billing,meter_port)
        with fixture["running"]([daemon,"-F",settings],env) as (receiver,_):
            fixture["wait_for_listener"](receiver,tls_port)
            a,alice,cached=request("123")
            b,bob,_=request("789")
            assert a==b==204 and alice!=bob and cached=="no-store"
            assert request("123",bob)[:2]==(403,None)
            denied,identity,_=request("456")
            assert denied in (401,403) and identity is None
    print("PASS real Meter policy: two verified accounts isolated, banned account cannot obtain identity")

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir",type=Path,required=True)
    parser.add_argument("--meter",type=Path,help="optional real hosted Meter binary")
    args = parser.parse_args()
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="ssmcp-consumer-profiles-") as directory:
        verify(args.bin_dir.resolve()/("ssmcp"+suffix),args.bin_dir.resolve()/("ssmcpd"+suffix),Path(directory))
    if args.meter:
        with tempfile.TemporaryDirectory(prefix="ssmcp-consumer-meter-") as directory:
            verify_meter(args.bin_dir.resolve()/("ssmcpd"+suffix),args.meter.resolve(),Path(directory))
    print("PASS same-relay consumer account profiles end-to-end")

if __name__=="__main__":
    main()
