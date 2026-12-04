#!/system/bin/sh
MODDIR=${0%/*}
[ ! -e "$MODDIR/disable" ] && [ ! -e "$MODDIR/remove" ] || exit 0

# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
prepare_ssmcp_directory || exit 1
[ ! -L "$SSMCP_STATE/supervisor.lock" ] || exit 1
exec 9>>"$SSMCP_STATE/supervisor.lock"
ssmcp_lock 9 || exit 0
[ ! -e "$SSMCP_STATE/paused" ] || exit 0
prepare_ssmcp_state || exit 1

export SSMCP_STATE
export SSMCP_ANDROID_MODULE="$MODDIR"
export HOME="$SSMCP_STATE"
export PATH="$MODDIR/bin:/system/bin:/system/xbin:$PATH"
cd "$SSMCP_STATE" || exit 1

running=
logger_pid=
log() { printf '[%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$*"; }
stop() {
    if [ -n "$running" ]; then
        kill "$running" 2>/dev/null || true
        wait "$running" 2>/dev/null || true
    fi
    log "Publisher supervisor stopped."
    "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped || true
    rm -f "$SSMCP_STATE/supervisor.pid"
    if [ -n "$logger_pid" ]; then
        exec >/dev/null 2>&1
        wait "$logger_pid" 2>/dev/null || true
    fi
}
trap stop EXIT
trap 'exit 0' HUP INT TERM
log_pipe="$SSMCP_STATE/.log-$$"
mkfifo -m 600 "$log_pipe" || exit 1
"$MODDIR/bin/ssmcp" --android-log "$SSMCP_STATE/service.log" <"$log_pipe" 9>&- &
logger_pid=$!
exec >"$log_pipe" 2>&1
rm -f "$log_pipe"
start_time=$(ssmcp_process_start "$$") || exit 1
printf '%s %s\n' "$$" "$start_time" >"$SSMCP_STATE/supervisor.pid" || exit 1
[ ! -e "$SSMCP_STATE/paused" ] || exit 0

log "Starting publisher supervisor."
set --
# shellcheck disable=SC1091
. "$SSMCP_STATE/start.sh" || exit 1
if [ "$#" -eq 0 ]; then
    printf '%s\n' 'Edit /data/adb/ssmcp/start.sh and set the destination before starting.'
    exit 0
fi
"$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" connecting || exit 1

while [ ! -e "$SSMCP_STATE/paused" ]; do
    log "Starting publisher."
    "$@" </dev/null 9>&- &
    running=$!
    wait "$running"
    result=$?
    running=
    [ "$result" -ne 0 ] || break
    log "Publisher exited with status $result. Retrying in 15 seconds."
    "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" failed || break
    sleep 15 9>&- &
    running=$!
    wait "$running"
    running=
    "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" connecting || break
done
