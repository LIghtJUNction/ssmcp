# Shared by the installer, supervisor, and action menu.
ssmcp_init_locale() {
    locale=${SSMCP_LANG:-}
    if [ -z "$locale" ] && command -v getprop >/dev/null 2>&1; then
        locale=$(getprop persist.sys.locale)
        [ -n "$locale" ] || locale=$(getprop ro.product.locale)
    fi
    case "${locale:-${LC_ALL:-${LC_MESSAGES:-${LANG:-en}}}}" in
        zh|zh-*|zh_*|zh.*) SSMCP_LANG=zh-CN ;;
        *) SSMCP_LANG=en ;;
    esac
    export SSMCP_LANG
}

ssmcp_text() (
    while IFS= read -r line; do
        case "$line" in
            "$1="*) printf '%s\n' "${line#*=}"; exit 0 ;;
        esac
    done <"$MODDIR/bin/locale-$SSMCP_LANG.txt"
    exit 1
)

ssmcp_template() {
    if [ "$1" = FIRST-RUN.txt ] && [ "$SSMCP_LANG" = zh-CN ]; then
        printf '%s\n' "$MODDIR/defaults/FIRST-RUN.zh-CN.txt"
    else
        printf '%s\n' "$MODDIR/defaults/$1"
    fi
}

prepare_ssmcp_directory() {
    umask 077
    owner=$(id -u) || return 1
    SSMCP_STATE=${SSMCP_STATE:-/data/adb/ssmcp}
    [ ! -L "$SSMCP_STATE" ] && mkdir -p "$SSMCP_STATE" &&
        [ "$(stat -c %u "$SSMCP_STATE")" = "$owner" ] && chmod 0700 "$SSMCP_STATE"
}

prepare_ssmcp_state() {
    prepare_ssmcp_directory || return 1
    fragments=$SSMCP_STATE/config.d
    [ ! -L "$fragments" ] && mkdir -p "$fragments" &&
        [ "$(stat -c %u "$fragments")" = "$owner" ] && chmod 0700 "$fragments" || return 1
    # A lost policy must never silently restore passwordless sudo on boot or
    # reinstall. Only first-time setup, migration and explicit reset create it.
    marker=$SSMCP_STATE/.shell-installed
    policy=$SSMCP_STATE/shell.toml
    [ ! -L "$marker" ] && [ ! -L "$policy" ] || return 1
    if [ ! -f "$policy" ]; then
        [ "${1:-}" = install ] && [ ! -e "$marker" ] && [ ! -e "$policy" ] || return 1
    else
        [ "$(stat -c %h "$policy")" = 1 ] || return 1
    fi
    for file in start.sh config.toml ssmcp.env shell.toml FIRST-RUN.txt; do
        dest=$SSMCP_STATE/$file
        [ ! -L "$dest" ] || return 1
        if [ ! -e "$dest" ]; then
            (set -C; cat "$(ssmcp_template "$file")" >"$dest") || return 1
        fi
        [ -f "$dest" ] && [ "$(stat -c %u "$dest")" = "$owner" ] && chmod 0600 "$dest" || return 1
    done
    if [ ! -e "$marker" ]; then
        (set -C; : >"$marker") || return 1
    fi
}

ssmcp_process_start() (
    line=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
    set -f
    # shellcheck disable=SC2086
    set -- ${line##*) }
    [ "$#" -ge 20 ] || return 1
    printf '%s\n' "${20}"
)

ssmcp_lock() {
    # Pass the lock through stdin so external tools receive an inherited descriptor.
    if command -v flock >/dev/null 2>&1; then
        flock -n 0 <&"$1"
        return
    fi
    for ssmcp_busybox in /data/adb/magisk/busybox /data/adb/ksu/bin/busybox; do
        if [ -x "$ssmcp_busybox" ]; then
            "$ssmcp_busybox" flock -n 0 <&"$1"
            return
        fi
    done
    ssmcp_text lock_required >&2
    return 1
}

live_ssmcp_pid() {
    IFS=' ' read -r ssmcp_pid ssmcp_started 2>/dev/null <"$SSMCP_STATE/supervisor.pid" || return 1
    case "$ssmcp_pid" in ''|*[!0-9]*|0|1) return 1 ;; esac
    [ -n "$ssmcp_started" ] && [ "$(ssmcp_process_start "$ssmcp_pid")" = "$ssmcp_started" ] || return 1
    printf '%s\n' "$ssmcp_pid"
}
