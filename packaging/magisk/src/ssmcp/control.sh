#!/system/bin/sh
MODDIR=${0%/*}
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
ssmcp_init_locale
action=${1:-}
# Reset may only erase the module's private state directory.
if [ "$action" = reset ] && [ "${SSMCP_STATE:-/data/adb/ssmcp}" != /data/adb/ssmcp ]; then
    exit 1
fi
prepare_ssmcp_directory || exit 1
export SSMCP_STATE
[ ! -L "$SSMCP_STATE/control.lock" ] || exit 1
exec 8>>"$SSMCP_STATE/control.lock"
ssmcp_lock 8 || exit 1

stop_publisher() {
    [ ! -L "$SSMCP_STATE/paused" ] || return 1
    : >"$SSMCP_STATE/paused" || return 1
    if pid=$(live_ssmcp_pid); then
        kill "$pid" 2>/dev/null || ! live_ssmcp_pid >/dev/null || return 1
        attempts=0
        while live_ssmcp_pid >/dev/null; do
            attempts=$((attempts + 1))
            [ "$attempts" -lt 10 ] || return 1
            sleep 1
        done
    fi
}

# Maintenance spanning a publisher restart needs a single durable slot.
# An unfinished update may contain the only recoverable copy.
case "$action" in
    update-begin|update-finish)
        [ "$SSMCP_STATE" = /data/adb/ssmcp ] || exit 1
        run=$SSMCP_STATE/run
        slot=$run/update
        [ ! -L "$run" ] && mkdir -p "$run" &&
            [ "$(stat -c %u:%a "$run")" = "$owner:700" ] || exit 1
        if [ "$action" = update-begin ]; then
            mkdir "$slot" || { echo "Check unfinished update at $slot" >&2; exit 1; }
            mktemp -d "$slot/work.XXXXXXXX" || { rmdir "$slot"; exit 1; }
        else
            [ -d "$slot" ] && [ ! -L "$slot" ] &&
                [ "$(stat -c %u:%a "$slot")" = "$owner:700" ] || exit 1
            work=${2:-}
            case "$work" in "$slot"/work.????????) ;; *) exit 2 ;; esac
            case "${work#"$slot"/work.}" in *[!a-zA-Z0-9]*) exit 2 ;; esac
            [ -d "$work" ] && [ ! -L "$work" ] &&
                [ "$(stat -c %u:%a "$work")" = "$owner:700" ] || exit 1
            rm -rf -- "$work" && rmdir "$slot" || exit 1
        fi
        ;;
    start)
        [ ! -e "$MODDIR/disable" ] && [ ! -e "$MODDIR/remove" ] || exit 1
        prepare_ssmcp_state || exit 1
        rm -f "$SSMCP_STATE/paused"
        if ! live_ssmcp_pid >/dev/null; then
            nohup /system/bin/sh "$MODDIR/service.sh" </dev/null >/dev/null 2>&1 8>&- &
        fi
        ;;
    stop)
        stop_publisher || exit 1
        "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped
        ;;
    reset)
        for file in start.sh config.toml ssmcp.env shell.toml FIRST-RUN.txt; do
            template=$(ssmcp_template "$file")
            [ -f "$template" ] && [ -r "$template" ] || exit 1
        done
        stop_publisher || exit 1
        # The supervisor drains its logger before releasing this lock.
        [ ! -L "$SSMCP_STATE/supervisor.lock" ] || exit 1
        exec 9>>"$SSMCP_STATE/supervisor.lock"
        attempts=0
        until ssmcp_lock 9; do
            attempts=$((attempts + 1))
            [ "$attempts" -lt 10 ] || exit 1
            sleep 1
        done
        for entry in "$SSMCP_STATE"/* "$SSMCP_STATE"/.[!.]* "$SSMCP_STATE"/..?*; do
            case "${entry##*/}" in
                control.lock|supervisor.lock|paused) continue ;;
            esac
            rm -rf -- "$entry" || exit 1
        done
        prepare_ssmcp_state install || exit 1
        "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped
        ;;
    status)
        if ! live_ssmcp_pid >/dev/null; then
            "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped || exit 1
        fi
        "$MODDIR/bin/ssmcp" --android-status "$MODDIR" "$SSMCP_STATE"
        ;;
    *) exit 2 ;;
esac
