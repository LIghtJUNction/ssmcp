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
for name in curl aria2c cacert.pem; do [[ $(readlink "$bin/$name") == "../download-tools/current/$name" ]]; cmp "$bin/$name" "$payload/$name"; done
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

# Interrupt after the actual write, link, or atomic publication operation.
# These fixture-only shell overrides are not injected into the shipped module.
for phase in first update; do
    for point in copy-curl copy-aria2c copy-cacert.pem link-curl link-aria2c link-cacert.pem pointer before-publish after-publish; do
        testroot=$work/crash-$phase-$point; testbin=$testroot/bin; old=$testroot/old; new=$testroot/new
        mkdir -p "$testbin" "$old" "$new"
        for name in curl aria2c cacert.pem; do
            printf 'old:%s\n' "$name" > "$old/$name"
            printf 'new:%s\n' "$name" > "$new/$name"
            chmod 755 "$old/$name" "$new/$name"
        done
        chmod 644 "$old/cacert.pem" "$new/cacert.pem"
        if [[ $phase == update ]]; then
            ssmcp_download_runtime "$testroot" "$testbin" "$old" install
            # Update reuses the previously published links: no link operations.
            [[ $point != link-* ]] || continue
        fi
        if (
            cat() { command cat "$@" || return; [[ $# != 1 || $1 != "$new/"* || $point != copy-${1##*/} ]] || exit 97; }
            ln() {
                command ln "$@" || return
                [[ $# != 3 || $3 != "$testbin/"* || $point != link-${3##*/} ]] || exit 97
                [[ $# != 3 || $3 != "$testroot/download-tools/.publish."* || $point != pointer ]] || exit 97
            }
            mv() {
                [[ $# != 3 || $3 != "$testroot/download-tools/current" || $point != before-publish ]] || exit 97
                command mv "$@" || return
                [[ $# != 3 || $3 != "$testroot/download-tools/current" || $point != after-publish ]] || exit 97
            }
            ssmcp_download_runtime "$testroot" "$testbin" "$new" install
        ); then echo "Expected interruption: $phase $point" >&2; exit 1; fi
        state=absent
        [[ $point != after-publish ]] || state=new
        [[ $phase != update || $point == after-publish ]] || state=old
        for name in curl aria2c cacert.pem; do
            if [[ $state == absent ]]; then [[ ! -e "$testbin/$name" ]]
            else [[ $(cat "$testbin/$name") == "$state:$name" ]]; fi
        done
        # A normal retry must publish a complete generation and collect stale staging.
        ssmcp_download_runtime "$testroot" "$testbin" "$new" install
        for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "new:$name" ]]; done
        current=$(readlink "$testroot/download-tools/current")
        [[ $(find "$testroot/download-tools" -maxdepth 1 -type d -name 'gen.*' | wc -l) == 1 ]]
        [[ -d "$testroot/download-tools/$current" ]]
        # Interruption immediately after unpublishing also makes every link dangling.
        if (
            rm() { command rm "$@" || return; [[ $# != 2 || $2 != "$testroot/download-tools/current" ]] || exit 97; }
            ssmcp_download_runtime "$testroot" "$testbin" '' remove
        ); then exit 1; fi
        for name in curl aria2c cacert.pem; do [[ ! -e "$testbin/$name" ]]; done
        ssmcp_download_runtime "$testroot" "$testbin" '' remove
        [[ ! -e "$testroot/download-tools" ]]
    done
done
echo 'PASS first-install/update interruption at every staged file, link and publication point; disable interruption and recovery'

# A concurrent install cannot collect an uncommitted generation or retire the
# current one, and a normal failed publication retains the previous generation.
testroot=$work/lock; testbin=$testroot/bin; old=$testroot/old; new=$testroot/new
mkdir -p "$testbin" "$old" "$new"
for name in curl aria2c cacert.pem; do
    printf 'old:%s\n' "$name" > "$old/$name"; printf 'new:%s\n' "$name" > "$new/$name"
    chmod 755 "$old/$name" "$new/$name"
done
chmod 644 "$old/cacert.pem" "$new/cacert.pem"
ssmcp_download_runtime "$testroot" "$testbin" "$old" install
(
    exec 8< "$testroot"
    flock -x 8
    if ssmcp_download_runtime "$testroot" "$testbin" "$new" install; then exit 1; fi
    for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "old:$name" ]]; done
)
if (
    mv() { [[ $# != 3 || $3 != "$testroot/download-tools/current" ]] || return 1; command mv "$@"; }
    ssmcp_download_runtime "$testroot" "$testbin" "$new" install
); then exit 1; fi
for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "old:$name" ]]; done
ssmcp_download_runtime "$testroot" "$testbin" "$new" install
for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "new:$name" ]]; done
echo 'PASS concurrent lock and failed atomic publication preserve complete prior generation'

testroot=$work/exchange; testbin=$testroot/bin; old=$testroot/old; new=$testroot/new
mkdir -p "$testbin" "$old" "$new"
for name in curl aria2c cacert.pem; do
    printf 'old:%s\n' "$name" > "$old/$name"; printf 'new:%s\n' "$name" > "$new/$name"
    chmod 755 "$old/$name" "$new/$name"
done
chmod 644 "$old/cacert.pem" "$new/cacert.pem"
ssmcp_download_runtime "$testroot" "$testbin" "$old" install
if (
    # Interruption immediately after the same Linux rename-exchange primitive
    # used by Android Toybox -x, before sync/collector has removed the old pointer.
    ssmcp_download_publish() {
        python3 - "$1" "$2" <<'PY'
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)
rename = libc.renameat2
rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
if rename(-100, os.fsencode(sys.argv[1]), -100, os.fsencode(sys.argv[2]), 2):
    raise OSError(ctypes.get_errno(), os.strerror(ctypes.get_errno()))
PY
        exit 97
    }
    ssmcp_download_runtime "$testroot" "$testbin" "$new" install
); then exit 1; fi
for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "new:$name" ]]; done
[[ $(find "$testroot/download-tools" -type l -name '.publish.gen.*' | wc -l) == 1 ]]
ssmcp_download_runtime "$testroot" "$testbin" "$new" install
[[ $(find "$testroot/download-tools" -type l -name '.publish.gen.*' | wc -l) == 0 ]]
[[ $(find "$testroot/download-tools" -maxdepth 1 -type d -name 'gen.*' | wc -l) == 1 ]]
for name in curl aria2c cacert.pem; do [[ $(cat "$testbin/$name") == "new:$name" ]]; done
echo 'PASS real Linux rename-exchange interruption, complete new pointer and stale old pointer cleanup'
