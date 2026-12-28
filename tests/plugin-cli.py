"""Exercise plugin management and actual MCP transport via the offline CLI."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

client = str(Path(sys.argv[1]).resolve())

with tempfile.TemporaryDirectory(prefix="ssmcp-plugin-cli-") as tmp:
    root = Path(tmp)
    config = root / "custom.toml"
    fragment_dir = root / "custom.d"
    fragment_dir.mkdir()
    config.write_text('publisher_name = "plugin-fixture"\n', encoding="utf-8")
    untouched = fragment_dir / "10-existing.toml"
    untouched.write_text('# keep this\n[mounts]\n"/existing" = {mode="0555"}\n', encoding="utf-8")
    original_config = config.read_bytes()
    original_fragment = untouched.read_bytes()
    marker = root / "started"
    server = root / "stdio_fixture.py"
    server.write_text("""import json, pathlib, sys
pathlib.Path(sys.argv[1]).write_text("started")
for line in sys.stdin:
    req=json.loads(line)
    if "id" not in req:
        continue
    method=req["method"]
    if method=="server/discover":
        result={"supportedVersions":["2026-07-28"],"capabilities":{"tools":{}},"resultType":"complete"}
    elif method=="tools/list":
        result={"tools":[{"name":"echo","description":"Synthetic echo",
                "inputSchema":{"type":"object","properties":{"value":{"type":"string"}},"required":["value"]}}]}
    elif method=="tools/call":
        result={"content":[{"type":"text","text":req["params"]["arguments"]["value"]}]}
    elif method=="resources/list":
        result={"resources":[]}
    elif method=="resources/templates/list":
        result={"resourceTemplates":[]}
    else:
        result={}
    print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}), flush=True)
""", encoding="utf-8")

    env = {**os.environ, "XDG_CONFIG_HOME": str(root/"xdg"),
           "XDG_STATE_HOME": str(root/"state")}
    def run(*args, ok=True):
        result = subprocess.run([client, "-F", str(config), *map(str, args)],
                                env=env, cwd=root, text=True, capture_output=True,
                                timeout=20)
        assert (result.returncode == 0) == ok, (args, result)
        return result

    def inspect_review(id, *opts):
        result = json.loads(run("plugin", "inspect", id, *opts, "--fingerprint").stdout)
        assert len(result["fingerprint"]) == 64
        return result

    def manifest(id="fixture", version="1.0.0", *, body=None):
        if body is None:
            body = (
                f'[resources."/{id}"]\n'
                'type = "stdio"\n'
                f'command = {json.dumps(sys.executable)}\n'
                f'args = [{json.dumps(str(server))}, {json.dumps(str(marker))}, "synthetic-literal-secret-not-a-credential"]\n'
                f'[mounts]\n"/{id}" = "resource:/{id}"\n'
            )
        return {"schema_version":1, "id":id, "name":"Synthetic fixture",
                "version":version, "description":"Test only",
                "homepage":"https://example.com/plugin", "config":body}

    def save(value, name="plugin.json"):
        p = root / name
        p.write_text(json.dumps(value), encoding="utf-8")
        return p

    runtime = json.loads(run("plugin", "runtimes").stdout)
    assert runtime["supported"] is False and runtime["runtimes"] == []
    listing = run("plugin", "search").stdout
    assert "p2mcp" in listing and "desktop-commander" in listing, listing
    assert "desktop-commander" in run("plugin", "search", "desktop").stdout
    assert "desktop-commander" in run("plugin", "inspect", "desktop-commander").stdout
    assert json.loads(run("plugin", "inspect", "desktop-commander", "--registry").stdout)["id"] == "desktop-commander"
    run("plugin", "inspect", "not-registered", "--registry", ok=False)
    template = json.loads(run("plugin", "init", "my-plugin").stdout)
    assert template["id"] == "my-plugin" and template["schema_version"] == 1
    file = save(manifest())
    run("plugin", "validate", file)
    assert json.loads(run("plugin", "publish", file).stdout) == manifest()
    run("plugin", "inspect", file)
    installed_result = run("plugin", "install", file)
    assert "synthetic-literal-secret-not-a-credential" not in installed_result.stderr + installed_result.stdout
    local_view = json.loads(run("plugin", "config", "fixture").stdout)
    assert local_view["kind"] == "mcp-resource" and local_view["fields"] == []
    assert local_view["source"] == "installed" and local_view["enabled"] is False
    assert local_view["capabilities"]["stdio_runs_as_publisher"] is True
    assert not local_view["capabilities"]["installs_program"]
    assert str(marker) not in json.dumps(local_view) and str(server) not in json.dumps(local_view)
    run("plugin", "configure", "fixture", "command", "123", "456", ok=False)
    assert not marker.exists(), "inspection or disabled installation started a process"
    enabled = fragment_dir / "plugin-fixture.toml"
    disabled = fragment_dir / "plugin-fixture.toml.disabled"
    assert disabled.is_file() and not enabled.exists()
    assert "fixture" in run("plugin", "list").stdout
    run("plugin", "install", file, ok=False)
    run("plugin", "enable", "fixture", ok=False)
    assert not marker.exists()
    run("plugin", "enable-exact", "fixture", "0"*64, "--yes", ok=False)
    assert disabled.is_file() and not marker.exists()
    digest = inspect_review("fixture")["fingerprint"]
    assert "synthetic-literal-secret-not-a-credential" in inspect_review("fixture")["manifest"]["config"]
    receipt = run("plugin", "enable-exact", "fixture", digest, "--yes")
    assert "synthetic-literal-secret-not-a-credential" not in receipt.stderr + receipt.stdout
    assert enabled.is_file() and not disabled.exists()
    run("config", "validate")
    assert not marker.exists(), "config validation executed a program"
    files = run("shell", "ls /fixture").stdout
    assert "echo" in files and marker.exists(), files
    assert "Synthetic echo" in run("shell", "read /fixture/echo").stdout
    result = run("shell", 'exec /fixture/echo {"value":"plugin-e2e-marker"}').stdout
    assert "plugin-e2e-marker" in result, result

    newer = save(manifest(version="1.1.0"), "newer.json")
    old = enabled.read_bytes()
    run("plugin", "update", "fixture", newer, ok=False)
    assert enabled.read_bytes() == old
    run("plugin", "update", "fixture", newer, "--yes")
    assert "1.1.0" in run("plugin", "list").stdout
    run("plugin", "disable", "fixture")
    assert disabled.is_file() and not enabled.exists()
    run("plugin", "remove", "fixture")
    assert not enabled.exists() and not disabled.exists()

    # An unmanaged file must never be overwritten, even if its filename
    # matches the plugin manager's reserved pattern.
    disabled.write_text("# manually managed\n", encoding="utf-8")
    run("plugin", "install", file, ok=False)
    assert disabled.read_text(encoding="utf-8") == "# manually managed\n"
    disabled.unlink()

    # Do not follow a symlink at either plugin path, or delete its target.
    target = root / "outside.toml"
    target.write_text("# outside\n", encoding="utf-8")
    if os.name == "posix":
        disabled.symlink_to(target)
        run("plugin", "install", file, ok=False)
        assert disabled.is_symlink() and target.read_text(encoding="utf-8") == "# outside\n"
        disabled.unlink()
    run("plugin", "install", file)
    original = disabled.read_bytes()
    disabled.write_bytes(original + b"# unrelated local edit\n")
    run("plugin", "remove", "fixture", ok=False)
    assert disabled.read_bytes() == original + b"# unrelated local edit\n"
    disabled.write_bytes(original)
    run("plugin", "remove", "fixture")

    # Reject cross-plugin mounts, raw shell paths, unrelated configuration,
    # secret files and path-traversing plugin IDs before creating a fragment.
    for value in [
        manifest(id="../escape", body='[resources."/fixture"]\ntype="stdio"\ncommand="no"\n[mounts]\n"/fixture"="resource:/fixture"\n'),
        manifest(body='[mounts]\n"/fixture"="/bin/sh"\n'),
        manifest(body='[resources."/other"]\ntype="stdio"\ncommand="no"\n[mounts]\n"/fixture"="resource:/other"\n'),
        manifest(body='publisher_name="override"\n'),
        manifest(body='[resources."/fixture"]\ntype="streamable-http"\nurl="https://example.com/mcp"\nbearer_token_file="/private/token"\n[mounts]\n"/fixture"="resource:/fixture"\n'),
    ]:
        bad = save(value, "bad.json")
        run("plugin", "validate", bad, ok=False)
        run("plugin", "install", bad, ok=False)
    assert not enabled.exists() and not disabled.exists()

    # Collision with unrelated configuration must fail without overwriting it.
    conflict = fragment_dir / "90-conflict.toml"
    conflict.write_text('[mounts]\n"/fixture"={mode="0555"}\n', encoding="utf-8")
    previous = conflict.read_bytes()
    run("plugin", "install", file, "--enable", ok=False)
    assert conflict.read_bytes() == previous and not enabled.exists()
    if disabled.exists():
        run("plugin", "remove", "fixture")
    conflict.unlink()
    # Existing p2mcp installer wrote a host-specific mount using the
    # user's non-default listener port and a token *reference*. A plugin
    # install must not adopt it, rewrite credentials, or alter other hosts.
    legacy = fragment_dir / "50-legacy-p2mcp.toml"
    legacy.write_text('[resources."/local/p2mcp"]\nurl="http://127.0.0.1:7399/mcp"\nbearer_token_env_var="P2MCP_FIXTURE_TOKEN"\n'
                      '[hosts."example@example.test".mounts]\n"/p2mcp"="resource:/local/p2mcp"\n'
                      '[hosts."other@example.test".mounts]\n"/other"={mode="0555"}\n', encoding="utf-8")
    legacy_before = legacy.read_bytes()
    run("plugin", "install", "p2mcp", ok=False)
    run("plugin", "install", "p2mcp", "--enable", ok=False)
    run("plugin", "remove", "p2mcp", ok=False)
    assert legacy.read_bytes() == legacy_before
    assert not (fragment_dir / "plugin-p2mcp.toml").exists()
    assert not (fragment_dir / "plugin-p2mcp.toml.disabled").exists()
    legacy.unlink()
    registry_review = inspect_review("p2mcp", "--registry")
    run("plugin", "install-reviewed", "p2mcp", "0"*64, ok=False)
    run("plugin", "install-reviewed", "p2mcp", registry_review["fingerprint"])
    official_view = json.loads(run("plugin", "config", "p2mcp", "--registry").stdout)
    assert official_view["source"] == "registry" and official_view["enabled"] is None
    assert official_view["fields"][0]["key"] == "port"
    assert official_view["fields"][0]["value"] == official_view["fields"][0]["default"] == 7330
    assert official_view["capabilities"]["transport"] == ["streamable-http"]
    assert official_view["capabilities"]["runtime_status"] == "not_checked"
    assert official_view["capabilities"]["executes_install_scripts"] is False
    desktop_view = json.loads(run("plugin", "config", "desktop-commander").stdout)
    assert desktop_view["fields"] == [] and desktop_view["capabilities"]["stdio_runs_as_publisher"]
    before_review = inspect_review("p2mcp")
    before = before_review["manifest"]
    run("plugin", "configure", "p2mcp", "port", "7330", "7399")
    changed_view = json.loads(run("plugin", "config", "p2mcp").stdout)
    assert changed_view["fields"][0]["value"] == 7399
    assert changed_view["fields"][0]["minimum"] == 1 and changed_view["fields"][0]["maximum"] == 65535
    assert changed_view["enabled"] is False and changed_view["reviewed_registry_variant"]
    run("plugin", "configure", "p2mcp", "command", "7399", "7412", ok=False)
    run("plugin", "configure", "p2mcp", "port", "7330", "7412", ok=False)
    run("plugin", "update-reviewed", "p2mcp", registry_review["fingerprint"], ok=False)
    planned_review = inspect_review("p2mcp", "--update")
    planned = planned_review["manifest"]
    assert ":7399/mcp" in planned["config"]
    run("plugin", "update-reviewed", "p2mcp", planned_review["fingerprint"])
    run("plugin", "update", "p2mcp")
    assert json.loads(run("plugin", "config", "p2mcp").stdout)["fields"][0]["value"] == 7399
    after_review = inspect_review("p2mcp")
    after = after_review["manifest"]
    assert after == {**before, "config": before["config"].replace(":7330/mcp", ":7399/mcp")}
    assert (fragment_dir / "plugin-p2mcp.toml.disabled").is_file()
    run("plugin", "configure-port", "p2mcp", "7330", "7412", ok=False)
    run("plugin", "configure-port", "p2mcp", "7399", "0", ok=False)
    run("plugin", "enable-reviewed", "p2mcp", before_review["fingerprint"], "--yes", ok=False)
    run("plugin", "enable-reviewed", "p2mcp", after_review["fingerprint"], "--yes")
    run("plugin", "configure-port", "p2mcp", "7399", "7412", ok=False)
    run("plugin", "configure", "p2mcp", "port", "7399", "7412", ok=False)
    run("plugin", "update-reviewed", "p2mcp", registry_review["fingerprint"], "--yes", ok=False)
    assert json.loads(run("plugin", "config", "p2mcp").stdout)["fields"][0]["value"] == 7399
    run("config", "validate")
    run("plugin", "disable", "p2mcp")
    run("plugin", "remove", "p2mcp")
    run("config", "validate")
    # Exercise enhanced search filters, external registry files, SHA-256 pinning, and publish workflows.
    all_search = json.loads(run("plugin", "search").stdout)
    assert all_search["source"] == "bundled" and all_search["total"] >= 6
    http_only = json.loads(run("plugin", "search", "--transport", "streamable-http").stdout)
    assert [entry["id"] for entry in http_only["plugins"]] == ["p2mcp"]
    tag_only = json.loads(run("plugin", "search", "--tag", "official").stdout)
    assert len(tag_only["plugins"]) >= 4
    multi_token = json.loads(run("plugin", "search", "git stdio").stdout)
    assert multi_token["plugins"][0]["id"] == "mcp-git"
    run("plugin", "search", "--transport", "invalid", ok=False)

    pkg = json.loads(run("plugin", "publish", file, "--package").stdout)
    assert pkg["registry_status"] == "new" and pkg["registry_source"] == "bundled"
    assert len(pkg["fingerprint"]) == 64 and pkg["transports"] == ["stdio"]

    custom_registry = root / "custom-registry.json"
    pub1 = json.loads(run("plugin", "publish", file, "--into-registry", custom_registry).stdout)
    assert pub1["changed"] is True and pub1["count"] == 1 and pub1["previous_version"] is None
    pub2 = json.loads(run("plugin", "publish", file, "--into-registry", custom_registry).stdout)
    assert pub2["changed"] is False and pub2["previous_version"] == "1.0.0"

    reg_check = json.loads(run("plugin", "validate", "--registry-file", custom_registry).stdout)
    assert reg_check["valid"] is True and reg_check["count"] == 1 and reg_check["ids"] == ["fixture"]
    reg_sha = reg_check["sha256"]
    ext_search = json.loads(
        run("plugin", "search", "--registry-file", custom_registry, "--registry-sha256", reg_sha).stdout
    )
    assert ext_search["source"] == "file" and [e["id"] for e in ext_search["plugins"]] == ["fixture"]
    run("plugin", "search", "--registry-file", custom_registry, "--registry-sha256", "0" * 64, ok=False)
    run("plugin", "search", "--registry-url", "http://example.com/registry.json", ok=False)
    ext_inspected = json.loads(
        run("plugin", "inspect", "fixture", "--registry-file", custom_registry).stdout
    )
    assert ext_inspected["id"] == "fixture"
    run("plugin", "install", "fixture", "--registry-file", custom_registry)
    run("plugin", "remove", "fixture")
    # Exercise server-side wasmcp plugin manifest, snippet, registry search, and publish flows.
    dummy_wasm = root / "demo.wasm"
    dummy_wasm.write_bytes(b"\x00asm\x01\x00\x00\x00")
    wasm_init = json.loads(run("plugin", "wasm", "init", "demo-wasm", dummy_wasm).stdout)
    assert wasm_init["kind"] == "wasmcp-tool" and len(wasm_init["component"]["sha256"]) == 64
    wasm_manifest_file = root / "demo-wasm.json"
    wasm_manifest_file.write_text(json.dumps(wasm_init, indent=2), encoding="utf-8")

    wasm_val = json.loads(run("plugin", "wasm", "validate", wasm_manifest_file, "--check-file").stdout)
    assert wasm_val["valid"] is True and wasm_val["file_checked"] is True
    snippet = json.loads(run("plugin", "wasm", "snippet", wasm_manifest_file, "--disabled").stdout)
    assert "[[tools.wasm]]" in snippet["toml"] and "enabled = false" in snippet["toml"]

    wasm_pkg = json.loads(run("plugin", "wasm", "publish", wasm_manifest_file, "--package").stdout)
    assert wasm_pkg["registry_status"] == "new" and "[[tools.wasm]]" in wasm_pkg["receiver_toml"]

    wasm_registry = root / "wasm-registry.json"
    wp1 = json.loads(run("plugin", "wasm", "publish", wasm_manifest_file, "--into-registry", wasm_registry).stdout)
    assert wp1["changed"] is True and wp1["count"] == 1
    wp2 = json.loads(run("plugin", "wasm", "publish", wasm_manifest_file, "--into-registry", wasm_registry).stdout)
    assert wp2["changed"] is False

    wcheck = json.loads(run("plugin", "wasm", "validate", "--registry-file", wasm_registry).stdout)
    assert wcheck["valid"] is True and wcheck["ids"] == ["demo-wasm"]
    wsearch = json.loads(
        run("plugin", "wasm", "search", "demo", "--registry-file", wasm_registry, "--registry-sha256", wcheck["sha256"]).stdout
    )
    assert wsearch["total"] == 1 and wsearch["plugins"][0]["id"] == "demo-wasm"
    winspect = json.loads(
        run("plugin", "wasm", "inspect", "demo-wasm", "--registry-file", wasm_registry, "--fingerprint").stdout
    )
    assert winspect["manifest"]["id"] == "demo-wasm" and len(winspect["fingerprint"]) == 64

    assert config.read_bytes() == original_config and untouched.read_bytes() == original_fragment

print("PASS plugin registry, manifest validation, lifecycle, conflict isolation, actual stdio tool listing and invocation")
