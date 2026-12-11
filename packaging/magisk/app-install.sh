#!/system/bin/sh
# Included only in the companion ZIP. The APK itself is the one-shot pending marker.
ssmcp_app() (
    dir=$1
    mode=$2
    apk=$dir/ssmcp-android.apk
    [ -f "$apk" ] && [ ! -L "$apk" ] || exit 0
    report() {
        case "$mode" in
            flash) ui_print "- SSMCP App: $1" ;;
            *) log -t SSMCP "App: $1" 2>/dev/null || printf '%s\n' "$1" ;;
        esac
    }
    if [ "$mode" = boot ]; then
        i=0
        until [ "$(getprop sys.boot_completed)" = 1 ]; do
            [ "$i" -lt 90 ] && [ ! -e "$dir/disable" ] && [ ! -e "$dir/remove" ] || exit 0
            sleep 2
            i=$((i + 1))
        done
        [ ! -e "$dir/disable" ] && [ ! -e "$dir/remove" ] || exit 0
    elif [ "$BOOTMODE" = false ]; then
        report "Waiting for Android to boot"
        exit 0
    fi
    if [ "$(sha256sum "$apk" | cut -d ' ' -f 1)" != '@APK_HASH@' ]; then
        report "APK checksum failed, installation skipped"
        exit 1
    fi
    if ! packages=$(pm list packages --user 0 --show-versioncode app.ssmcp.relay 2>/dev/null); then
        report "Package manager unavailable, will retry on boot"
        exit 0
    fi
    current=$(printf '%s\n' "$packages" | sed -n 's/^package:app\.ssmcp\.relay versionCode:\([0-9]*\).*$/\1/p')
    if [ -n "$current" ] && [ "$current" -ge @APK_CODE@ ]; then
        report "Keeping installed version"
    else
        # Stream from private module storage. PackageManager checks upgrade signatures.
        if ! result=$(pm install -r --user 0 -S @APK_SIZE@ < "$apk" 2>&1) || [ "$result" != Success ]; then
            report "Installation failed. Existing app and data kept. $result"
            [ "$mode" = boot ] || report "Will retry after reboot"
            [ "$mode" != boot ] || rm -f "$apk"
            exit 1
        fi
        report "Installed @APK_NAME@ for the device owner"
    fi
    rm -f "$apk"
)
