"""Check Magisk setup and the boot script without a local receiving daemon."""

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

        assert "first connection" in install()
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
        assert installed["mounts"]["/bin/sh"] == {"source":"/system/bin/sh", "mode":"0755"}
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
        assert fragment.read_bytes() == fragment_bytes

    print("PASS Magisk version parity, first-run guide, private config.d, preserved configuration/trust, and boot command")


if __name__ == "__main__":
    main()
