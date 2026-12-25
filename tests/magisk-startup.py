"""Check Magisk setup and the boot script without a local receiving daemon."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

MODULE = Path("packaging/magisk/src/ssmcp")
INSTALLER = """
abort() { printf '%s\n' "$*" >&2; exit 1; }
ui_print() { printf '%s\n' "$*"; }
set_perm() { chmod "$4" "$1"; }
ARCH=arm64
API=36
MODPATH=$1
. "$MODPATH/customize.sh"
"""


def main():
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    module_version = tomllib.loads(Path("packaging/magisk/kam.toml").read_text())["prop"]
    assert module_version["version"] == "v" + version, "Magisk and Cargo versions must match"
    major, minor, patch = map(int, version.split("."))
    assert module_version["versionCode"] == major * 10000 + minor * 100 + patch
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as directory:
        base = Path(directory).resolve()
        module = base / "module"
        state = base / "state"
        shutil.copytree(MODULE, module, ignore=shutil.ignore_patterns("bin"))
        (module / "bin").mkdir()
        # Run the actual installer as the test user in a private filesystem.
        runtime = base / "runtime"
        addon = base / "ssmcp-unix"
        shell = module / "shell.sh"
        identity = f"{os.getuid()}:{os.getgid()}"
        script = shell.read_text()
        assert script.count("root=/data/local/ssmcp") == 1
        shell.write_text(
            script.replace("root=/data/local/ssmcp", 'root="$SSMCP_STATE/../runtime"')
            .replace("addon=/data/adb/modules/ssmcp-unix", f"addon={addon}")
            .replace("owner=0:0", f"owner={identity}")
            .replace("agent=9999:9999", f"agent={identity}")
        )
        (module / "bin/bash").write_text("#!/bin/sh\nexit 0\n")
        for program in ("rg", "jq"):
            (module / "bin" / program).write_text("#!/bin/sh\nexit 0\n")
        busybox = module / "bin/busybox"
        busybox.write_text("#!/bin/sh\n[ \"$1\" = --list ] && echo 'awk cat printf test true false'\n")
        for locale in ("en", "zh-CN"):
            shutil.copyfile(
                Path(f"src/client/android-{locale}.txt"), module / "bin" / f"locale-{locale}.txt"
            )
        command = module / "bin/ssmcp"
        command.write_text(
            "#!/bin/sh\n"
            'case "$1" in\n'
            '  --android-upgrade-config|--android-state) exit 0 ;;\n'
            '  --android-log) cat >>"$2"; exit $? ;;\n'
            'esac\n'
            '[ "$1" = "-F" ] && [ "$2" = "$SSMCP_STATE/config.toml" ] '
            '&& [ "$3" = "--background" ] || exit 1\n'
            'grep -Fqx \'target = "alice@test"\' "$2" || exit 0\n'
            'printf "%s\\n" "$*" >"$SSMCP_STATE/connected"\n'
        )
        command.chmod(0o755)
        real_flock = shutil.which("flock")
        assert real_flock, "flock is required for the Magisk startup test"
        wrappers = base / "wrappers"
        wrappers.mkdir()
        flock = wrappers / "flock"
        flock.write_text(
            f"#!{sys.executable}\n"
            "import os\n"
            "import sys\n"
            "# Emulate a child launch that drops nonstandard descriptors.\n"
            "os.closerange(3, 256)\n"
            f"os.execv({real_flock!r}, [{real_flock!r}, *sys.argv[1:]])\n"
        )
        flock.chmod(0o755)
        env = dict(
            os.environ,
            SSMCP_STATE=str(state),
            SSMCP_LANG="en",
            PATH=str(wrappers) + os.pathsep + os.environ.get("PATH", os.defpath),
        )

        def install():
            return subprocess.check_output(["sh", "-c", INSTALLER, "installer", module], env=env, text=True)

        def reject_install():
            result = subprocess.run(
                ["sh", "-c", INSTALLER, "installer", module], env=env, capture_output=True
            )
            assert result.returncode != 0, "unsafe installation accepted"

        assert "first connection" in install()
        policy = state / "shell.toml"
        assert policy.stat().st_mode & 0o777 == 0o600
        assert tomllib.loads(policy.read_text())["auth"] == "none"
        stock = policy.read_text()
        suffix = ":/data/local/ssmcp/home/.local/bin"
        assert tomllib.loads(stock)["path"].endswith(suffix)
        previous = stock.replace(suffix, "")
        policy.write_text(previous)
        assert not install()
        assert policy.read_text() == stock
        assert policy.stat().st_mode & 0o777 == 0o600
        policy.write_text(previous + "# customized\n")
        assert not install()
        assert policy.read_text() == previous + "# customized\n"
        custom = 'path = "/system/bin"\nauth = "device"\nnopasswd = [["/system/bin/id", "-u"]]\n'
        policy.write_text(custom)
        tools = runtime / "bin"
        for directory in (runtime, tools):
            assert directory.stat().st_mode & 0o777 == 0o755
        for directory in (runtime / "home", runtime / "tmp"):
            assert directory.stat().st_mode & 0o777 == 0o700
        for tool, source in (("bash", "bash"), ("busybox", "busybox"), ("sudo", "ssmcp"), ("su", "ssmcp"), ("rg", "rg"), ("jq", "jq")):
            assert (tools / tool).stat().st_mode & 0o7777 == 0o555
            assert (tools / tool).read_bytes() == (module / "bin" / source).read_bytes()
        assert (tools / "ssmcp-doctor").read_bytes() == (module / "ssmcp-doctor").read_bytes()
        assert (tools / "ssmcp-doctor").stat().st_mode & 0o7777 == 0o555
        # A missing tool or directory must give a useful, nonzero result.
        # Never run commands found on the inspected PATH or echo other variables.
        doctor = (tools / "ssmcp-doctor").read_text()
        check_env = {"HOME": str(runtime / "home"), "PATH": str(wrappers),
                     "UNRELATED": "must-stay-private"}
        marker = base / "called"
        fake = wrappers / "sudo"
        fake.write_text(f"#!/bin/sh\n/bin/touch '{marker}'\nexit 1\n")
        fake.chmod(0o755)

        def diagnose(*args):
            return subprocess.run([shutil.which("bash"), "-s", "--", *args], input=doctor, text=True,
                                  env=check_env, capture_output=True)

        check = diagnose()
        assert check.returncode == 1 and "MISSING" in check.stdout and "ok=false" in check.stdout
        assert "must-stay-private" not in check.stdout and not marker.exists()
        assert diagnose("--unknown").returncode == 2
        if jq := shutil.which("jq"):
            # Use a host jq to exercise the same report without an Android device.
            doctor = doctor.replace("bin=/data/local/ssmcp/bin", f'bin="{Path(jq).parent}"')
            check = diagnose("--json")
            assert check.returncode == 1 and "must-stay-private" not in check.stdout
            result = json.loads(check.stdout)
            assert result["ok"] is False and result["tools"]["rg"] is None
            assert result["tools"]["sudo"] == str(fake) and not marker.exists()
            assert result["directories"]["HOME"]["writable"]
            assert not result["directories"]["XDG_CACHE_HOME"]["writable"]
        fake.unlink()
        assert (tools / "cat").readlink() == Path("busybox")
        assert not (tools / "printf").exists()
        assert not (tools / "sh").exists()
        bash_inode = (tools / "bash").stat().st_ino
        (runtime / "home/note").write_text("keep")
        (runtime / "home/.local/bin").mkdir(parents=True)
        (runtime / "home/.local/bin/mine").write_text("keep")
        (tools / "user-file").write_text("keep")
        (tools / "user-link").symlink_to("user-file")
        busybox.write_text("#!/bin/sh\n[ \"$1\" = --list ] && echo 'awk grep'\n")
        assert not install()
        assert (tools / "bash").stat().st_ino == bash_inode
        assert (tools / "busybox").read_bytes() == busybox.read_bytes()
        assert (tools / "grep").readlink() == Path("busybox")
        assert not (tools / "cat").is_symlink()
        assert (tools / "user-link").read_text() == "keep"
        assert policy.read_text() == custom


        # Runtime companion: only a complete, explicitly installed API-1
        # module is selected. The main policy, sudo and HOME stay unchanged.
        ab = addon / "bin"
        ab.mkdir(parents=True)
        addon.chmod(0o755)
        ab.chmod(0o755)
        marker = addon / "runtime-api"
        marker.write_text("1\n")
        marker.chmod(0o644)
        for tool in ("bash", "busybox", "jq", "rg"):
            (ab / tool).write_text("#!/bin/sh\n# independently installed tool\nexit 0\n")
            (ab / tool).chmod(0o755)
        (ab / "busybox").write_text("#!/bin/sh\n[ \"$1\" = --list ] && echo 'awk sed'\n")
        (ab / "sudo").write_text("must never be selected\n")
        (ab / "su").write_text("must never be selected\n")
        assert not install()
        for tool in ("bash", "busybox", "jq", "rg"):
            assert (tools / tool).read_bytes() == (ab / tool).read_bytes()
        assert (tools / "sed").readlink() == Path("busybox")
        assert not (tools / "grep").exists()
        assert (tools / "sudo").read_bytes() == command.read_bytes()
        assert (tools / "su").read_bytes() == command.read_bytes()
        assert (tools / "ssmcp-doctor").read_bytes() == (module / "ssmcp-doctor").read_bytes()
        assert policy.read_text() == custom and (runtime / "home/note").read_text() == "keep"

        def assert_fallback():
            assert not install()
            for tool in ("bash", "busybox", "jq", "rg"):
                assert (tools / tool).read_bytes() == (module / "bin" / tool).read_bytes()
            assert (tools / "grep").readlink() == Path("busybox")
            assert not (tools / "sed").is_symlink()
            assert policy.read_text() == custom

        # Disabled, removed, unknown ABI, unsafe modes, missing files,
        # symlinks and hard links all fall back as a complete group.
        for flag in ("disable", "remove"):
            (addon / flag).touch()
            assert_fallback()
            (addon / flag).unlink()
        marker.write_text("2\n")
        assert_fallback()
        marker.write_text("1\n")
        ab.chmod(0o777)
        assert_fallback()
        ab.chmod(0o755)
        (ab / "jq").chmod(0o777)
        assert_fallback()
        (ab / "jq").chmod(0o755)
        rg = ab / "rg"
        original = rg.read_bytes()
        rg.unlink()
        assert_fallback()
        rg.symlink_to(ab / "jq")
        assert_fallback()
        rg.unlink()
        os.link(ab / "jq", rg)
        assert_fallback()
        rg.unlink()
        rg.write_bytes(original)
        rg.chmod(0o755)
        assert not install()
        assert (tools / "rg").read_bytes() == original
        # Return to the bundled runtime before the remaining legacy fixtures.
        (addon / "disable").touch()
        assert_fallback()

        policy.unlink()
        reject_install()
        assert subprocess.run(["sh", module / "service.sh"], env=env).returncode != 0
        assert not policy.exists(), "missing policy must not restore passwordless sudo"
        policy.symlink_to(tools / "user-file")
        reject_install()
        policy.unlink()
        os.link(tools / "user-file", policy)
        reject_install()
        policy.unlink()
        policy.write_text(custom)
        (runtime / "tmp").rmdir()
        (runtime / "tmp").symlink_to(tools, target_is_directory=True)
        reject_install()
        (runtime / "tmp").unlink()
        (tools / "sudo").unlink()
        (tools / "sudo").symlink_to("user-file")
        reject_install()
        (tools / "sudo").unlink()
        assert not install()
        assert (tools / "user-file").read_text() == "keep"
        assert (tools / "sudo").read_bytes() == command.read_bytes()
        assert policy.stat().st_mode & 0o777 == 0o600
        fragments = state / "config.d"
        assert fragments.is_dir()
        assert fragments.stat().st_mode & 0o777 == 0o700
        fragment = fragments / "20-tools.toml"
        fragment.write_text('[mounts]\n"/tools" = ""\n')
        fragment.chmod(0o600)
        fragment_bytes = fragment.read_bytes()
        fragments.chmod(0o755)
        assert not install()
        assert fragments.stat().st_mode & 0o777 == 0o700
        assert fragment.read_bytes() == fragment_bytes
        assert fragment.stat().st_mode & 0o777 == 0o600
        trust = state / ".local/state/ssmcp/known_servers.json"
        trust.parent.mkdir(parents=True, exist_ok=True)
        trust.write_text('{"version":1,"servers":{"example.test:443":"SHA256:' + "A" * 43 + '"}}\n')
        trust.chmod(0o600)
        trusted_bytes = trust.read_bytes()
        assert not install()
        assert trust.read_bytes() == trusted_bytes, "upgrading must preserve explicit server trust"
        start = state / "start.sh"
        config = state / "config.toml"
        installed = tomllib.loads(config.read_text())
        assert "background" not in installed
        for mount in ("/bash", "/bin/sh"):
            assert installed["mounts"][mount] == {"source": "/data/local/ssmcp/bin/bash", "mode": "0555"}
        assert "/bin/!sh" not in installed["mounts"]
        start.write_text(
            "# Replace alice and the server hostname, then uncomment the set line.\n"
            "# Put any receiver-issued token in ssmcp.env and select it in config.toml.\n"
            '# set -- ssmcp -F "$SSMCP_STATE/config.toml" alice@receiver.test\n'
        )
        assert not install()
        assert start.read_bytes() == (MODULE / "defaults/start.sh").read_bytes()
        old = state / "ssmcp.rc"
        old.write_text("old startup command\n")
        subprocess.run(["sh", module / "service.sh"], env=env, check=True, timeout=5)
        assert not (state / "connected").exists()
        start.write_text('# local user command\nset -- ssmcp -F "$SSMCP_STATE/config.toml" --background\n')
        config.write_text('[background]\ntarget = "alice@test"\n')
        guide = state / "FIRST-RUN.txt"
        guide.write_text("local copy of guide\n")
        contents = {path: path.read_bytes() for path in (start, config, old, fragment)}
        assert not install()
        assert all(path.read_bytes() == data for path, data in contents.items())
        subprocess.run(["sh", module / "service.sh"], env=env, check=True, timeout=8)
        assert guide.read_bytes() == (MODULE / "defaults/FIRST-RUN.txt").read_bytes()
        assert (state / "connected").read_text().strip().endswith("--background")
        assert not (state / "run").exists()
        assert policy.read_text() == custom
        # Reset is the only user action that intentionally restores defaults.
        control = module / "control.sh"
        assert "/data/adb/ssmcp" in control.read_text()
        control.write_text(control.read_text().replace("/data/adb/ssmcp", str(state)))
        def update(*args, ok=True):
            proc = subprocess.run(["sh", control, *args], env=env, capture_output=True, text=True, timeout=5)
            assert (proc.returncode == 0) == ok, proc
            return proc.stdout.strip()

        retained = state / "shell.toml"
        run = state / "run"
        run.symlink_to(base)
        update("update-begin", ok=False)
        run.unlink()
        first = Path(update("update-begin"))
        assert first.parent == run / "update" and first.stat().st_mode & 0o777 == 0o700
        (first / "old").write_text("rollback")
        (first / "link").symlink_to(retained)
        update("update-begin", ok=False)
        update("update-finish", str(state), ok=False)
        assert (first / "old").read_text() == "rollback"
        update("update-finish", str(first))
        assert retained.exists() and not first.parent.exists()
        next_work = Path(update("update-begin"))
        update("update-finish", str(first), ok=False)
        assert next_work.exists()
        update("update-finish", str(next_work))
        assert not list(run.iterdir())
        subprocess.run(["sh", control, "reset"], env=env, check=True, timeout=8)
        assert policy.read_bytes() == (MODULE / "defaults/shell.toml").read_bytes()
        assert (state / "paused").exists()
        subprocess.run(["sh", module / "uninstall.sh"], env=env, check=True)
        for tool in ("bash", "sudo", "su", "busybox", "grep", "awk", "rg", "jq", "ssmcp-doctor"):
            assert not (tools / tool).exists() and not (tools / tool).is_symlink()
        assert (tools / "user-link").read_text() == "keep"
        assert (runtime / "home/note").read_text() == "keep"
        assert (runtime / "home/.local/bin/mine").read_text() == "keep"
        assert policy.read_bytes() == (MODULE / "defaults/shell.toml").read_bytes()

        linked_state = base / "linked-state"
        linked_state.mkdir()
        linked_state.joinpath("config.d").symlink_to(fragments, target_is_directory=True)
        linked = subprocess.run(
            ["sh", "-c", INSTALLER, "installer", module],
            env=dict(env, SSMCP_STATE=str(linked_state)),
            capture_output=True,
            text=True,
        )
        assert linked.returncode != 0, "the installer must reject a linked config.d"
        assert not fragment.exists(), "reset leaves an empty config.d"

    print("PASS Magisk setup, Bash runtime, policy preservation, upgrade, boot, and uninstall")


if __name__ == "__main__":
    main()
