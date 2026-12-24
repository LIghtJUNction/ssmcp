#!/system/bin/sh
set -eu
umask 077
MODDIR=${0%/*}
dir=${SSMCP_STATE:-/data/adb/ssmcp}
ctrl=$MODDIR/control.sh
log=$dir/watchdog.log
lock=$dir/watchdog.lock
paused=$dir/watchdog.paused
pidfile=$dir/supervisor.pid
[ "$(id -u)" = 0 ] || exit 1
[ -d "$dir" ] && [ ! -L "$dir" ] || exit 1
for f in watchdog.log watchdog.log.old watchdog.lock watchdog.paused supervisor.pid paused; do
    [ ! -L "$dir/$f" ] || exit 1
done

rotate_log() {
    size=$(wc -c < "$log" 2>/dev/null || echo 0)
    if [ "${size:-0}" -gt 65536 ]; then
        mv -f "$log" "$log.old"
    fi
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

exec 9>>"$lock"
flock -n 0 <&9 || exit 0
misses=0
backoff=10
while :; do
    if [ -e "$paused" ] || [ -e "$dir/paused" ] || [ -e "$MODDIR/disable" ] || [ -e "$MODDIR/remove" ]; then
        misses=0
        backoff=10
    elif supervisor_alive; then
        misses=0
        backoff=10
    else
        misses=$((misses + 1))
        if [ "$misses" -ge 3 ]; then
            rotate_log
            printf '[%s] ssmcp supervisor absent, starting via control.sh\n' "$(date '+%Y-%m-%d %H:%M:%S')" >> "$log"
            if [ -f "$ctrl" ] && sh "$ctrl" start 9>&- >> "$log" 2>&1; then
                misses=0
                backoff=10
            else
                backoff=$((backoff * 2))
                [ "$backoff" -le 120 ] || backoff=120
            fi
        fi
    fi
    sleep "$backoff" 9>&-
done
