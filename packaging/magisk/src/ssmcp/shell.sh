# shellcheck shell=sh
# Run from the root installer or supervisor, never from the agent's PATH.
# /data/adb is intentionally inaccessible after dropping privileges.
# A separately installed Magisk runtime may replace only the four Unix tools.
# The main module always owns sudo, doctor, HOME, policy and configuration.
# An incomplete, disabled or unsafe add-on is ignored as a unit.
ssmcp_unix_payload() (
    addon=/data/adb/modules/ssmcp-unix
    for flag in disable remove; do
        [ ! -e "$addon/$flag" ] && [ ! -L "$addon/$flag" ] || exit 1
    done
    for dir in "$addon" "$addon/bin"; do
        [ -d "$dir" ] && [ ! -L "$dir" ] &&
            [ "$(stat -c %u:%g:%a "$dir")" = "$owner:755" ] || exit 1
    done
    api=$addon/runtime-api
    [ -f "$api" ] && [ ! -L "$api" ] &&
        [ "$(stat -c %u:%g:%a:%h:%s "$api")" = "$owner:644:1:2" ] &&
        [ "$(cat "$api")" = 1 ] || exit 1
    for name in bash busybox jq rg; do
        src=$addon/bin/$name
        [ -f "$src" ] && [ -s "$src" ] && [ ! -L "$src" ] || exit 1
        case "$(stat -c %u:%g:%a:%h "$src")" in
            "$owner:755:1"|"$owner:555:1") ;;
            *) exit 1 ;;
        esac
    done
    printf '%s\n' "$addon/bin"
)

ssmcp_runtime() (
    root=/data/local/ssmcp
    bin=$root/bin
    owner=0:0
    agent=9999:9999
    mode=$1
    umask 077
    unix=$(ssmcp_unix_payload) || unix=$MODDIR/bin
    [ "$(id -u)" = "${owner%:*}" ] || exit 1
    for dir in "$root" "$bin"; do
        [ ! -L "$dir" ] || exit 1
        if [ ! -e "$dir" ]; then
            [ "$mode" != remove ] || exit 0
            mkdir "$dir" && chmod 0755 "$dir" || exit 1
        fi
        [ -d "$dir" ] && [ "$(stat -c %u:%g:%a "$dir")" = "$owner:755" ] || exit 1
    done

    if [ "$mode" = remove ]; then
        applets=
    else
        for dir in "$root/home" "$root/tmp"; do
            [ ! -L "$dir" ] || exit 1
            if [ ! -e "$dir" ]; then
                mkdir "$dir" && chown "$agent" "$dir" || exit 1
            fi
            [ -d "$dir" ] && [ "$(stat -c %u:%g "$dir")" = "$agent" ] &&
                chmod 0700 "$dir" || exit 1
        done
        applets=$("$unix/busybox" --list) || exit 1
        [ -n "$applets" ] || exit 1
    fi

    # Copy to a sibling first. Replacing a running binary never truncates it.
    for name in bash busybox jq rg ssmcp-doctor sudo; do
        src=$unix/$name
        [ "$name" != sudo ] || src=$MODDIR/bin/ssmcp
        [ "$name" != ssmcp-doctor ] || src=$MODDIR/ssmcp-doctor
        if [ "$mode" != remove ]; then
            [ -s "$src" ] && [ -f "$src" ] && [ ! -L "$src" ] || exit 1
        fi
        dest=$bin/$name
        [ ! -L "$dest" ] || exit 1
        if [ -e "$dest" ]; then
            [ -f "$dest" ] && [ "$(stat -c %u:%h "$dest")" = "${owner%:*}:1" ] || exit 1
            if cmp -s "$src" "$dest"; then
                if [ "$mode" = remove ]; then
                    rm -f "$dest" || exit 1
                else
                    chmod 0555 "$dest" || exit 1
                fi
                continue
            fi
        fi
        [ "$mode" != remove ] || continue
        tmp=$(mktemp "$bin/.install.XXXXXXXX") || exit 1
        if ! (cat "$src" >"$tmp" && chmod 0555 "$tmp" && mv -f "$tmp" "$dest"); then
            rm -f "$tmp"
            exit 1
        fi
    done

    # Only direct relative busybox links belong to this installer. Keep any
    # user files, and refuse a conflict instead of following or replacing it.
    set -f
    managed=' '
    for name in $applets; do
        case "$name" in
            '['|'[['|true|false|printf|pwd|test) continue ;;
            su|sudo|login|sh|bash|busybox|jq|rg|ssmcp-doctor|[!A-Za-z0-9]*|*[!A-Za-z0-9_.+-]*) exit 1 ;;
        esac
        managed="$managed$name "
        dest=$bin/$name
        if [ -L "$dest" ]; then
            [ "$(readlink "$dest")" = busybox ] || exit 1
        else
            [ ! -e "$dest" ] && ln -s busybox "$dest" || exit 1
        fi
    done
    set +f
    for dest in "$bin"/*; do
        [ -L "$dest" ] || continue
        case "$managed" in *" ${dest##*/} "*) continue ;; esac
        if [ "$(readlink "$dest")" = busybox ]; then
            rm -f "$dest" || exit 1
        fi
    done

    if [ "$mode" = remove ]; then
        # Do not follow links or remove user data from non-empty directories.
        rmdir "$bin" "$root/home" "$root/tmp" "$root" 2>/dev/null || true
    fi
)
