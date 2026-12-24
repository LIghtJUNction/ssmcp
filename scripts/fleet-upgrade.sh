#!/usr/bin/env bash
set -Eeuo pipefail

# Atomic binary upgrade helper for SSMCP client (ssmcp) or server (ssmcpd).
# Usage:
#   fleet-upgrade.sh --binary /path/to/new/ssmcp --target /usr/local/bin/ssmcp --service ssmcp.service [--check-config /etc/ssmcp/config.toml] [--health-url https://ssmcp.lmm.best/.well-known/oauth-protected-resource]

NEW_BIN=""
TARGET_BIN=""
SERVICE=""
CHECK_CFG=""
HEALTH_URL=""
EXPECTED_VERSION=""

require_arg() {
  [[ $# -ge 2 ]] || { echo "Missing value for $1" >&2; exit 2; }
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) require_arg "$@"; NEW_BIN="$2"; shift 2 ;;
    --target) require_arg "$@"; TARGET_BIN="$2"; shift 2 ;;
    --service) require_arg "$@"; SERVICE="$2"; shift 2 ;;
    --check-config) require_arg "$@"; CHECK_CFG="$2"; shift 2 ;;
    --health-url) require_arg "$@"; HEALTH_URL="$2"; shift 2 ;;
    --expected-version) require_arg "$@"; EXPECTED_VERSION="$2"; shift 2 ;;
    -h|--help)
      sed -n '3,7p' "$0"
      exit 0
      ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

[[ -n "$NEW_BIN" && -n "$TARGET_BIN" ]] || { echo "Missing --binary or --target" >&2; exit 2; }
[[ -f "$NEW_BIN" && ! -L "$NEW_BIN" ]] || { echo "Candidate binary missing: $NEW_BIN" >&2; exit 1; }
chmod 0755 "$NEW_BIN"

ACTUAL_VER=$("$NEW_BIN" --version)
echo "Candidate version: $ACTUAL_VER"
if [[ -n "$EXPECTED_VERSION" && "$ACTUAL_VER" != *"$EXPECTED_VERSION"* ]]; then
  echo "Version mismatch: expected $EXPECTED_VERSION, got $ACTUAL_VER" >&2
  exit 1
fi

if [[ -n "$CHECK_CFG" ]]; then
  "$NEW_BIN" -F "$CHECK_CFG" --check-config
  echo "Config check OK: $CHECK_CFG"
fi

TARGET_DIR=$(dirname "$TARGET_BIN")
TARGET_NAME=$(basename "$TARGET_BIN")
STAGE=$(mktemp -d "${TARGET_DIR}/.${TARGET_NAME}-upgrade.XXXXXX")
BACKUP="${STAGE}/${TARGET_NAME}.rollback"
CHANGED=0

cleanup() {
  local rc=$?
  trap - EXIT
  if (( rc != 0 && CHANGED )); then
    echo "Upgrade failed (rc=$rc); rolling back $TARGET_BIN" >&2
    if [[ -f "$BACKUP" ]]; then
      install -m 0755 "$BACKUP" "${STAGE}/restore"
      mv -T "${STAGE}/restore" "$TARGET_BIN"
      if [[ -n "$SERVICE" ]]; then
        systemctl restart "$SERVICE" || true
      fi
    fi
  fi
  rm -rf "$STAGE"
  exit "$rc"
}
trap cleanup EXIT

if [[ -f "$TARGET_BIN" ]]; then
  cp -a "$TARGET_BIN" "$BACKUP"
fi

install -m 0755 "$NEW_BIN" "${STAGE}/new"
mv -T "${STAGE}/new" "$TARGET_BIN"
CHANGED=1

if [[ -n "$SERVICE" ]]; then
  systemctl restart "$SERVICE"
  sleep 2
  systemctl is-active --quiet "$SERVICE"
fi

if [[ -n "$HEALTH_URL" ]]; then
  ok=0
  for _ in 1 2 3 4 5; do
    code=$(curl -sS --max-time 5 -o /dev/null -w '%{http_code}' "$HEALTH_URL" || true)
    if [[ "$code" == "200" || "$code" == "401" ]]; then
      ok=1
      break
    fi
    sleep 1
  done
  [[ "$ok" == "1" ]] || { echo "Health check failed for $HEALTH_URL" >&2; exit 1; }
fi

echo "Upgrade succeeded: $TARGET_BIN -> $ACTUAL_VER"
