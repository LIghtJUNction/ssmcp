#!/usr/bin/env python3
"""Verify WAG with real Meter, SSMCPD and SSMCP using isolated loopback fixtures.

Uses only Python's standard library and openssl. Generated signing keys, private
configuration and account state are removed with the temporary fixture. No
production credentials, providers, payment endpoints or user mounts are used.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import importlib.util
import json
import os
import runpy
from pathlib import Path
import sys
import tempfile
import time
from urllib.parse import urlsplit


spec = importlib.util.spec_from_file_location("access_fixture", Path(__file__).with_name("resource-access-e2e.py"))
fx = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fx)
GRANT = "urn:ietf:params:oauth:grant-type:jwt-bearer"
PROFILE = "urn:ietf:params:oauth:grant-profile:wag"
ISSUER = "https://identity.example.test/agents"


def ec_signature(der):
    """Decode OpenSSL's DER ECDSA signature to JOSE's fixed-width R || S."""
    def item(offset, tag):
        fx.require(der[offset] == tag, "invalid fixture signature encoding")
        length = der[offset + 1]
        offset += 2
        if length & 0x80:
            count = length & 0x7f
            length = int.from_bytes(der[offset:offset + count], "big")
            offset += count
        return der[offset:offset + length], offset + length
    sequence, end = item(0, 0x30)
    fx.require(end == len(der), "trailing fixture signature data")
    offset = len(der) - len(sequence)
    r, offset = item(offset, 2)
    s, offset = item(offset, 2)
    fx.require(offset == len(der), "trailing signature integer")
    return int.from_bytes(r, "big").to_bytes(32, "big") + int.from_bytes(s, "big").to_bytes(32, "big")


class Provider:
    def __init__(self, site):
        self.site = site
        self.key = site.root / "workload-signing.pem"
        fx.run_checked(["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", self.key])
        self.key.chmod(0o600)
        der = fx.run_checked(["openssl", "pkey", "-in", self.key, "-pubout", "-outform", "DER"])
        point = der[-65:]
        fx.require(point[0] == 4, "expected an uncompressed P-256 public key")
        self.jwks = site.root / "trusted-jwks.json"
        fx.private_text(self.jwks, json.dumps({"keys": [{"kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "key_ops": ["verify"], "kid": "fixture-key", "x": fx.b64(point[1:33]), "y": fx.b64(point[33:])}]}))
        self.config = site.root / "wag.toml"
        self.policy()

    def policy(self, denied=(), disabled=False, operations=None, overlap=False, tools=False, upload=False):
        operations = operations or ["read", "list", "inspect", "traverse"]
        sections = []
        for registration, tenant in [("acme", "acme"), ("beta", "acme" if overlap else "beta")]:
            sections.append(f'''[[providers]]
id = {json.dumps(registration)}
issuer = {json.dumps(ISSUER)}
owner = {json.dumps(fx.OWNER)}
resources = [{json.dumps(self.site.origin + '/mcp')}]
jwks_file = {json.dumps(str(self.jwks))}
allowed_algorithms = ["ES256"]
required_claims = {{ tenant = {json.dumps(tenant)}, workspace = "support" }}
denied_subjects = {json.dumps(list(denied))}
disabled = {str(disabled).lower()}
max_assertion_lifetime_seconds = 600
access_token_lifetime_seconds = 300
[[providers.permissions]]
device = "light"
path = "/docs/shared/report.txt"
operations = {json.dumps(operations)}
''')
            if upload:
                sections.append('''[[providers.permissions]]
device = "light"
path = "/docs/shared"
operations = ["create", "traverse"]
''')
            if tools:
                sections.append('''[[providers.permissions]]
device = "light"
path = "/third-party/shell"
operations = ["exec"]
''')
        temporary = self.config.with_suffix(".new")
        fx.private_text(temporary, "\n".join(sections))
        temporary.replace(self.config)

    def assertion(self, subject="agent/new", changes=None, omit=(), header=None, raw_payload=None):
        clock = int(time.time())
        claims = {"iss": ISSUER, "sub": subject, "aud": self.site.origin + self.site.issuer_path,
                  "iat": clock, "exp": clock + 120, "jti": os.urandom(16).hex(),
                  "tenant": "acme", "workspace": "support", "nickname": "Administrator"}
        claims.update(changes or {})
        for key in omit:
            claims.pop(key, None)
        jose = {"alg": "ES256", "typ": "oauth-wag+jwt", "kid": "fixture-key"}
        jose.update(header or {})
        payload = raw_payload if raw_payload is not None else json.dumps(claims, separators=(",", ":"))
        signed = fx.b64(json.dumps(jose).encode()) + "." + fx.b64(payload.encode())
        signature = fx.run_checked(["openssl", "dgst", "-sha256", "-sign", self.key], data=signed.encode())
        return signed + "." + fx.b64(ec_signature(signature))

    def exchange(self, assertion, **fields):
        form = {"grant_type": GRANT, "assertion": assertion, "resource": self.site.origin + "/mcp", "scope": "mcp"}
        form.update(fields)
        form = {key: value for key, value in form.items() if value is not None}
        status, headers, body = self.site.web("/oauth/token", method="POST", fields=form)
        return status, headers, json.loads(body)

    def token(self, subject="agent/new", **claims):
        assertion = self.assertion(subject, changes=claims)
        status, headers, reply = self.exchange(assertion)
        fx.require(status == 200, f"WAG exchange failed: {reply}")
        fx.require(reply["token_type"] == "Bearer" and 0 < reply["expires_in"] <= 120, "incorrect access token lifetime")
        fx.require("refresh_token" not in reply and reply["scope"] == "mcp", "WAG must not return refresh tokens or extra scopes")
        fx.require(headers.get("Cache-Control") == "no-store", "token response must not be cached")
        return reply["access_token"], assertion


def restart_meter(site, binaries):
    site.meter_process.terminate()
    site.meter_process.wait(timeout=5)
    site.meter_process = site.processes.start(site.label + "-meter-restart", [binaries["meter"], site.root / "meter.toml"], site.environment, site.root)
    site.processes.wait_listener(site.meter_process, site.meter_port)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("ssmcp", "ssmcpd", "meter"):
        parser.add_argument("--" + name, required=True)
    args = parser.parse_args()
    binaries = {name: fx.binary(getattr(args, name), name) for name in ("ssmcp", "ssmcpd", "meter")}
    checks = []
    with tempfile.TemporaryDirectory(prefix="ssmcp-wag-") as temporary:
        root = Path(temporary)
        processes = fx.Processes(root)
        try:
            site = fx.Site("wag", root / "site", processes, binaries)
            provider = Provider(site)
            config = site.root / "meter.toml"
            fx.private_text(config, 'wag_file = ' + json.dumps(str(provider.config)) + '\n' + config.read_text())
            restart_meter(site, binaries)
            status, _, body = site.web("/.well-known/oauth-authorization-server")
            metadata = json.loads(body)
            fx.require(status == 200 and GRANT in metadata["grant_types_supported"] and PROFILE in metadata["authorization_grant_profiles_supported"], "WAG discovery metadata missing")
            checks.append("WAG discovery advertises RFC 7523 grant and WAG profile")
            owner = fx.Mcp(site, fx.OWNER)
            site.start_publishers(owner)
            first, consumed = provider.token("agent/first")
            second, _ = provider.token("agent/second")
            fx.require(first != second, "dynamic agents received shared credentials")
            a, b = fx.Mcp(site, fx.OWNER, token=first), fx.Mcp(site, fx.OWNER, token=second)
            checks.append("previously unseen agents exchange without OAuth client registration")
            fx.require(a.read("/_users/alice-e2e/light/docs/shared/report.txt") == fx.REPORT, "allowed workload read failed")
            fx.require({entry["name"] for entry in a.structured("ls /_users/alice-e2e")["entries"]} == {"light"}, "workload saw an ungranted device")
            entries = a.structured("ls /_users/alice-e2e/light/docs/shared")["entries"]
            fx.require({entry["name"] for entry in entries} == {"report.txt"}, "workload listing exposed an ungranted sibling")
            fx.require(all(not entry.get("can_manage", True) for entry in entries), "workload was marked resource administrator")
            fx.denied(a.command("read /_users/alice-e2e/light/docs/shared/secret.txt"), "sibling read")
            fx.denied(a.command("read /_users/alice-e2e/default/docs/shared/report.txt"), "other device")
            fx.denied(a.command("read /_users/" + fx.GUEST_NAME + "/docs/shared/report.txt"), "other account")
            fx.denied(a.command('write {"path":"/_users/alice-e2e/light/docs/shared/report.txt","text":"changed"}'), "workload write")
            fx.denied(a.command('exec /_users/alice-e2e/light/tool {"args":[]}'), "ungranted tool")
            for command in ("ls /_teams", "ls /_users/@demo", "inbox",
                            'request {"path":"/_users/@demo/hello.txt","permissions":"r--"}',
                            'invite {"path":"/_users/alice-e2e/light/docs/shared/report.txt","user":"@demo"}',
                            'team {"kind":"create","team":"hidden"}'):
                fx.denied(a.command(command), "human collaboration with a workload grant")
            checks.append("workload credentials cannot manage collaboration or open team and demo paths")
            fx.denied(a.command('chmod {"path":"/_users/alice-e2e/light/docs","mode":"777"}'), "workload permission management")
            fx.require(site.call_count() == 0, "denied workload invoked a native tool")
            checks.append("real MCP enforces device/path/operation allowlists and blocks human administration")
            cross = site.request("POST", "/mcp", second, {"jsonrpc":"2.0","id":91,"method":"tools/list"}, a.session)
            fx.require(cross[0] == 404, "another workload reused a session")
            selected = a.structured("cd /_users/alice-e2e/light/docs/shared")
            context = selected.get("context")
            fx.require(context is not None, "saved context was not issued")
            fx.denied(b.command("resume " + context + " read report.txt"), "cross-agent saved context")
            wrong_audience = site.request("POST", "/mcp/_users/alice-e2e/light/docs", first, {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":fx.PROTOCOL,"capabilities":{}}})
            fx.require(wrong_audience[0] == 401, "access token escaped its resource audience")
            scoped_endpoint = "/mcp/_users/alice-e2e/light/docs"
            status, _, scoped_reply = provider.exchange(provider.assertion("agent/scoped"), resource=site.origin + scoped_endpoint)
            fx.require(status in (400, 403), "removed sub-MCP resource unexpectedly exchanged")
            checks.append("workload identity/session binding and root audience remain strict; sub-MCP resources are closed")
            renewed, _ = provider.token("agent/first")
            fx.require(renewed != a.token, "renewal did not issue a fresh token")
            a.token = renewed
            fx.require(a.rpc("tools/list")[0] == 200, "same workload lost its session after token renewal")
            resumed = a.command("resume " + context + " read report.txt")
            fx.require(resumed.get("isError") is not True and resumed.get("structuredContent", {}).get("text") == fx.REPORT, "same workload lost its saved context after renewal")
            checks.append("same workload token renewal preserves session/context within unchanged resource and policy")
            failures = [
                (provider.assertion(header={"typ":"JWT"}), {}, "invalid_grant"),
                (provider.assertion(header={"alg":"HS256"}), {}, "invalid_grant"),
                (provider.assertion(header={"jku":"https://untrusted.example/keys"}), {}, "invalid_grant"),
                (provider.assertion(changes={"iss":"https://untrusted.example"}), {}, "invalid_grant"),
                (provider.assertion(changes={"tenant":"rogue"}), {}, "invalid_grant"),
                (provider.assertion(omit=("tenant",)), {}, "invalid_grant"),
                (provider.assertion(changes={"workspace":"admin"}), {}, "invalid_grant"),
                (provider.assertion(changes={"aud":[site.origin,"https://other.example"]}), {}, "invalid_grant"),
                (provider.assertion(changes={"exp":int(time.time())-1,"iat":int(time.time())-120}), {}, "invalid_grant"),
                (provider.assertion(changes={"iat":int(time.time())+120,"exp":int(time.time())+180}), {}, "invalid_grant"),
                (provider.assertion(changes={"nbf":int(time.time())+120}), {}, "invalid_grant"),
                (provider.assertion(omit=("jti",)), {}, "invalid_grant"),
                (provider.assertion(), {"scope":"mcp publish"}, "invalid_scope"),
                (provider.assertion(changes={"scope":"publish"}), {}, "invalid_scope"),
                (provider.assertion(), {"resource":"https://other.example/mcp"}, "invalid_target"),
                (provider.assertion(), {"resource":None}, "invalid_target"),
                (consumed, {}, "invalid_grant"),
            ]
            for assertion, fields, expected in failures:
                status, _, reply = provider.exchange(assertion, **fields)
                fx.require(status == 400 and reply.get("error") == expected, f"expected {expected}, received {reply}")
            checks.append(f"{len(failures)} invalid type/key/issuer/tenant/time/scope/resource/replay exchanges rejected")
            provider.token("agent/single-array-audience", aud=[site.origin])
            repeated = provider.assertion("agent/concurrent")
            with ThreadPoolExecutor(max_workers=4) as pool:
                replies = list(pool.map(lambda _: provider.exchange(repeated)[0], range(8)))
            fx.require(replies.count(200) == 1 and replies.count(400) == 7, "concurrent assertion replay was accepted")
            checks.append("concurrent replay is atomically accepted once; singleton audience array interoperates")
            shared_id = os.urandom(16).hex()
            provider.token("agent/same", jti=shared_id, tenant="acme")
            provider.token("agent/same", jti=shared_id, tenant="beta")
            state = json.loads((site.root / "meter-state/wag-state.json").read_text())
            identities = {record["principal"] for record in state["grants"].values() if record["subject"] == "agent/same"}
            fx.require(len(identities) == 2, "shared-issuer tenants collided on subject or replay ID")
            checks.append("same sub/jti across trusted tenants have separate principals and replay records")
            restart_meter(site, binaries)
            fx.require(provider.exchange(consumed)[0] == 400, "restart forgot the consumed assertion")
            fx.require(b.read("/_users/alice-e2e/light/docs/shared/report.txt") == fx.REPORT, "restart lost an active workload grant")
            checks.append("replay rejection and active grants survive authorization-server restart")
            # The same owner ACL remains authoritative for workload access.
            resource = "/_users/alice-e2e/light/docs/shared/report.txt"
            fx.configure(owner, resource, mode="0400")
            provider.policy(operations=["read","list","inspect","traverse","write"])
            writer_token, _ = provider.token("agent/writer")
            writer = fx.Mcp(site, fx.OWNER, token=writer_token)
            fx.denied(writer.command('append {"path":"/_users/alice-e2e/light/docs/shared/report.txt","text":"changed"}'), "owner file without write permission")
            provider.policy()
            checks.append("file mode 0400 intersects workload write grants")
            provider.policy(tools=True)
            caller_token, _ = provider.token("agent/caller")
            caller = fx.Mcp(site, fx.OWNER, token=caller_token)
            result = caller.command('exec /_users/alice-e2e/light/third-party/shell {"text":"workload-tool-success"}')
            fx.require(result.get("isError") is not True and "workload-tool-success" in json.dumps(result),
                       "execute-only grant did not invoke the actual MCP file")
            fx.denied(caller.command('exec /_users/alice-e2e/light/third-party/other {"text":"must-not-run"}'),
                      "ungranted sibling executable")
            fx.denied(caller.command('read /_users/alice-e2e/light/third-party/shell'),
                      "execute-only workload reading the descriptor")
            another_token, _ = provider.token("agent/caller-other")
            cross = site.request("POST", "/mcp", another_token,
                {"jsonrpc":"2.0","id":92,"method":"tools/list"}, caller.session)
            fx.require(cross[0] == 404, "another workload reused the execution session")
            renewed_token, _ = provider.token("agent/caller")
            caller.token = renewed_token
            fx.require(caller.rpc("tools/list")[0] == 200, "execution session did not survive same-workload renewal")
            result = caller.command('exec /_users/alice-e2e/light/third-party/shell {"text":"renewed-workload-success"}')
            fx.require(result.get("isError") is not True, "renewed workload lost its executable grant")
            raw_endpoint = "/mcp/_users/alice-e2e/light/third-party"
            status, _, _ = provider.exchange(provider.assertion("agent/raw"), resource=site.origin + raw_endpoint)
            fx.require(status in (400,403), "raw MCP audience was still authorized")
            provider.policy()
            fx.require(caller.rpc("tools/list")[0] in (401,403), "execution session survived a changed policy")
            checks.append("exact executable x grants need no read/write; sibling/raw bypass, cross-workload reuse and revoked policy are denied")

            # A real scoped workload grant is required for the data-plane PUT.
            # The SDK sends the issuing token only on this same-origin ticket;
            # a sibling directory outside the temporary grant stays denied.
            provider.policy(upload=True)
            upload_token, _ = provider.token("agent/upload-helper")
            sdk = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/ssmcp_upload.py"))
            uploader = sdk["Uploader"](site.origin + "/mcp", upload_token, context=site.tls)
            source = site.root / "generated-workload.bin"
            payload = b"workload upload fixture bytes"
            source.write_bytes(payload)
            allowed = "/_users/alice-e2e/light/docs/shared/helper-workload.bin"
            receipt = uploader.upload_file(source, allowed)
            fx.require(receipt["status"] == "complete"
                       and receipt["sha256"] == hashlib.sha256(payload).hexdigest()
                       and (site.root / "docs/shared/helper-workload.bin").read_bytes() == payload,
                       "helper WAG upload did not publish exact bytes")
            fx.require(upload_token not in json.dumps(receipt), "helper receipt leaked workload token")
            try:
                uploader.upload_file(source, "/_users/alice-e2e/light/docs/outside-helper.bin")
            except sdk["UploadError"]:
                pass
            else:
                raise AssertionError("helper upload escaped WAG path scope")
            fx.require(not (site.root / "docs/outside-helper.bin").exists(), "ungranted upload was published")
            provider.policy()
            checks.append("cloud helper uploads exact bytes with real issuing workload token; outside-scope create denied")

            first, _ = provider.token("agent/first")
            second, _ = provider.token("agent/second")
            a, b = fx.Mcp(site, fx.OWNER, token=first), fx.Mcp(site, fx.OWNER, token=second)
            ticket = a.structured('download {"path":"/_users/alice-e2e/light/docs/shared/report.txt"}')
            transfer = urlsplit(ticket["url"])
            fx.require(transfer.netloc == urlsplit(site.origin).netloc, "transfer URL escaped isolated receiver")
            fx.require(ticket.get("requires_authorization") is True, "WAG transfer omitted its identity-binding requirement")
            for headers, allowed in [({}, False), ({"Authorization":"Bearer " + second}, False), ({"Authorization":"Bearer " + first}, True)]:
                connection = http.client.HTTPSConnection("localhost", site.tls_port, timeout=10, context=site.tls)
                try:
                    connection.request("GET", transfer.path + ("?" + transfer.query if transfer.query else ""), headers=headers)
                    reply = connection.getresponse()
                    body = reply.read()
                    fx.require((reply.status == 200 and fx.REPORT.encode() in body) if allowed else reply.status in (401,403), "transfer capability crossed workload identity")
                finally:
                    connection.close()
            checks.append("WAG transfer accepts its issuing workload and rejects another workload or anonymous use")
            provider.policy(denied=["agent/first"])
            fx.require(a.rpc("tools/list")[0] in (401,403), "revoked token retained its existing MCP session")
            fx.require(provider.exchange(provider.assertion("agent/first"))[0] == 400, "revoked subject received a new token")
            fx.require(b.read("/_users/alice-e2e/light/docs/shared/report.txt") == fx.REPORT, "single-agent revocation interrupted another agent")
            connection = http.client.HTTPSConnection("localhost", site.tls_port, timeout=10, context=site.tls)
            try:
                connection.request("GET", transfer.path + ("?" + transfer.query if transfer.query else ""), headers={"Authorization":"Bearer " + first})
                reply = connection.getresponse()
                fx.require(reply.status in (401,403), "revoked workload retained its transfer capability")
                reply.read()
            finally:
                connection.close()
            checks.append("single-agent revocation rejects old sessions/transfers and new exchange without stopping other agents")
            provider.policy(disabled=True)
            fx.require(b.rpc("tools/list")[0] in (401,403), "disabled provider retained active access")
            provider.policy(overlap=True)
            fx.require(provider.exchange(provider.assertion("agent/ambiguous"))[0] in (400,503), "ambiguous trust registrations were accepted")
            provider.policy()
            fx.require(owner.read("/_users/alice-e2e/light/docs/shared/report.txt") == fx.REPORT, "normal OAuth regressed after WAG policy changes")
            checks.append("provider disable and ambiguous registration fail closed; ordinary OAuth remains usable")
            logs = "\n".join(path.read_text(errors="replace") for _,_,_,path in processes.entries if "meter" in path.name)
            fx.require('"event":"wag.access"' in logs and '"subject":"agent/first"' in logs, "workload attribution missing from access audit")
            fx.require(first not in logs and second not in logs and consumed not in logs, "credentials leaked into audit logs")
            checks.append("audit identifies workload issuer/subject and contains no JWT or access-token secrets")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print(json.dumps({"result":"PASS", "checks_passed":len(checks), "checks":checks, "network":"loopback only", "services":"real ssmcp, ssmcpd, meter"}, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"result":"FAIL", "error":str(error)}, ensure_ascii=False))
        sys.exit(1)
