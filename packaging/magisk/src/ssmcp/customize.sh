#!/system/bin/sh
[ "$ARCH" = arm64 ] && [ "$API" -ge 26 ] || abort "Requires Android 8+ (arm64-v8a)."
set_perm "$MODPATH/bin/ssmcp" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/control.sh" 0 0 0755
set_perm "$MODPATH/action.sh" 0 0 0755

MODDIR=$MODPATH
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
prepare_ssmcp_state || abort "Cannot prepare /data/adb/ssmcp."
if (set -C; : >"$SSMCP_STATE/.guide-shown") 2>/dev/null; then
    while IFS= read -r line; do
        ui_print "$line"
    done <"$SSMCP_STATE/FIRST-RUN.txt"
fi
