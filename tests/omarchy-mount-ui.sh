#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
shell=${OMARCHY_SHELL_DIR:-/usr/share/omarchy/shell}
binary=$(realpath "${1:-$(command -v ssmcp)}")
command -v quickshell >/dev/null
test -r "$shell/Ui/Button.qml"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for module in Commons Ui services; do ln -s "$shell/$module" "$tmp/$module"; done
cp -r packaging/omarchy "$tmp/plugin"
cp tests/omarchy-mount-ui.qml "$tmp/shell.qml"
mkdir -p "$tmp/home/.local/bin" "$tmp/home/.config/ssmcp" "$tmp/runtime"
chmod 700 "$tmp/runtime"
ln -s "$binary" "$tmp/home/.local/bin/ssmcp"
cat > "$tmp/home/.config/ssmcp/config.toml" <<'TOML'
publisher_name = "fixture"
[background]
targets = ["demo@example.test"]
[hosts."demo@example.test"]
alias = "work"
[resources."/local/notes"]
type = "http"
url = "http://127.0.0.1:4100/mcp"
[mounts]
"/notes" = {source = "resource:/local/notes", mode = "0550"}
TOML
# No display server, accounts, real config, approval, or publisher process.
env -u WAYLAND_DISPLAY -u DISPLAY HOME="$tmp/home" XDG_RUNTIME_DIR="$tmp/runtime" \
  XDG_CONFIG_HOME="$tmp/home/.config" XDG_STATE_HOME="$tmp/home/.local/state" \
  QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software \
  timeout 25s quickshell --no-color -p "$tmp/shell.qml" 2>&1 | tee "$tmp/test.log"
grep -q 'PASS mount manager fixture' "$tmp/test.log"
if grep -q 'FAIL mount manager fixture' "$tmp/test.log"; then exit 1; fi
