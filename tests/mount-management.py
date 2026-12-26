"""Persistent management and live enumeration through the real offline CLI."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

client = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory(prefix="ssmcp-mount-management-") as temp:
    root = Path(temp)
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / "xdg"), XDG_STATE_HOME=str(root / "state"))
    main = root / "custom.toml"
    fragments = root / "custom.d"
    fragments.mkdir()
    fragment = fragments / "20-mounts.toml"
    folder = root / "files"
    folder.mkdir()
    (folder / "hello.txt").write_text("fixture")
    (folder / "semi;colon").mkdir()
    (folder / "semi;colon" / "nested.txt").write_text("fixture")
    marker = root / "never-run"
    imported = root / "tools.json"
    imported.write_text(json.dumps({"mcpServers":{"imported":{"command":str(marker),"env":{"TOKEN":"import-secret"}}}}))
    main.write_text('# main\npublisher_name = "fixture"\n[[imports]]\npath = "tools.json"\nprefix = "/imported"\nmount = true\n'
                    '[resources."/local/secret"]\ncommand = "never-run-secret"\nenv = { TOKEN = "declaration-secret" }\n'
                    '[hosts."alice@example.test"]\nalias = "work"\n')
    fragment.write_text('# fragment\n[mounts]\n# keep mount comment\n"/legacy/" = "files"\n'
                        '"/photos" = { source = "files", mode = "0500" } # keep inline comment\n')

    def run(*args, ok=True):
        result = subprocess.run([client, "-F", str(main), *map(str,args)], cwd=root, env=env,
                                capture_output=True, text=True, timeout=10)
        assert (result.returncode == 0) == ok, (args, result)
        return result

    def data(*args):
        return json.loads(run(*args).stdout)

    original_main = main.read_text()
    rows = data("mount", "list")["entries"]
    assert any(r["path"] == "/legacy" and r["mode"] == "0777" and r["source_file"] == str(fragment) for r in rows)
    assert any(r["path"] == "/imported/imported" and r["editable"] is False for r in rows)
    assert data("mount", "show", "/photos")["read_only"] is True
    listed = run("resource", "list").stdout
    assert "declaration-secret" not in listed and "never-run-secret" not in listed and "import-secret" not in listed
    assert {r["path"] for r in json.loads(listed)["entries"]} == {"/local/secret", "/imported/imported"}
    assert not marker.exists()
    old = fragment.read_text()
    for args in [("mount","add","/legacy","files"), ("mount","remove","/missing"), ("mount","set","/missing","files"),
                 ("mount","add","/_users/me","files"), ("mount","add","/new","files","--mode","0888"),
                 ("mount","add","/new","resource:/missing"), ("resource","add","/imported/imported",'{command="x"}')]:
        run(*args, ok=False)
    assert main.read_text() == original_main and fragment.read_text() == old
    data("mount","set","/photos","./files")
    assert data("mount","show","/photos")["mode"] == "0500"
    assert "# keep inline comment" in fragment.read_text() and "# keep mount comment" in fragment.read_text()
    assert main.read_text() == original_main
    data("mount","set","/legacy","--mode","0700")
    assert data("mount","show","/legacy")["key"] == "/legacy/"
    assert data("mount","show","/legacy")["source"] == "files"
    assert data("mount","show","/legacy")["mode"] == "0700"
    receipt = data("mount","add","/data","files","--host","work","--fragment","20-mounts.toml")
    assert receipt["path"] == str(fragment)
    assert data("mount","show","/data","--host","work")["mode"] == "0700"
    run("mount","show","/data",ok=False)
    run("mount","add","/data","files",ok=False)
    assert any(row["path"] == "/data" for row in data("mount","list","--host","work")["entries"])
    data("resource","add","/local/test",'{ command = "never-run", args = ["secret-arg"] }')
    data("mount","add","/provider","resource:/local/test")
    assert data("resource","show","/local/test")["mounts"] == [{"path":"/provider","host":None}]
    run("resource","remove","/local/test",ok=False)
    run("resource","set","/missing",'{command="never-run"}',ok=False)
    run("resource","add","/bad","123",ok=False)
    run("resource","add","/bad",'{ type = "http" }',ok=False)
    data("resource","set","/local/test",'{ command = "never-run", args = ["new-secret"] }')
    assert "new-secret" not in run("resource","show","/local/test").stdout
    data("mount","remove","/provider")
    data("resource","remove","/local/test")
    # Remove the imported mount to avoid contacting a provider when listing
    # native fixture paths; the declarations above proved no provider was run.
    main.write_text(main.read_text().replace("mount = true","mount = false"))
    live = data("resource","ls","/data","--target","work")
    assert any(entry["name"] == "hello.txt" for entry in live["entries"]), live
    live = data("resource","ls","/data/semi;colon","--target","work")
    assert any(entry["name"] == "nested.txt" for entry in live["entries"]), live
    data("mount","set","/data","--host","work","--mode","0000")
    run("resource","ls","/data","--target","work",ok=False)
    run("resource","ls","/data/../../etc",ok=False)
    run("resource","ls","/data","--unknown",ok=False)
    env.pop("SSMCP_TEST_MISSING_CONSUMER_TOKEN", None)
    run("resource","ls","/data","--remote","https://127.0.0.1:1/mcp",
        "--token-env","SSMCP_TEST_MISSING_CONSUMER_TOKEN",ok=False)
    assert not marker.exists()
    data("mount","remove","/data","--host","work")
    data("mount","remove","/legacy")
    run("mount","show","/legacy",ok=False)
    run("config","validate")
    result = subprocess.run([client, "-F", "-", "mount", "add", "/abc", "files"], input="", env=env, text=True, capture_output=True, timeout=5)
    assert result.returncode != 0
    assert "FUSE" in run("mount","--help").stdout
    absent = root / "absent.toml"
    def absent_run(*args):
        return subprocess.run([client, "-F", str(absent), *args], cwd=root, env=env, capture_output=True, text=True, timeout=5)
    assert absent_run("mount","list").returncode != 0 and not absent.exists()
    assert absent_run("mount","add","/new","files").returncode == 0 and absent.exists()
    assert json.loads(absent_run("mount","show","/new").stdout)["mode"] == "0700"

print("PASS persistent mount/resource CLI, source ownership, redaction and one-level permission-checked listing")
