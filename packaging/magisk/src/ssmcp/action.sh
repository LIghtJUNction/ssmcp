#!/system/bin/sh
MODDIR=${0%/*}
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
ssmcp_init_locale
prepare_ssmcp_directory || exit 1
export SSMCP_STATE
CONTROL=$MODDIR/control.sh
GUIDE=https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md

open_menu() {
    /system/bin/sh "$CONTROL" status >/dev/null || return 1
    nohup "$MODDIR/bin/ssmcp" --android-menu "$MODDIR" "$SSMCP_STATE" </dev/null >"$SSMCP_STATE/menu.log" 2>&1 &
    ssmcp_text opening_menu
}

if [ -t 0 ]; then
    while :; do
        printf '\nSSMCP\n'
        number=1
        for key in guide start stop refresh recent_log reset app_action plugins_title; do
            printf '%s) %s\n' "$number" "$(ssmcp_text "$key")"
            number=$((number + 1))
        done
        printf '0) %s\n> ' "$(ssmcp_text exit)"
        IFS= read -r choice || exit 0
        case "$choice" in
            1) /system/bin/am start --user current -a android.intent.action.VIEW -d "$GUIDE" ;;
            2) if "$MODDIR/bin/ssmcp" --android-start "$MODDIR" "$SSMCP_STATE"; then ssmcp_text start_success; else ssmcp_text start_failure; fi ;;
            3) if /system/bin/sh "$CONTROL" stop; then ssmcp_text stop_success; else ssmcp_text stop_failure; fi ;;
            4) /system/bin/sh "$CONTROL" status ;;
            5) if [ -f "$SSMCP_STATE/service.log" ]; then tail -n 80 "$SSMCP_STATE/service.log"; else ssmcp_text no_log; fi ;;
            6)
                printf '%s ' "$(ssmcp_text reset_terminal)"
                IFS= read -r confirm || exit 0
                if [ "$confirm" != RESET ]; then
                    ssmcp_text reset_cancelled
                elif /system/bin/sh "$CONTROL" reset; then
                    ssmcp_text reset_success
                else
                    ssmcp_text reset_failure
                fi
                ;;
            7)
                ssmcp_text app_pending
                "$MODDIR/bin/ssmcp" --android-app "$MODDIR" "$SSMCP_STATE"
                ;;
            8) open_menu ;;
            0) exit 0 ;;
            *) ssmcp_text invalid_option ;;
        esac
    done
fi

# Manager action consoles have no terminal input. Open the local menu in a browser.
open_menu || exit 1
