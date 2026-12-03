#!/system/bin/sh
MODDIR=${0%/*}
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
prepare_ssmcp_state || exit 1
export SSMCP_STATE
case "${1:-}" in
    start)
        [ ! -e "$MODDIR/disable" ] && [ ! -e "$MODDIR/remove" ] || exit 1
        rm -f "$SSMCP_STATE/paused"
        if ! live_ssmcp_pid >/dev/null; then
            nohup /system/bin/sh "$MODDIR/service.sh" </dev/null >/dev/null 2>&1 &
        fi
        ;;
    stop)
        : >"$SSMCP_STATE/paused" || exit 1
        if pid=$(live_ssmcp_pid); then
            kill "$pid" 2>/dev/null || exit 1
            attempts=0
            while live_ssmcp_pid >/dev/null; do
                attempts=$((attempts + 1))
                [ "$attempts" -lt 10 ] || exit 1
                sleep 1
            done
        fi
        "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped
        ;;
    status)
        if ! live_ssmcp_pid >/dev/null; then
            "$MODDIR/bin/ssmcp" --android-state "$MODDIR" "$SSMCP_STATE" stopped || exit 1
        fi
        cat "$SSMCP_STATE/status.json"
        printf '\n'
        ;;
    *) exit 2 ;;
esac
