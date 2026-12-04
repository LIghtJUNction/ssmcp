# Shared by the installer, supervisor, and action menu.
prepare_ssmcp_directory() {
    umask 077
    owner=$(id -u) || return 1
    SSMCP_STATE=${SSMCP_STATE:-/data/adb/ssmcp}
    [ ! -L "$SSMCP_STATE" ] && mkdir -p "$SSMCP_STATE" &&
        [ "$(stat -c %u "$SSMCP_STATE")" = "$owner" ] && chmod 0700 "$SSMCP_STATE"
}

prepare_ssmcp_state() {
    prepare_ssmcp_directory || return 1
    for file in start.sh config.toml ssmcp.env FIRST-RUN.txt; do
        dest=$SSMCP_STATE/$file
        [ ! -L "$dest" ] || return 1
        if [ ! -e "$dest" ]; then
            (set -C; cat "$MODDIR/defaults/$file" >"$dest") || return 1
        fi
        [ -f "$dest" ] && [ "$(stat -c %u "$dest")" = "$owner" ] && chmod 0600 "$dest" || return 1
    done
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
    if command -v flock >/dev/null 2>&1; then
        flock -n "$1"
        return
    fi
    for ssmcp_busybox in /data/adb/magisk/busybox /data/adb/ksu/bin/busybox; do
        if [ -x "$ssmcp_busybox" ]; then
            "$ssmcp_busybox" flock -n "$1"
            return
        fi
    done
    printf '%s\n' 'SSMCP needs flock from Android or the root manager.' >&2
    return 1
}

live_ssmcp_pid() {
    IFS=' ' read -r ssmcp_pid ssmcp_started 2>/dev/null <"$SSMCP_STATE/supervisor.pid" || return 1
    case "$ssmcp_pid" in ''|*[!0-9]*|0|1) return 1 ;; esac
    [ -n "$ssmcp_started" ] && [ "$(ssmcp_process_start "$ssmcp_pid")" = "$ssmcp_started" ] || return 1
    printf '%s\n' "$ssmcp_pid"
}
