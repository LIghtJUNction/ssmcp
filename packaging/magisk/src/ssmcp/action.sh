#!/system/bin/sh
MODDIR=${0%/*}
# shellcheck source=packaging/magisk/src/ssmcp/state.sh
. "$MODDIR/state.sh"
prepare_ssmcp_directory || exit 1
export SSMCP_STATE
CONTROL=$MODDIR/control.sh
GUIDE=https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md

if [ -t 0 ]; then
    while :; do
        printf '\nSSMCP\n1) 使用教程 · GitHub\n2) 启动服务\n3) 停止服务\n4) 查看服务状态\n5) 查看最近日志\n6) 重新初始化\n0) 退出\n> '
        IFS= read -r choice || exit 0
        case "$choice" in
            1) /system/bin/am start --user current -a android.intent.action.VIEW -d "$GUIDE" ;;
            2) /system/bin/sh "$CONTROL" start && printf '已请求启动。可用 4 查看状态、5 查看日志。\n' ;;
            3) /system/bin/sh "$CONTROL" stop ;;
            4) /system/bin/sh "$CONTROL" status ;;
            5) if [ -f "$SSMCP_STATE/service.log" ]; then tail -n 80 "$SSMCP_STATE/service.log"; else printf '暂无日志。\n'; fi ;;
            6)
                printf '将停止服务并清除配置、OAuth 登录和日志。输入 RESET 确认：'
                IFS= read -r confirm || exit 0
                if [ "$confirm" != RESET ]; then
                    printf '已取消。\n'
                elif /system/bin/sh "$CONTROL" reset; then
                    printf '已恢复内置模板。请重新配置并授权。\n'
                else
                    printf '重新初始化失败。请检查状态目录和模块文件。\n'
                fi
                ;;
            0) exit 0 ;;
            *) printf '%s\n' '请选择 0–6。' ;;
        esac
    done
fi

# Manager action consoles have no terminal input. Open the local menu in a browser.
/system/bin/sh "$CONTROL" status >/dev/null || exit 1
nohup "$MODDIR/bin/ssmcp" --android-menu "$MODDIR" "$SSMCP_STATE" </dev/null >"$SSMCP_STATE/menu.log" 2>&1 &
printf '%s\n' '正在打开 SSMCP 菜单…'
