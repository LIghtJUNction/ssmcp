# Shared by customize.sh and service.sh.
prepare_ssmcp_state() {
    umask 077
    owner=$(id -u) || return 1
    SSMCP_STATE=${SSMCP_STATE:-/data/adb/ssmcp}
    [ ! -L "$SSMCP_STATE" ] && mkdir -p "$SSMCP_STATE" &&
        [ "$(stat -c %u "$SSMCP_STATE")" = "$owner" ] && chmod 0700 "$SSMCP_STATE" || return 1
    for file in start.sh config.toml FIRST-RUN.txt; do
        dest=$SSMCP_STATE/$file
        [ ! -L "$dest" ] || return 1
        if [ ! -e "$dest" ]; then
            (set -C; cat "$MODDIR/defaults/$file" >"$dest") || return 1
        fi
        [ -f "$dest" ] && [ "$(stat -c %u "$dest")" = "$owner" ] && chmod 0600 "$dest" || return 1
    done
}
