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
        [ "$(cat "$marker")" = 1 ]
)

ssmcp_download_generation_name() (
    case "$1" in gen.????????) ;; *) exit 1 ;; esac
    case "${1#gen.}" in *[!A-Za-z0-9]*) exit 1 ;; esac
)

ssmcp_download_generation() (
    dir=$1 mode=$2
    ssmcp_download_generation_name "${dir##*/}" || exit 1
    [ -d "$dir" ] && [ ! -L "$dir" ] || exit 1
    case "$(stat -c %u:%g:%a "$dir")" in "$owner:755") ;; "$owner:700") [ "$mode" = cleanup ] || exit 1 ;; *) exit 1 ;; esac
    marker=$dir/.ssmcp-download-generation
    [ -f "$marker" ] && [ ! -L "$marker" ] &&
        [ "$(stat -c %u:%g:%a:%h:%s "$marker")" = "$owner:444:1:2" ] &&
        [ "$(cat "$marker")" = 1 ] || exit 1
    for f in "$dir"/* "$dir"/.[!.]* "$dir"/..?*; do
        [ -e "$f" ] || [ -L "$f" ] || continue
        case "${f##*/}" in .ssmcp-download-generation) continue ;; curl|aria2c|cacert.pem) ;; *) exit 1 ;; esac
        [ -f "$f" ] && [ ! -L "$f" ] || exit 1
        case "${f##*/}:$(stat -c %u:%g:%a:%h "$f")" in
            curl:"$owner:555:1"|aria2c:"$owner:555:1"|cacert.pem:"$owner:444:1") ;;
            curl:"$owner:600:1"|aria2c:"$owner:600:1"|cacert.pem:"$owner:600:1") [ "$mode" = cleanup ] || exit 1 ;;
            *) exit 1 ;;
        esac
    done
    if [ "$mode" = ready ]; then
        for name in curl aria2c cacert.pem; do [ -s "$dir/$name" ] || exit 1; done
    fi
)

# Only delete our marked generations, never unknown directories or entries.
ssmcp_download_collect() (
    storage=$1 keep=$2
    for dir in "$storage"/gen.*; do
        [ -d "$dir" ] && [ "${dir##*/}" != "$keep" ] || continue
        if ssmcp_download_generation "$dir" cleanup; then
            rm -f "$dir/curl" "$dir/aria2c" "$dir/cacert.pem" "$dir/.ssmcp-download-generation" && rmdir "$dir" || exit 1
        fi
    done
    # A crash can leave a not-yet-published pointer. It is never used to run tools.
    for link in "$storage"/.publish.gen.*; do
        [ -L "$link" ] || continue
        name=${link##*/.publish.}
        target=$(readlink "$link") || exit 1
        # Android atomic exchange leaves the old pointer at the staged name.
        if ssmcp_download_generation_name "$name" && ssmcp_download_generation_name "$target"; then rm -f "$link" || exit 1; fi
    done
)

# Toybox mv -T rejects an existing symlink to a directory. Android's -x is
# rename_exchange directly (no unlink or copy fallback). The absent case is a
# same-filesystem rename; GNU mv -T is used only by non-Android test fixtures.
ssmcp_download_publish() (
    staged=$1 live=$2 previous=$3
    if [ -d /system/bin ]; then
        [ -x /system/bin/toybox ] || exit 1
        if [ -n "$previous" ]; then
            /system/bin/toybox mv -x "$staged" "$live"
        else
            /system/bin/toybox mv -T "$staged" "$live"
        fi
    else
        mv -T "$staged" "$live"
    fi
)

ssmcp_download_runtime() (
    root=$1 bin=$2 source=$3 mode=$4
    # Serialize all optional provisioning and collection on the already verified
    # runtime directory inode. Kernel lock ownership disappears on process exit.
    exec 9< "$root" || exit 1
    flock -xn 9 || exit 1
    storage=$root/download-tools
    current=$storage/current
    if [ "$mode" != install ] || [ -z "$source" ] || ! ssmcp_download_source "$source"; then
        # Unpublish the complete generation first; all three links then dangle
        # together. A crash during link cleanup cannot leave partial live tools.
        if ssmcp_download_storage "$storage" && [ -L "$current" ]; then
            name=$(readlink "$current") || exit 1
            if ssmcp_download_generation_name "$name"; then rm -f "$current" || exit 1; fi
        fi
        for name in curl aria2c cacert.pem; do
            dest=$bin/$name
            if [ -L "$dest" ] && [ "$(readlink "$dest")" = "../download-tools/current/$name" ]; then
                rm -f "$dest" || exit 1
            fi
        done
        if ssmcp_download_storage "$storage" && [ ! -e "$current" ] && [ ! -L "$current" ]; then
            ssmcp_download_collect "$storage" '' || exit 1
            # Keep an unexpected user-owned entry untouched.
            for f in "$storage"/* "$storage"/.[!.]* "$storage"/..?*; do
                [ -e "$f" ] || [ -L "$f" ] || continue
                [ "${f##*/}" = .ssmcp-download-runtime ] || exit 0
            done
            rm -f "$storage/.ssmcp-download-runtime" && rmdir "$storage" || exit 1
        fi
        exit 0
    fi
    for name in curl aria2c cacert.pem; do
        dest=$bin/$name
        if [ -L "$dest" ]; then
            [ "$(readlink "$dest")" = "../download-tools/current/$name" ] || exit 1
        else
            [ ! -e "$dest" ] || exit 1
        fi
    done
    if [ ! -e "$storage" ] && [ ! -L "$storage" ]; then
        initial=$(mktemp -d "$root/.download-storage.XXXXXXXX") || exit 1
        (umask 077; printf '1\n' > "$initial/.ssmcp-download-runtime") && chmod 0444 "$initial/.ssmcp-download-runtime" && chmod 0755 "$initial" || exit 1
        ssmcp_download_publish "$initial" "$storage" '' || exit 1
    fi
    ssmcp_download_storage "$storage" || exit 1
    previous=
    if [ -L "$current" ]; then
        previous=$(readlink "$current") || exit 1
        ssmcp_download_generation_name "$previous" && ssmcp_download_generation "$storage/$previous" ready || exit 1
        # Repair requests only when the existing live generation is complete.
        for name in curl aria2c cacert.pem; do [ -L "$bin/$name" ] || exit 1; done
        same=yes
        for name in curl aria2c cacert.pem; do cmp -s "$source/$name" "$current/$name" || same=no; done
        if [ "$same" = yes ]; then ssmcp_download_collect "$storage" "$previous"; exit $?; fi
    else
        [ ! -e "$current" ] || exit 1
    fi
    stage=$(mktemp -d "$storage/gen.XXXXXXXX") || exit 1
    name=${stage##*/}
    ssmcp_download_generation_name "$name" || exit 1
    (umask 077; printf '1\n' > "$stage/.ssmcp-download-generation") && chmod 0444 "$stage/.ssmcp-download-generation" || exit 1
    for file in curl aria2c cacert.pem; do
        perm=0555
        [ "$file" != cacert.pem ] || perm=0444
        (umask 077; cat "$source/$file" > "$stage/$file") && chmod "$perm" "$stage/$file" || exit 1
    done
    chmod 0755 "$stage" && ssmcp_download_generation "$stage" ready || exit 1
    # New installs create all three dangling links BEFORE the only publication
    # point. On updates the old complete generation remains reachable until it.
    for file in curl aria2c cacert.pem; do
        dest=$bin/$file
        [ -L "$dest" ] || ln -s "../download-tools/current/$file" "$dest" || exit 1
    done
    pointer=$storage/.publish.$name
    ln -s "$name" "$pointer" || exit 1
    # Flush the staged generation and link directory before publishing. Toybox
    # versions without -f support fall back to ordinary sync at module install.
    sync -f "$storage" 2>/dev/null || sync || exit 1
    ssmcp_download_publish "$pointer" "$current" "$previous" || exit 1
    sync -f "$storage" 2>/dev/null || sync || exit 1
    ssmcp_download_collect "$storage" "$name"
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
    for name in bash busybox jq rg ssmcp-doctor sudo su; do
        src=$unix/$name
        [ "$name" != sudo ] && [ "$name" != su ] || src=$MODDIR/bin/ssmcp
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
        echo 'SSMCP: optional download update unavailable; keeping the base runtime' >&2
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
