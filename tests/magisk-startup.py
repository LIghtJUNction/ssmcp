"""Check Magisk setup and the boot script against an isolated local publisher."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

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
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", type=Path, required=True)
    daemon = parser.parse_args().daemon.resolve()
    scratch = Path(".ssmcp/tmp")
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as directory:
        base = Path(directory).resolve()
        module = base / "module"
        state = base / "state"
        shutil.copytree(MODULE, module, ignore=shutil.ignore_patterns("bin"))
        (module / "bin").mkdir()
        shutil.copy2(daemon, module / "bin/ssmcpd")
        command = module / "bin/ssmcp"
        command.write_text(
            "#!/bin/sh\n"
            '[ "$1" = "-F" ] && [ "$2" = "$SSMCP_STATE/config.toml" ] '
            '&& [ "$3" = "alice@test" ] && [ "$SSMCP_TOKEN" = "test-token" ] || exit 1\n'
            'printf "%s\\n" "$*" >"$SSMCP_STATE/connected"\n'
        )
        command.chmod(0o755)
        env = dict(os.environ, SSMCP_STATE=str(state))

        def install():
            return subprocess.check_output(["sh", "-c", INSTALLER, "installer", module], env=env, text=True)

        assert "first connection" in install()
        assert not install()
        start = state / "start.sh"
        config = state / "config.toml"
        old = state / "ssmcp.rc"
        old.write_text("old startup command\n")
        subprocess.run(["sh", module / "service.sh"], env=env, check=True, timeout=5)
        assert not (state / "connected").exists()
        start.write_text('export SSMCP_TOKEN=test-token\nset -- ssmcp -F "$SSMCP_STATE/config.toml" alice@test\n')
        config.write_text("# local user configuration\n")
        guide = state / "FIRST-RUN.txt"
        guide.write_text("local copy of guide\n")
        contents = {path: path.read_bytes() for path in (start, config, guide, old)}
        assert not install()
        assert all(path.read_bytes() == data for path, data in contents.items())
        subprocess.run(["sh", module / "service.sh"], env=env, check=True, timeout=8)
        assert (state / "connected").read_text().strip().endswith("alice@test")
        assert not (state / "run/ssmcp/publisher.sock").exists()

    print("PASS Magisk first-run guide, no unconfigured launch, preserved configuration, and boot command")


if __name__ == "__main__":
    main()
