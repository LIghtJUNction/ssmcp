#!/usr/bin/env bash
# Real CLI lifecycle via the exact Android command builder using only a
# temporary unprivileged state dir. No su, no publisher or upstream process.
set -euo pipefail
cd "$(dirname "$0")/.."
cli=$(realpath "${1:?Usage: tests/plugin-bridge.sh /path/to/new/ssmcp}")
test -x "$cli"
work=$(mktemp -d /tmp/ssmcp-plugin-bridge.XXXXXX)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/state" "$work/module" "$work/classes"
mkdir -m 700 "$work/module/bin"
ln -s "$cli" "$work/module/bin/ssmcp"
printf 'publisher_name = "plugin-bridge-fixture"\n' > "$work/state/config.toml"
chmod 600 "$work/state/config.toml"
javac -encoding UTF-8 -d "$work/classes" src/app/ssmcp/relay/PluginCommand.java tests/PluginCommandTest.java
java -cp "$work/classes" app.ssmcp.relay.PluginCommandTest
bridge(){
    local op=$1 id=$2 file=${3:-/dev/null} size
    size=$(wc -c < "$file")
    java -cp "$work/classes" app.ssmcp.relay.PluginCommandTest --command "$op" "$id" "$size" |
        sed -e "s@/data/adb/ssmcp@$work/state@g" \
            -e "s@= 0:700@= $(id -u):700@g" \
            -e "s@= 0:600:1@= $(id -u):600:1@g" \
            -e "s@= 0:1@= $(id -u):1@g" > "$work/command" || return
    m="$work/module" sh "$work/command" < "$file"
}
bridge search "" > "$work/registry.json"
bridge list "" > "$work/list0.json"
bridge registry p2mcp > "$work/preset.json"
bridge_extra(){
    java -cp "$work/classes" app.ssmcp.relay.PluginCommandTest "$@" |
        sed -e "s@/data/adb/ssmcp@$work/state@g" \
            -e "s@= 0:700@= $(id -u):700@g" \
            -e "s@= 0:600:1@= $(id -u):600:1@g" \
            -e "s@= 0:1@= $(id -u):1@g" > "$work/command" || return
    m="$work/module" sh "$work/command"
}
digest(){ python3 -c 'import json,sys; print(json.load(sys.stdin)["fingerprint"])'; }
python3 - "$work/preset.json" "$work/candidate.json" <<'PY2'
import json,sys
p=json.load(open(sys.argv[1]));p["version"]="99.0.1";json.dump(p,open(sys.argv[2],"w"))
PY2
bridge inspect-file-reviewed "" "$work/candidate.json" > "$work/local-preview.json"
local_digest=$(digest < "$work/local-preview.json")
python3 - "$work/local-preview.json" "$work/local-reviewed.json" <<'PY2'
import json,sys
json.dump(json.load(open(sys.argv[1]))["manifest"],open(sys.argv[2],"w"))
PY2
size=$(wc -c < "$work/local-reviewed.json")
# Actual old CLI fixture rejects the fingerprint probe. The new importer may
# not fall back to a disabled install or raw update even on an older module.
mv "$work/module/bin/ssmcp" "$work/real-cli-link"
cat > "$work/module/bin/ssmcp" <<'SH2'
#!/bin/sh
case "$4" in
  install|update|enable) echo unsafe >> "$OLD_CLI_MARKER" ;;
esac
exit 2
SH2
chmod 700 "$work/module/bin/ssmcp"
export OLD_CLI_MARKER="$work/old-mutated"
if bridge_extra --install-local "$local_digest" "$size" < "$work/local-reviewed.json"; then
    echo "old CLI permitted local import" >&2; exit 1
fi
test ! -e "$OLD_CLI_MARKER"
mv "$work/module/bin/ssmcp" "$work/old-cli"
mv "$work/real-cli-link" "$work/module/bin/ssmcp"
if bridge_extra --install-local "$(printf '%064d' 0)" "$size" < "$work/local-reviewed.json"; then
    echo "invalid local fingerprint accepted" >&2; exit 1
fi
bridge_extra --install-local "$local_digest" "$size" < "$work/local-reviewed.json" > "$work/install.json"
bridge list "" > "$work/list1.json"
bridge inspect p2mcp > "$work/installed.json"
bridge_extra --review enable-exact p2mcp "$local_digest" > "$work/enable.json"
bridge list "" > "$work/list2.json"
# Legacy active local update must be unreachable even with explicit payload.
# Test with an actually active imported configuration and a simulated old CLI.
mv "$work/module/bin/ssmcp" "$work/real-cli-link"
cp "$work/old-cli" "$work/module/bin/ssmcp"
if bridge update p2mcp "$work/preset.json"; then
    echo "legacy update permitted" >&2; exit 1
fi
if bridge_extra --install-local "$local_digest" "$size" < "$work/local-reviewed.json"; then
    echo "old CLI permitted import over active ID" >&2; exit 1
fi
test ! -e "$OLD_CLI_MARKER"
rm "$work/module/bin/ssmcp"
mv "$work/real-cli-link" "$work/module/bin/ssmcp"
# Even the supported modern importer must not overwrite an active ID.
if bridge_extra --install-local "$local_digest" "$size" < "$work/local-reviewed.json"; then
    echo "local import overwrote existing active plugin" >&2; exit 1
fi
bridge inspect p2mcp > "$work/updated.json"
cmp "$work/installed.json" "$work/updated.json"
bridge disable p2mcp > "$work/disable.json"
bridge list "" > "$work/list3.json"
bridge remove p2mcp > "$work/remove.json"
bridge list "" > "$work/list4.json"
# Modern registry presets use only digest-reviewed operations.
official=$(bridge registry-reviewed p2mcp | digest)
bridge_extra --review install-reviewed p2mcp "$official" > "$work/modern-installed.json"
bridge config p2mcp > "$work/modern-config0.json"
bridge_extra --port p2mcp 7330 7399 > "$work/modern-port.json"
if bridge_extra --review enable-exact p2mcp "$official"; then
    echo "stale exact approval accepted" >&2; exit 1
fi
if bridge_extra --port p2mcp 7330 7400; then
    echo "stale port accepted" >&2; exit 1
fi
updated=$(bridge update-preview-reviewed p2mcp | digest)
bridge_extra --review update-reviewed p2mcp "$updated" > "$work/modern-update.json"
bridge config p2mcp > "$work/modern-config1.json"
fresh=$(bridge inspect-reviewed p2mcp | digest)
bridge_extra --review enable-exact p2mcp "$fresh" > "$work/modern-enable.json"
if bridge_extra --port p2mcp 7399 7400; then
    echo "enabled port mutation accepted" >&2; exit 1
fi
bridge disable p2mcp > "$work/modern-disable.json"
bridge remove p2mcp > "$work/modern-remove.json"
python3 - "$work" <<'PY'
import json,sys,pathlib
d=pathlib.Path(sys.argv[1])
def read(name):return json.loads((d/(name+".json")).read_text())
assert not read("list0")["plugins"]
assert {p["id"] for p in read("registry")["plugins"]}>={"p2mcp","desktop-commander"}
assert read("list1")["plugins"][0]["enabled"] is False
assert read("list2")["plugins"][0]["enabled"] is True
assert read("updated")["version"]=="99.0.1"
assert read("list3")["plugins"][0]["enabled"] is False
assert not read("list4")["plugins"]
assert read("modern-config0")["fields"][0]["value"]==7330
assert read("modern-config1")["fields"][0]["value"]==7399
assert not list((d/"state").glob(".plugin-review.*"))
assert (d/"state"/"config.toml").read_text()=='publisher_name = "plugin-bridge-fixture"\n'
print("Android plugin bridge: local disabled import, old/active update rejection, fingerprint and port CAS, official update, disable/remove passed")
PY
