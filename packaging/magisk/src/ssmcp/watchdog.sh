#!/system/bin/sh
set -eu
umask 077
MODDIR=${0%/*}
dir=${SSMCP_STATE:-/data/adb/ssmcp}
ctrl=$MODDIR/control.sh
log=$dir/watchdog.log
slog=$dir/service.log
lock=$dir/watchdog.lock
paused=$dir/watchdog.paused
pidfile=$dir/supervisor.pid
statusfile=$dir/status.json
[ "$(id -u)" = 0 ] || exit 1
[ -d "$dir" ] && [ ! -L "$dir" ] || exit 1
for f in watchdog.log watchdog.log.old watchdog.lock watchdog.paused supervisor.pid paused status.json service.log; do
    [ ! -L "$dir/$f" ] || exit 1
done

rotate_log() {
    size=$(wc -c < "$log" 2>/dev/null || echo 0)
    if [ "${size:-0}" -gt 65536 ]; then
        mv -f "$log" "$log.old"
    fi
    if [ -f "$slog" ]; then
        ssize=$(wc -c < "$slog" 2>/dev/null || echo 0)
        if [ "${ssize:-0}" -gt 2097152 ]; then
            cp -f "$slog" "$slog.old" 2>/dev/null || true
            : > "$slog"
        fi
    fi
}

wlog() {
    rotate_log
    printf '[%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$*" >> "$log"
}

supervisor_alive() {
    [ -s "$pidfile" ] || return 1
    read -r pid birth < "$pidfile" 2>/dev/null || return 1
    case "$pid" in ''|*[!0-9]*) return 1 ;; esac
    [ -r "/proc/$pid/stat" ] || return 1
    if [ -n "${birth:-}" ]; then
        cur=$(awk '{print $22}' "/proc/$pid/stat" 2>/dev/null || true)
        [ "$cur" = "$birth" ] || return 1
    fi
    return 0
}

publisher_alive() {
    ps -ef 2>/dev/null | grep -E 'ssmcp .*--background' | grep -v grep >/dev/null 2>&1
}

status_state() {
    [ -s "$statusfile" ] || { echo missing; return 0; }
    s=$(grep -oE '"state":"(connected|partial|connecting|stopped|failed)"' "$statusfile" 2>/dev/null | head -n 1 | cut -d'"' -f4 || true)
    echo "${s:-unknown}"
}

exec 9>>"$lock"
flock -n 0 <&9 || exit 0
misses=0
unhealthy=0
partial_streak=0
backoff=10
wlog "watchdog started (pid=$$)"

while :; do
    if [ -e "$paused" ] || [ -e "$dir/paused" ] || [ -e "$MODDIR/disable" ] || [ -e "$MODDIR/remove" ]; then
        misses=0
        unhealthy=0
        partial_streak=0
        backoff=10
    elif ! supervisor_alive || ! publisher_alive; then
        misses=$((misses + 1))
        unhealthy=0
        partial_streak=0
        if [ "$misses" -ge 3 ]; then
            wlog "ssmcp absent (sup/pub), starting via control.sh"
            if [ -f "$ctrl" ] && sh "$ctrl" start 9>&- >> "$log" 2>&1; then
                misses=0
                backoff=10
            else
                backoff=$((backoff * 2))
                [ "$backoff" -le 120 ] || backoff=120
            fi
        fi
    else
        misses=0
        state=$(status_state)
        case "$state" in
            connected)
                unhealthy=0
                partial_streak=0
                backoff=10
                ;;
            partial)
                unhealthy=0
                partial_streak=$((partial_streak + 1))
                # Allow transient single-relay flaps (12 checks * 10s = 120s), then heal stuck partial.
                if [ "$partial_streak" -ge 12 ]; then
                    wlog "ssmcp sustained partial for $partial_streak checks, restarting via control.sh"
                    if [ -f "$ctrl" ] && sh "$ctrl" restart 9>&- >> "$log" 2>&1; then
                        partial_streak=0
                        backoff=15
                    else
                        backoff=$((backoff * 2))
                        [ "$backoff" -le 120 ] || backoff=120
                    fi
                fi
                ;;
            *)
                partial_streak=0
                unhealthy=$((unhealthy + 1))
                if [ "$unhealthy" -ge 6 ]; then
                    wlog "ssmcp unhealthy (state=$state) for 6 checks, restarting via control.sh"
                    if [ -f "$ctrl" ] && sh "$ctrl" restart 9>&- >> "$log" 2>&1; then
                        unhealthy=0
                        backoff=15
                    else
                        backoff=$((backoff * 2))
                        [ "$backoff" -le 120 ] || backoff=120
                    fi
                fi
                ;;
        esac
    fi
    sleep "$backoff" 9>&-
done
