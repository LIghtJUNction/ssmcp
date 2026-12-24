#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
source "$here/packaging/magisk/src/ssmcp/shell.sh"
owner="$(id -u):$(id -g)"
work=$(mktemp -d); trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
root=$work/root; bin=$root/bin; payload=$work/companion
mkdir -p "$bin" "$payload"
for name in curl aria2c cacert.pem; do printf '%s\n' "$name" > "$payload/$name"; chmod 755 "$payload/$name"; done
chmod 644 "$payload/cacert.pem"
# No companion means no new tools, even if a bundled fallback has names.
ssmcp_download_runtime "$root" "$bin" '' install
[[ ! -e "$root/download-tools" ]]
# Incomplete or unsafe trio is never selected.
chmod 666 "$payload/cacert.pem"
ssmcp_download_runtime "$root" "$bin" "$payload" install
[[ ! -e "$bin/curl" ]]; chmod 644 "$payload/cacert.pem"
mv "$payload/curl" "$payload/original"; ln -s original "$payload/curl"
ssmcp_download_runtime "$root" "$bin" "$payload" install
[[ ! -e "$bin/curl" ]]; rm "$payload/curl"; mv "$payload/original" "$payload/curl"
# Never overwrite user-provided destination names.
printf user > "$bin/curl"
if ssmcp_download_runtime "$root" "$bin" "$payload" install; then exit 1; fi
[[ $(cat "$bin/curl") == user ]]; rm "$bin/curl"
# Opt-in module payload, idempotent and updateable.
ssmcp_download_runtime "$root" "$bin" "$payload" install
for name in curl aria2c cacert.pem; do [[ $(readlink "$bin/$name") == "../download-tools/$name" ]]; cmp "$bin/$name" "$payload/$name"; done
ssmcp_download_runtime "$root" "$bin" "$payload" install
printf update >> "$payload/curl"
ssmcp_download_runtime "$root" "$bin" "$payload" install
cmp "$bin/curl" "$payload/curl"
# Link attack and hard links fail the complete trio validation, remove only our links.
ln "$payload/aria2c" "$payload/badlink"
ssmcp_download_runtime "$root" "$bin" "$payload" install
[[ ! -e "$bin/curl" && ! -e "$root/download-tools" ]]; rm "$payload/badlink"
ssmcp_download_runtime "$root" "$bin" "$payload" install
printf retained > "$root/download-tools/custom"
ssmcp_download_runtime "$root" "$bin" '' remove
[[ ! -e "$bin/curl" && $(cat "$root/download-tools/custom") == retained ]]
rm "$root/download-tools/custom"
ssmcp_download_runtime "$root" "$bin" '' remove
[[ ! -e "$root/download-tools" ]]
# The base and user files stay unchanged.
printf base > "$bin/bash"
ssmcp_download_runtime "$root" "$bin" '' remove
[[ $(cat "$bin/bash") == base ]]
echo 'PASS optional download runtime install/update/disable/conflict/hard-link fixtures'
