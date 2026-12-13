# shellcheck shell=sh
# Run from the root installer or supervisor, never from the agent's PATH.
# /data/adb is intentionally inaccessible after dropping privileges.
ssmcp_runtime() (
    root=/data/local/ssmcp
    bin=$root/bin
    owner=0:0
    agent=9999:9999
    mode=$1
    umask 077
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
        applets=$("$MODDIR/bin/busybox" --list) || exit 1
        [ -n "$applets" ] || exit 1
    fi

    # Copy to a sibling first. Replacing a running binary never truncates it.
    for name in bash busybox jq rg ssmcp-doctor sudo; do
        src=$MODDIR/bin/$name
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
