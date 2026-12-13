#!/system/bin/sh
MODDIR=${0%/*}
# shellcheck source=packaging/magisk/src/ssmcp/shell.sh
. "$MODDIR/shell.sh"
ssmcp_runtime remove
