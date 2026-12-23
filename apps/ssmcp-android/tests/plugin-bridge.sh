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
            -e "s@= 0:1@= $(id -u):1@g" > "$work/command"
    m="$work/module" sh "$work/command" < "$file"
}
bridge search "" > "$work/registry.json"
bridge list "" > "$work/list0.json"
bridge registry p2mcp > "$work/preset.json"
bridge inspect-file "" "$work/preset.json" > "$work/preview.json"
cmp "$work/preset.json" "$work/preview.json"
bridge install "" "$work/preview.json" > "$work/install.json"
bridge list "" > "$work/list1.json"
bridge inspect p2mcp > "$work/installed.json"
cmp "$work/preset.json" "$work/installed.json"
printf '{"unexpected":true}\n' > "$work/stale.json"
if bridge enable p2mcp "$work/stale.json"; then
    echo "stale review accepted" >&2; exit 1
else
    rc=$?; test "$rc" -eq 47
fi
bridge enable p2mcp "$work/installed.json" > "$work/enable.json"
bridge list "" > "$work/list2.json"
python3 - "$work/preset.json" "$work/candidate.json" <<'PY'
import json,sys
p=json.load(open(sys.argv[1]));p["version"]="99.0.1";json.dump(p,open(sys.argv[2],"w"))
PY
bridge inspect-file "" "$work/candidate.json" > "$work/review-update.json"
bridge update p2mcp "$work/review-update.json" > "$work/update.json"
bridge inspect p2mcp > "$work/updated.json"
bridge disable p2mcp > "$work/disable.json"
bridge list "" > "$work/list3.json"
bridge remove p2mcp > "$work/remove.json"
bridge list "" > "$work/list4.json"
# Real modern bridge, no reviewed JSON in argv: core returns a digest tied
# to the exact displayed manifest. An altered review must fail in the CLI.
bridge_extra(){
    java -cp "$work/classes" app.ssmcp.relay.PluginCommandTest "$@" |
        sed -e "s@/data/adb/ssmcp@$work/state@g" \
            -e "s@= 0:700@= $(id -u):700@g" \
            -e "s@= 0:1@= $(id -u):1@g" > "$work/command"
    m="$work/module" sh "$work/command"
}
digest(){ python3 -c 'import json,sys; print(json.load(sys.stdin)["fingerprint"])'; }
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
print("Android plugin bridge actual CLI import, enable stale rejection, update, disable and remove passed")
PY
