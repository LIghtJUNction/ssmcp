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

# The optional, separately installed download trio never participates in sudo
# policy or mount decisions. Expose only an all-valid companion payload, never
# the bundled fallback. A private marked directory avoids replacing user files.
ssmcp_download_source() (
    for name in curl aria2c cacert.pem; do
        src=$1/$name
        [ -f "$src" ] && [ -s "$src" ] && [ ! -L "$src" ] || exit 1
        size=$(stat -c %s "$src") || exit 1
        limit=134217728
        [ "$name" != cacert.pem ] || limit=2097152
        [ "$size" -gt 0 ] && [ "$size" -le "$limit" ] || exit 1
        case "$name:$(stat -c %u:%g:%a:%h "$src")" in
            curl:"$owner:755:1"|curl:"$owner:555:1"|aria2c:"$owner:755:1"|aria2c:"$owner:555:1"|cacert.pem:"$owner:644:1"|cacert.pem:"$owner:444:1") ;;
            *) exit 1 ;;
        esac
    done
)

ssmcp_download_storage() (
    storage=$1
    [ -d "$storage" ] && [ ! -L "$storage" ] &&
        [ "$(stat -c %u:%g:%a "$storage")" = "$owner:755" ] || exit 1
    marker=$storage/.ssmcp-download-runtime
    [ -f "$marker" ] && [ ! -L "$marker" ] &&
        [ "$(stat -c %u:%g:%a:%h:%s "$marker")" = "$owner:444:1:2" ] &&
        [ "$(cat "$marker")" = 1 ] || exit 1
    for f in "$storage"/* "$storage"/.[!.]* "$storage"/..?*; do
        [ -e "$f" ] || [ -L "$f" ] || continue
        case "${f##*/}" in .ssmcp-download-runtime) continue ;; curl|aria2c|cacert.pem) ;; *) exit 1 ;; esac
        [ -f "$f" ] && [ ! -L "$f" ] || exit 1
        case "${f##*/}:$(stat -c %u:%g:%a:%h "$f")" in
            curl:"$owner:555:1"|aria2c:"$owner:555:1"|cacert.pem:"$owner:444:1") ;;
            *) exit 1 ;;
        esac
    done
)

ssmcp_download_runtime() (
    root=$1 bin=$2 source=$3 mode=$4
    storage=$root/download-tools
    if [ "$mode" != install ] || [ -z "$source" ] || ! ssmcp_download_source "$source"; then
        # Only exact links created by this installer belong to us. Unlink on
        # disable/invalid payload even if an unexpected storage file exists.
        for name in curl aria2c cacert.pem; do
            dest=$bin/$name
            if [ -L "$dest" ] && [ "$(readlink "$dest")" = "../download-tools/$name" ]; then
                rm -f "$dest" || exit 1
            fi
        done
        if ssmcp_download_storage "$storage"; then
            rm -f "$storage/curl" "$storage/aria2c" "$storage/cacert.pem" "$storage/.ssmcp-download-runtime" || exit 1
            rmdir "$storage" || exit 1
        fi
        exit 0
    fi
    for name in curl aria2c cacert.pem; do
        dest=$bin/$name
        if [ -L "$dest" ]; then
            [ "$(readlink "$dest")" = "../download-tools/$name" ] || exit 1
        else
            [ ! -e "$dest" ] || exit 1
        fi
    done
    if [ ! -e "$storage" ] && [ ! -L "$storage" ]; then
        mkdir "$storage" && chmod 0755 "$storage" || exit 1
        (umask 077; printf '1\n' > "$storage/.ssmcp-download-runtime") && chmod 0444 "$storage/.ssmcp-download-runtime" || exit 1
    fi
    ssmcp_download_storage "$storage" || exit 1
    for name in curl aria2c cacert.pem; do
        perm=0555
        [ "$name" != cacert.pem ] || perm=0444
        temporary=$(mktemp "$storage/.install.XXXXXXXX") || exit 1
        if ! (cat "$source/$name" > "$temporary" && chmod "$perm" "$temporary" && mv -f "$temporary" "$storage/$name"); then
            rm -f "$temporary"
            exit 1
        fi
    done
    for name in curl aria2c cacert.pem; do
        dest=$bin/$name
        [ -L "$dest" ] || ln -s "../download-tools/$name" "$dest" || exit 1
    done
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

    # Optional download commands are exposed only after explicit installation
    # of the separately managed companion; they are not elevated or mounted.
    download_source=
    [ "$unix" != /data/adb/modules/ssmcp-unix/bin ] || download_source=$unix
    if ! ssmcp_download_runtime "$root" "$bin" "$download_source" "$mode"; then
        ssmcp_download_runtime "$root" "$bin" '' remove || true
        echo 'SSMCP: optional download tools unavailable; keeping the base runtime' >&2
    fi

    # Only direct relative busybox links belong to this installer. Keep any
    # user files, and refuse a conflict instead of following or replacing it.
    set -f
    managed=' '
    for name in $applets; do
        case "$name" in
            '['|'[['|true|false|printf|pwd|test) continue ;;
            su|sudo|login|sh|bash|busybox|jq|rg|curl|aria2c|cacert.pem|ssmcp-doctor|[!A-Za-z0-9]*|*[!A-Za-z0-9_.+-]*) exit 1 ;;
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
