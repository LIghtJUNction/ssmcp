"""Offline CLI regression: explicit configuration files must exist.

Run: python3 tests/config-selection.py target/debug/ssmcp
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


client = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory(prefix="ssmcp-config-selection-") as temporary:
    root = Path(temporary)
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / "xdg"))

    def run(*args):
        return subprocess.run(
            [client, *map(str, args)], cwd=root, env=env,
            capture_output=True, text=True, timeout=5,
        )

    missing = root / "missing.toml"
    for args in (("--check-config",), ("config", "validate"),
                 ("config", "list"), ("config", "get", "publisher_name")):
        result = run("-F", missing, *args)
        assert result.returncode == 1 and not result.stdout, result
        assert str(missing) in result.stderr, result

    # Missing implicit defaults retain their existing empty-config behavior.
    for args in (("--check-config",), ("config", "validate")):
        result = run(*args)
        assert result.returncode == 0 and not result.stderr, result

    main = root / "custom.toml"
    main.write_text("")
    fragments = root / "custom.d"
    fragments.mkdir()
    fragment = fragments / "10-name.toml"
    fragment.write_text('publisher_name = "fixture"\n')
    result = run("-F", main, "config", "validate")
    assert result.returncode == 0, result
    assert json.loads(result.stdout)["sources"] == [str(main), str(fragment)], result
    result = run("-F", main, "config", "get", "publisher_name")
    assert result.returncode == 0 and json.loads(result.stdout) == "fixture", result

print("PASS explicit config selection and implicit default compatibility")
