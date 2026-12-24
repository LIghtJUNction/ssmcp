#!/system/bin/sh
MODDIR=$MODPATH
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
ssmcp_init_locale
[ "$ARCH" = arm64 ] && [ "$API" -ge 26 ] || abort "$(ssmcp_text android_required)"
for tool in ssmcp bash busybox jq rg; do
    set_perm "$MODPATH/bin/$tool" 0 0 0755
done
set_perm "$MODPATH/uninstall.sh" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/control.sh" 0 0 0755
set_perm "$MODPATH/action.sh" 0 0 0755
set_perm "$MODPATH/watchdog.sh" 0 0 0755

prepare_ssmcp_state install || abort "$(ssmcp_text prepare_failed)"
# Carry forward only the previous byte-for-byte default. Serialize with web edits.
upgrade_stock_path() (
    policy=$SSMCP_STATE/shell.toml
    [ ! -L "$SSMCP_STATE/control.lock" ] || exit 1
    exec 8>>"$SSMCP_STATE/control.lock"
    ssmcp_lock 8 || exit 1
    hash=$(sha256sum <"$policy") || exit 1
    [ "${hash%% *}" = 3ec84a12f012d41eb7b40bd35d791d8842114303fb53209a37c2fcc077af5ba1 ] || exit 0
    tmp=$(mktemp "$SSMCP_STATE/.path.XXXXXXXX") || exit 1
    trap 'rm -f "$tmp"' EXIT
    cat "$MODDIR/defaults/shell.toml" >"$tmp" && chmod 0600 "$tmp" && mv -f "$tmp" "$policy"
)
upgrade_stock_path || abort "$(ssmcp_text config_upgrade_failed)"
# shellcheck source=packaging/magisk/src/ssmcp/shell.sh
. "$MODDIR/shell.sh"
ssmcp_runtime install || abort "$(ssmcp_text prepare_failed)"
legacy_start_prefix=$(cat <<'EOF'
# Replace alice and the server hostname, then uncomment the set line.
# Put any receiver-issued token in ssmcp.env and select it in config.toml.
# set -- ssmcp -F "$SSMCP_STATE/config.toml" alice@
EOF
)
legacy_start=$(cat "$SSMCP_STATE/start.sh") || abort "$(ssmcp_text start_template_failed)"
if [ "${legacy_start#"$legacy_start_prefix"}" != "$legacy_start" ]; then
    case "${legacy_start#"$legacy_start_prefix"}" in
        ''|*[!a-zA-Z0-9.-]*) ;;
        *) cat "$MODDIR/defaults/start.sh" >"$SSMCP_STATE/start.sh" ||
            abort "$(ssmcp_text start_template_failed)" ;;
    esac
fi
"$MODDIR/bin/ssmcp" --android-upgrade-config "$SSMCP_STATE/config.toml" "$MODDIR/defaults/config.toml" ||
    abort "$(ssmcp_text config_upgrade_failed)"
cat "$(ssmcp_template FIRST-RUN.txt)" >"$SSMCP_STATE/FIRST-RUN.txt" || abort "$(ssmcp_text guide_install_failed)"
if (set -C; : >"$SSMCP_STATE/.guide-shown") 2>/dev/null; then
    while IFS= read -r line; do
        ui_print "$line"
    done <"$SSMCP_STATE/FIRST-RUN.txt"
fi
