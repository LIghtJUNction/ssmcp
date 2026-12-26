#!/usr/bin/env python3
"""Network resource ACL/WAG checks against isolated real Meter and SSMCP."""
import argparse
import contextlib
import json
from pathlib import Path
import runpy
import tempfile
import threading
import time

NET = runpy.run_path(str(Path(__file__).with_name("network-fabric.py")))
WAG = runpy.run_path(str(Path(__file__).with_name("wag-e2e.py")))
fx = WAG["fx"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--meter", required=True, type=Path)
    args = parser.parse_args()
    binaries = {"ssmcp": args.bin_dir.resolve() / "ssmcp", "ssmcpd": args.bin_dir.resolve() / "ssmcpd",
                "meter": args.meter.resolve()}
    checks = []
    with tempfile.TemporaryDirectory(prefix="ssmcp-network-access-") as temp:
        root = Path(temp)
        processes = fx.Processes(root)
        try:
            site = fx.Site("network-access", root / "site", processes, binaries)
            provider = WAG["Provider"](site)
            config = site.root / "meter.toml"
            fx.private_text(config, "wag_file = " + json.dumps(str(provider.config)) + "\n" + config.read_text())
            WAG["restart_meter"](site, binaries)
            with contextlib.ExitStack() as stack:
                echo = stack.enter_context(NET["TcpServer"](("127.0.0.1", 0), NET["Echo"]))
                threading.Thread(target=echo.serve_forever, daemon=True).start()
                stack.callback(echo.shutdown)
                echo_port = echo.server_address[1]
                owner = stack.enter_context(contextlib.closing(fx.Mcp(site, fx.OWNER)))
                site.start_publishers(owner)
                pub = site.root / "publisher-light/publisher.toml"
                text = pub.read_text()
                text = text.replace("[mounts]\n", '[mounts]\n"/network"="resource:/network"\n')
                text += f'\n[resources."/network"]\ntype="network"\nenabled=true\nhosts=["127.0.0.1"]\nports=[{echo_port}]\n'
                text += 'devices=["light"]\nallow_private=true\nallow_run=true\nttl_secs=60\nidle_secs=30\n'
                fx.private_text(pub, text)
                end = time.monotonic() + 10
                while time.monotonic() < end:
                    exits = owner.structured("net info light")["exits"]
                    if exits and exits[0].get("enabled"):
                        break
                    time.sleep(0.15)
                else:
                    raise AssertionError(exits)

                def open_lease(who):
                    return who.structured('net open {"host":"light","via":"light"}')

                a_token, _ = provider.token("agent/no-network")
                ungranted = stack.enter_context(contextlib.closing(fx.Mcp(site, fx.OWNER, token=a_token)))
                fx.denied(ungranted.command('net open {"host":"light","via":"light"}'), "WAG without network grant")
                checks.append("WAG file-read capability does not authorize network access")
                provider.policy(tools=True)
                marker = 'path = "/third-party/shell"'
                assert marker in provider.config.read_text(), "workload fixture scope changed"
                policy = provider.config.read_text().replace(marker, 'path = "/network"')
                fx.private_text(provider.config, policy)
                first_token, _ = provider.token("agent/network-first")
                second_token, _ = provider.token("agent/network-second")
                first = stack.enter_context(contextlib.closing(fx.Mcp(site, fx.OWNER, token=first_token)))
                second = stack.enter_context(contextlib.closing(fx.Mcp(site, fx.OWNER, token=second_token)))
                lease = open_lease(first)
                channel = NET["socks_channel"](lease, "127.0.0.1", echo_port)
                channel.sendall(b"authorized")
                assert NET["read_exact"](channel, 10) == b"authorized"
                for other in (owner, second):
                    assert other.structured("net status " + lease["id"])["leases"] == []
                    assert other.structured("net revoke " + lease["id"])["leases"] == []
                channel.sendall(b"still-live")
                assert NET["read_exact"](channel, 10) == b"still-live"
                checks.append("explicit network execute permission allows CONNECT; leases are isolated across owner and workloads")

                revoked = policy.replace("denied_subjects = []", 'denied_subjects = ["agent/network-first"]')
                fx.private_text(provider.config, revoked)
                channel.settimeout(8)
                try:
                    assert not channel.recv(1), "revoked workload stream remained usable"
                except ConnectionResetError:
                    pass
                channel.close()
                checks.append("live WAG revocation closes established streams within the five-second policy-check interval")

                fx.private_text(provider.config, policy)
                stable = open_lease(owner)
                stream = NET["socks_channel"](stable, "127.0.0.1", echo_port)
                stream.sendall(b"before ACL")
                assert NET["read_exact"](stream, 10) == b"before ACL"
                fx.configure(owner, "/_users/alice-e2e/light/network", mode="0400")
                stream.settimeout(8)
                try:
                    assert not stream.recv(1)
                except ConnectionResetError:
                    pass
                stream.close()
                fx.denied(owner.command('net open {"host":"light","via":"light"}'), "network ACL without execute")
                fx.denied(second.command('net open {"host":"light","via":"light"}'), "workload network ACL without execute")
                checks.append("existing resource execute-bit ACL blocks new connections and closes active grants")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print(json.dumps({"checks": checks, "scope": "isolated real Meter, signed WAG, OAuth, ACL and TCP streams"}, indent=2))


if __name__ == "__main__":
    main()
