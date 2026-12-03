#!/system/bin/sh
MODDIR=${0%/*}
[ ! -e "$MODDIR/disable" ] && [ ! -e "$MODDIR/remove" ] || exit 0

# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
prepare_ssmcp_state || exit 1
export SSMCP_STATE
export HOME="$SSMCP_STATE"
export XDG_RUNTIME_DIR="$SSMCP_STATE/run"
export PATH="$MODDIR/bin:/system/bin:/system/xbin:$PATH"
cd "$SSMCP_STATE" || exit 1

set --
# shellcheck disable=SC1091
. "$SSMCP_STATE/start.sh" || exit 1
[ "$#" -gt 0 ] || exit 0

exec >"$SSMCP_STATE/service.log" 2>&1
ssmcpd publish </dev/null &
daemon_pid=$!
client_pid=
stop() {
    if [ -n "$client_pid" ]; then
        kill "$client_pid" 2>/dev/null || true
    fi
    kill "$daemon_pid" 2>/dev/null || true
    wait "$daemon_pid" 2>/dev/null || true
}
trap stop EXIT
trap 'exit 0' HUP INT TERM

socket=$XDG_RUNTIME_DIR/ssmcp/publisher.sock
while [ ! -S "$socket" ]; do
    kill -0 "$daemon_pid" 2>/dev/null || exit 1
    sleep 1
done

# The network may still be coming up. Retry a failed initial connection.
while kill -0 "$daemon_pid" 2>/dev/null; do
    "$@" </dev/null &
    client_pid=$!
    wait "$client_pid"
    status=$?
    client_pid=
    [ "$status" -ne 0 ] || break
    sleep 15
done
