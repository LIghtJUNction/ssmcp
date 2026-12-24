#!/usr/bin/env python3
"""Real isolated FUSE read-only FHS opt-in, no live account or production flag."""
import argparse
import errno
import http.client
import os
from pathlib import Path
import runpy
import shutil
import stat
import subprocess
import tempfile
from contextlib import ExitStack

f = runpy.run_path(str(Path(__file__).with_name("resource-access-e2e.py")))
layout = runpy.run_path(str(Path(__file__).with_name("layout-read-e2e.py")))
mf = runpy.run_path(str(Path(__file__).with_name("mcpfs.py")))
running = runpy.run_path(str(Path(__file__).with_name("https-tunnel.py")))["running"]


def must_deny(action):
    try:
        action()
    except OSError as error:
        assert error.errno in (errno.EROFS, errno.EACCES, errno.EPERM, errno.ENOENT), error
    else:
        raise AssertionError("read-only or unauthorized operation succeeded")


def verify_mount(root, site, binaries):
    owner_name, guest_name = f["OWNER_NAME"], f["GUEST_NAME"]
    connection = lambda: http.client.HTTPSConnection("localhost",site.tls_port,timeout=20,context=site.tls)
    with mf["tls_relay"](connection) as endpoint:
        for actor, own, other, expected in (
            (f["OWNER"], owner_name, guest_name, "shared/report.txt"),
            (f["GUEST"], guest_name, owner_name, "guest-only.txt"),
        ):
            mount = root / ("fhs-" + actor)
            env = dict(site.environment, SSMCP_TEST_CONSUMER=site.token(actor))
            command = [binaries["ssmcp"],"mount",mount,"--remote",endpoint,
                "--token-env","SSMCP_TEST_CONSUMER","--layout","fhs","--read-only"]
            with running(command, env) as (proc, _):
                mf["wait_for"](lambda:os.path.ismount(mount),"FHS read-only mount",proc)
                assert set(os.listdir(mount)) == {"home","mnt"}
                current = mount/"mnt"/"light"/"docs"/expected
                assert os.listdir(mount/"home"/own) == []
                own_home = mount/"home"/own/"light"/"docs"/expected
                data = current.read_bytes()
                assert data and own_home.read_bytes() == data
                assert stat.S_IMODE(current.stat().st_mode) & 0o333 == 0
                if actor == f["OWNER"]:
                    assert data == f["REPORT"].encode()
                else:
                    assert data == b"Synthetic guest resource\n"
                must_deny(lambda: os.listdir(mount/"home"/other/"light"/"docs"))
                must_deny(lambda: (mount/"mnt"/"light"/"docs"/"new.txt").write_text("denied"))
                must_deny(lambda: current.chmod(0o777))
                must_deny(lambda: (mount/"mnt"/"light"/"docs"/"newdir").mkdir())
                modes = [line.split()[5].split(",") for line in Path("/proc/self/mountinfo").read_text().splitlines()
                         if line.split()[4] == str(mount)]
                assert len(modes) == 1 and {"ro","noexec","nosuid","nodev"}.issubset(modes[0]), modes
            assert not os.path.ismount(mount), "isolated mount did not shut down"


def verify_refusal(root, site, binaries, label):
    connection = lambda: http.client.HTTPSConnection("localhost",site.tls_port,timeout=20,context=site.tls)
    with mf["tls_relay"](connection) as endpoint:
        mount = root / ("refused-" + label)
        env = dict(site.environment, SSMCP_TEST_CONSUMER=site.token(f["OWNER"]))
        command = [binaries["ssmcp"],"mount",mount,"--remote",endpoint,
                   "--token-env","SSMCP_TEST_CONSUMER","--layout","fhs","--read-only"]
        result = subprocess.run(command,env=env,text=True,capture_output=True,timeout=20)
        assert result.returncode != 0 and not os.path.ismount(mount), result
        assert "has not negotiated" in result.stderr, result
        assert not mount.exists(), "refused opt-in created a mountpoint"


def main(binaries, legacy_ssmcpd=None):
    assert Path("/dev/fuse").exists() and shutil.which("fusermount3")
    with tempfile.TemporaryDirectory(prefix="ssmcp-fhs-mcpfs-") as tmp:
        root = Path(tmp)
        processes = f["Processes"](root)
        try:
            site = f["Site"]("fhs",root/"fhs",processes,binaries,
                filesystem_layout_read=True,filesystem_layout_file_read=True)
            with ExitStack() as stack:
                owner = f["Mcp"](site,f["OWNER"])
                guest = f["Mcp"](site,f["GUEST"])
                stack.callback(owner.close)
                stack.callback(guest.close)
                site.start_publishers(owner)
                layout["start_same_named_guest_publisher"](site,guest)
                verify_mount(root,site,binaries)
            disabled = f["Site"]("disabled",root/"disabled",processes,binaries)
            verify_refusal(root,disabled,binaries,"disabled")
            if legacy_ssmcpd:
                legacy = f["Site"]("legacy",root/"legacy",processes,
                                     dict(binaries,ssmcpd=legacy_ssmcpd))
                verify_refusal(root,legacy,binaries,"legacy")
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print("PASS actual isolated FHS read-only/noexec FUSE mount: synthetic root, own files, same-name device isolation, ACL/write denial, disabled/legacy refusal")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for key in ("ssmcp","ssmcpd","meter"):
        parser.add_argument("--"+key,required=True,type=Path)
    parser.add_argument("--legacy-ssmcpd", type=Path)
    args = parser.parse_args()
    main({key:getattr(args,key).resolve(strict=True) for key in ("ssmcp","ssmcpd","meter")},
         args.legacy_ssmcpd.resolve(strict=True) if args.legacy_ssmcpd else None)
