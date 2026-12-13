#!/system/bin/sh
MODDIR=${0%/*}
[ ! -e "$MODDIR/disable" ] && [ ! -e "$MODDIR/remove" ] || exit 0

# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
ssmcp_init_locale
prepare_ssmcp_directory || exit 1
[ ! -L "$SSMCP_STATE/supervisor.lock" ] || exit 1
exec 9>>"$SSMCP_STATE/supervisor.lock"
ssmcp_lock 9 || exit 0
[ ! -e "$SSMCP_STATE/paused" ] || exit 0
prepare_ssmcp_state || exit 1
# shellcheck source=packaging/magisk/src/ssmcp/shell.sh
. "$MODDIR/shell.sh"
ssmcp_runtime install || exit 1

export SSMCP_STATE
export SSMCP_ANDROID_MODULE="$MODDIR"
export HOME="$SSMCP_STATE"
export XDG_STATE_HOME="$SSMCP_STATE/.local/state"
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
    log "$(ssmcp_text supervisor_stopped)"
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

log "$(ssmcp_text supervisor_starting)"
set --
# shellcheck disable=SC1091
. "$SSMCP_STATE/start.sh" || exit 1
if [ "$#" -eq 0 ]; then
    ssmcp_text publisher_missing_target
    exit 0
fi
"$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" connecting || exit 1

while [ ! -e "$SSMCP_STATE/paused" ]; do
    log "$(ssmcp_text publisher_starting)"
    "$@" </dev/null 9>&- &
    running=$!
    wait "$running"
    result=$?
    running=
    [ "$result" -ne 0 ] || break
    # The bundled locale controls the format and supplies one substitution.
    # shellcheck disable=SC2059
    log "$(printf "$(ssmcp_text publisher_retry)" "$result")"
    "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" failed || break
    sleep 15 9>&- &
    running=$!
    wait "$running"
    running=
    "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" connecting || break
done
