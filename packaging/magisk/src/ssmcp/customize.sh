#!/system/bin/sh
MODDIR=$MODPATH
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
ssmcp_init_locale
[ "$ARCH" = arm64 ] && [ "$API" -ge 26 ] || abort "$(ssmcp_text android_required)"
set_perm "$MODPATH/bin/ssmcp" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/control.sh" 0 0 0755
set_perm "$MODPATH/action.sh" 0 0 0755

prepare_ssmcp_state || abort "$(ssmcp_text prepare_failed)"
legacy_start=$(cat <<'EOF'
# Replace alice and the server hostname, then uncomment the set line.
# Put any receiver-issued token in ssmcp.env and select it in config.toml.
# set -- ssmcp -F "$SSMCP_STATE/config.toml" alice@ssmcp.lmm.best
EOF
)
if [ "$(cat "$SSMCP_STATE/start.sh")" = "$legacy_start" ]; then
    cat "$MODDIR/defaults/start.sh" >"$SSMCP_STATE/start.sh" || abort "$(ssmcp_text start_template_failed)"
fi
"$MODDIR/bin/ssmcp" --android-upgrade-config "$SSMCP_STATE/config.toml" "$MODDIR/defaults/config.toml" ||
    abort "$(ssmcp_text config_upgrade_failed)"
cat "$(ssmcp_template FIRST-RUN.txt)" >"$SSMCP_STATE/FIRST-RUN.txt" || abort "$(ssmcp_text guide_install_failed)"
if (set -C; : >"$SSMCP_STATE/.guide-shown") 2>/dev/null; then
    while IFS= read -r line; do
        ui_print "$line"
    done <"$SSMCP_STATE/FIRST-RUN.txt"
fi
