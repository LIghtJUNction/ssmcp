#!/usr/bin/env python3
"""Run the Android menu's real TLS preparation and HTTP approval routes on Linux."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

FIXTURE = runpy.run_path(str(Path(__file__).with_name("server-trust.py")))
TEST = "client::android::runtime::tests::android_menu_tls_preflight"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--target-dir", type=Path, default=Path("target"))
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this host gate requires Linux; the module itself targets Android arm64")
    with tempfile.TemporaryDirectory(prefix="ssmcp-magisk-trust-") as temporary:
        root = Path(temporary)
        ca, ca_key = root / "ca.pem", root / "ca.key"
        FIXTURE["openssl"]("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                           "-nodes", "-days", "1", "-subj", "/CN=SSMCP Android test CA",
                           "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", ca_key, "-out", ca)
        source_cert, source_key = FIXTURE["certificate"](root, "source", ca, ca_key)
        relay_cert, relay_key = FIXTURE["certificate"](root, "relay", ca, ca_key)
        changed_cert, changed_key = FIXTURE["certificate"](root, "changed", ca, ca_key)
        for changed in (False, True):
            with contextlib.ExitStack() as cleanup:
                source = FIXTURE["Server"](source_cert, source_key)
                relay = FIXTURE["Server"](relay_cert, relay_key)
                cleanup.callback(source.close)
                cleanup.callback(relay.close)
                resource, issuer = relay.origin + "/tunnel/tester", source.origin + "/"
                source.reply = lambda _: (200, {}, {
                    "resource": resource, "authorization_servers": [issuer],
                })
                if changed:
                    def rotate(_):
                        if len(source.received) == 2:
                            relay.context.load_cert_chain(changed_cert, changed_key)
                    source.before_reply = rotate
                state = root / ("changed-state" if changed else "matching-state")
                state.mkdir(mode=0o700)
                (state / "config.toml").write_text(
                    '[background]\ntarget = "tester@localhost"\n[hosts."tester@localhost"]\n'
                    f'server_port = {source.server_port}\nca_file = {json.dumps(str(ca))}\n[mounts]\n'
                )
                FIXTURE["saved_authorization"](state / ".local/state", resource, issuer)
                env = {key: value for key, value in os.environ.items()
                       if not key.startswith("SSMCP_ANDROID_TEST_")}
                env.update({
                    "SSMCP_ANDROID_TEST_STATE": str(state),
                    "SSMCP_ANDROID_TEST_SOURCE": source.authority,
                    "SSMCP_ANDROID_TEST_SOURCE_KEY": FIXTURE["public_key"](source_cert),
                    "SSMCP_ANDROID_TEST_RELAY": relay.authority,
                    "SSMCP_ANDROID_TEST_RELAY_KEY": FIXTURE["public_key"](relay_cert),
                })
                if changed:
                    env["SSMCP_ANDROID_TEST_CHANGED"] = "1"
                subprocess.run([args.cargo, "test", "--locked", "--lib", "--target-dir", str(args.target_dir),
                                TEST, "--", "--exact", "--ignored"], env=env, check=True, timeout=300)
                assert len(source.received) == 2, source.received
                assert all(method == "GET" and path == "/.well-known/oauth-protected-resource/tunnel/tester"
                           and "authorization" not in headers and not body
                           for method, path, headers, body in source.received), source.received
                assert not relay.received, "a TLS-only relay check must not send HTTP or credentials"
                known = json.loads((state / ".local/state/ssmcp/known_servers.json").read_text())
                assert known["servers"] == {
                    source.authority: FIXTURE["public_key"](source_cert),
                    relay.authority: FIXTURE["public_key"](relay_cert),
                }
    print("PASS Android menu TLS identities, separate relay approval, same-state persistence, and changed-key refusal before HTTP")


if __name__ == "__main__":
    main()
