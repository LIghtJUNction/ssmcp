"""Focused hosted skill-catalog regression using real Meter and SSMCP TLS.

Unlike the broad account UI fixture, this test is independent of unrelated
welcome-page, quota, payment and announcement forms.
"""
import argparse
import contextlib
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import tempfile
import time
from urllib.parse import urlencode
import base64
import re

fixture = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--meter", required=True, type=Path)
    args = parser.parse_args()
    client = args.bin_dir.resolve() / "ssmcp"
    daemon = args.bin_dir.resolve() / "ssmcpd"
    meter = args.meter.resolve()
    source = Path(__file__).resolve().parent.parent
    with tempfile.TemporaryDirectory(prefix="ssmcp-skill-catalog-") as directory:
        scratch = Path(directory)
        tls_port, meter_port = fixture["reserve_ports"](2)
        origin = f"https://localhost:{tls_port}"
        cert, key = scratch / "cert.pem", scratch / "key.pem"
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert,
        ], check=True, capture_output=True)
        state = scratch / "meter-data"
        state.mkdir(mode=0o700)
        meter_settings = scratch / "meter.toml"
        meter_settings.write_text(f"""
listen = "127.0.0.1:{meter_port}"
public_url = "{origin}"
state_dir = {json.dumps(str(state))}
session_key_env = "METER_SESSION_KEY"
receiver_key_env = "SSMCP_TOKEN_KEY"
metering_key_env = "METER_INTERNAL_KEY"
admin_github_ids = [123]

[oauth.github]
client_id = "test-client-id"
client_secret_env = "METER_GITHUB_SECRET"
redirect_uri = "{origin}/oauth/callback/github"
""")
        settings = scratch / "receiver.toml"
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
        token_key = os.urandom(32).hex()
        session_key = os.urandom(32).hex()
        env = dict(os.environ, SSMCP_TOKEN_KEY=token_key, METER_SESSION_KEY=session_key,
                   METER_INTERNAL_KEY=os.urandom(32).hex(), METER_GITHUB_SECRET="test-secret",
                   SSMCP_SKILLS_DEFAULT=str(source / "SKILLS.md"), SSMCP_SKILLS_FILE=str(state / "SKILLS.md"))
        tls = ssl.create_default_context(cafile=cert)

        def connect():
            return fixture["oauth_fixture_connection"](
                http.client.HTTPSConnection("localhost", tls_port, timeout=7, context=tls), token_key, origin)

        def web_request(method, path, body=None):
            with contextlib.closing(http.client.HTTPConnection("127.0.0.1", meter_port, timeout=7)) as conn:
                conn.request(method, path, body=body, headers=web)
                with conn.getresponse() as response:
                    return response.status, response.read()

        # Synthetic account credentials, valid only for the random local fixture.
        payload = f"gh-web1.github-123.{int(time.time())+600}"
        tag = hmac.digest(session_key.encode(), payload.encode(), hashlib.sha256)
        browser = payload + "." + base64.urlsafe_b64encode(tag).decode().rstrip("=")
        web = {"Cookie": f"__Host-meter={browser}", "Origin": origin,
               "Content-Type": "application/x-www-form-urlencoded"}
        token = "fixture-oauth:123"

        def save(path, body):
            route = "/account/context"
            status, page = web_request("GET", route + "?" + urlencode({"path": path}))
            assert status == 200, (path, status)
            revision = re.search(rb'name="revision" value="([0-9a-f]{64})"', page)[1].decode()
            fields = dict(path=path, markdown=body, revision=revision, action="save")
            assert web_request("POST", route, urlencode(fields))[0] == 303

        with fixture["running"]([meter, meter_settings], env) as (billing, _):
            fixture["wait_for_listener"](billing, meter_port)
            assert web_request("GET", "/account")[0] == 200
            assert web_request("POST", "/account/settings/name", urlencode({"name": "fixture-admin"}))[0] == 303
            with fixture["running"]([daemon, "-F", settings], env) as (receiver, _):
                fixture["wait_for_listener"](receiver, tls_port)
                with contextlib.closing(fixture["Meta"](connect, token)) as shell:
                    assert shell.structured("ls /_users/me")["entries"] == []
                    fixture["verify_usage_guide"](shell)
                    fixture["verify_embedded_skill_bundle"](shell)
                    # This is the disposable fixture's site context directory, not a production account.
                    override = state / "contexts/server/skills/ssmcp/SKILL.md"
                    override.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
                    override.write_text("# Explicit site override\n")
                    try:
                        assert shell.structured("read /_skills/ssmcp/SKILL.md")["text"] == "# Explicit site override\n"
                        assert [x["name"] for x in shell.structured("ls /_skills/ssmcp")["entries"]] == ["SKILL.md"]
                        assert shell.shell("read /_skills/ssmcp/shell-basics.md")["isError"]
                    finally:
                        override.unlink()
                        override.parent.rmdir()
                    assert shell.structured("read /_skills/ssmcp/SKILL.md")["text"] == (
                        source / "skills/ssmcp/SKILL.md").read_text()
                    user_skill = "/_users/me/_skills/ssmcp/SKILL.md"
                    assert shell.shell("read " + user_skill)["isError"]
                    save(user_skill, "# Account-local override\n")
                    assert shell.structured("read " + user_skill)["text"] == "# Account-local override\n"
                    assert shell.shell("read /_users/me/_skills/ssmcp/shell-basics.md")["isError"]
                    assert shell.structured("chroot /_skills/ssmcp")["root"] == "/_skills/ssmcp"
                    assert shell.structured("read /SKILL.md")["text"] == (source / "skills/ssmcp/SKILL.md").read_text()
                    assert shell.shell("read /../AGENTS.md")["isError"]
                with contextlib.closing(fixture["Meta"](connect, "fixture-oauth:789")) as foreign:
                    assert foreign.shell("read /_users/me/_skills/ssmcp/SKILL.md")["isError"]
                    assert foreign.shell("read /_users/fixture-admin/_skills/ssmcp/SKILL.md")["isError"]
                    fixture["verify_embedded_skill_bundle"](foreign)
                config = scratch / "publisher.toml"
                config.write_text(f"""
publisher_name = "skill-device"
[mounts]
"/notes" = ""
[hosts."fixture-admin@localhost"]
alias = "dev"
server_port = {tls_port}
ca_file = {json.dumps(str(cert))}
""")
                publisher_state = scratch / "publisher-state"
                fixture["seed_publisher"](publisher_state, token_key, "123", origin, "fixture-admin", cert)
                pub_env = dict(env, XDG_STATE_HOME=str(publisher_state),
                               XDG_CONFIG_HOME=str(scratch/"publisher-config"), HOME=str(scratch/"publisher-home"))
                with fixture["running"]([client, "-F", config, "dev"], pub_env) as (publisher, _):
                    with contextlib.closing(fixture["Meta"](connect, token)) as shell:
                        deadline = time.monotonic() + 10
                        while publisher.poll() is None and time.monotonic() < deadline:
                            if any(e["name"] == "skill-device" for e in shell.structured("ls /_users/me")["entries"]):
                                break
                            time.sleep(.05)
                        else:
                            raise AssertionError("fixture publisher unavailable")
                        base = "/_users/me/skill-device/_skills/ssmcp"
                        assert shell.shell("read " + base + "/SKILL.md")["isError"]
                        save(base + "/SKILL.md", "# Device-local override\n")
                        assert shell.structured("read " + base + "/SKILL.md")["text"] == "# Device-local override\n"
                        assert [x["name"] for x in shell.structured("ls " + base)["entries"]] == ["SKILL.md"]
                        assert shell.shell("read " + base + "/shell-basics.md")["isError"]
                    with contextlib.closing(fixture["Meta"](connect, "fixture-oauth:789")) as foreign:
                        assert foreign.shell("read /_users/me/skill-device/_skills/ssmcp/SKILL.md")["isError"]
    print("PASS real Meter hosted catalog, full original guide, exact topic bytes and ranges, site override, private account/device scope and chroot isolation")


if __name__ == "__main__":
    main()
