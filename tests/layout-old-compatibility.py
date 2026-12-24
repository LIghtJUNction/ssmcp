"""Loopback-only regression for the proposed FHS read envelope on older servers.

Run with previously verified SSMCP 0.30.11 or the discovery-only candidate
and a compatible isolated Meter fixture binary. It must not activate FHS.
"""
import argparse
import json
from pathlib import Path
import runpy
import tempfile
from contextlib import ExitStack

fixture = runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))


def run(binaries):
    with tempfile.TemporaryDirectory(prefix="ssmcp-layout-old-compat-") as tmp:
        root = Path(tmp)
        processes = fixture["Processes"](root)
        try:
            site = fixture["Site"]("compat", root / "compat", processes, binaries)
            with ExitStack() as stack:
                owner = fixture["Mcp"](site, fixture["OWNER"])
                guest = fixture["Mcp"](site, fixture["GUEST"])
                stack.callback(owner.close)
                stack.callback(guest.close)
                site.start_publishers(owner)
                assert owner.structured("ls /_hosts/light/docs")["kind"] == "directory"
                # Include a real authorized canonical path: rejection must
                # not be attributable merely to a missing virtual pathname.
                for actor in (owner, guest):
                    before = actor.structured("pwd")
                    for path in ("/mnt/light/docs", "/_hosts/light/docs"):
                        for op in ("ls", "stat"):
                            request = {"schema": 1, "view": "fhs", "op": op, "path": path}
                            result = actor.command("layout read " + json.dumps(request))
                            assert result["isError"], result
                            assert actor.structured("pwd") == before
                assert owner.structured("ls /_hosts/light/docs")["kind"] == "directory"
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print("PASS older receiver rejects explicit FHS read envelope; real authorized legacy resource remains usable")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for key in ("ssmcp", "ssmcpd", "meter"):
        parser.add_argument("--" + key, required=True, type=Path)
    args = parser.parse_args()
    run({key: getattr(args, key).resolve(strict=True) for key in ("ssmcp", "ssmcpd", "meter")})
