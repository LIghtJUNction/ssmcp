#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf 'ERROR: %s\n' "$*" >&2
    exit 1
}

[[ $# -eq 0 ]] || fail "deploy-relay.sh takes configuration only from environment variables"

: "${DEPLOY_SSH_TARGET:?set DEPLOY_SSH_TARGET (user@host)}"
: "${DEPLOY_SSH_KEY:?set DEPLOY_SSH_KEY}"
: "${DEPLOY_KNOWN_HOSTS:?set DEPLOY_KNOWN_HOSTS}"
: "${SSMCP_MANIFEST_SHA256:?set SSMCP_MANIFEST_SHA256}"

deploy_port=${DEPLOY_SSH_PORT:-22}
relay_name=${RELAY_NAME:-$DEPLOY_SSH_TARGET}
expected_resource=${DEPLOY_RESOURCE_URL:-}

[[ $DEPLOY_SSH_TARGET =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]*@[A-Za-z0-9][A-Za-z0-9.-]*$ ]] ||
    fail "DEPLOY_SSH_TARGET must be user@hostname or user@IPv4"
[[ $deploy_port =~ ^[0-9]{1,5}$ ]] && ((10#$deploy_port >= 1 && 10#$deploy_port <= 65535)) ||
    fail "invalid DEPLOY_SSH_PORT: $deploy_port"
deploy_port=$((10#$deploy_port))
[[ $SSMCP_MANIFEST_SHA256 =~ ^[0-9a-f]{64}$ ]] ||
    fail "SSMCP_MANIFEST_SHA256 must be a 64-character lowercase hex digest"

umask 077
deploy_tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ssmcp-relay-deploy.XXXXXX")
trap 'rm -rf -- "$deploy_tmp"' EXIT

printf '%s\n' "$DEPLOY_SSH_KEY" > "$deploy_tmp/key"
printf '%s\n' "$DEPLOY_KNOWN_HOSTS" > "$deploy_tmp/known_hosts"
unset DEPLOY_SSH_KEY DEPLOY_KNOWN_HOSTS

host_pattern=${DEPLOY_SSH_TARGET#*@}
if [[ $deploy_port != 22 ]]; then
    host_pattern="[$host_pattern]:$deploy_port"
fi
ssh-keygen -F "$host_pattern" -f "$deploy_tmp/known_hosts" >/dev/null ||
    fail "DEPLOY_KNOWN_HOSTS does not contain a pinned host key for $host_pattern"

echo "Deploying pinned release (manifest ${SSMCP_MANIFEST_SHA256:0:12}...) to relay: $relay_name"

raw_output=$(
    ssh -T -F /dev/null -i "$deploy_tmp/key" \
        -o BatchMode=yes \
        -o IdentitiesOnly=yes \
        -o StrictHostKeyChecking=yes \
        -o "UserKnownHostsFile=$deploy_tmp/known_hosts" \
        -o GlobalKnownHostsFile=/dev/null \
        -o ConnectTimeout=15 \
        -o ServerAliveInterval=15 \
        -o ServerAliveCountMax=3 \
        -p "$deploy_port" \
        "$DEPLOY_SSH_TARGET" \
        'sudo -n /usr/bin/python3 -I /usr/local/libexec/meter-ssmcp-update.py --apply' \
        <<< "$SSMCP_MANIFEST_SHA256"
)

printf '%s\n' "$raw_output"

RAW_OUTPUT="$raw_output" python3 - "$SSMCP_MANIFEST_SHA256" "$expected_resource" "$relay_name" <<'PY'
import json
import os
import sys

expected_digest, expected_resource, relay_name = sys.argv[1:4]
text = os.environ.get("RAW_OUTPUT", "").strip()
try:
    report = json.loads(text)
except ValueError as exc:
    sys.exit(f"Invalid JSON from relay updater: {exc}")

status = report.get("status")
if status not in ("updated", "up_to_date"):
    sys.exit(f"Unexpected rollout status for {relay_name}: {status!r}")
if report.get("manifest_sha256") != expected_digest:
    sys.exit(f"Manifest digest mismatch on {relay_name}: {report.get('manifest_sha256')!r}")
if report.get("pinned") is not True:
    sys.exit(f"Updater did not enforce CI manifest pin on {relay_name}")
if expected_resource and report.get("resource") != expected_resource:
    sys.exit(f"Resource URL mismatch on {relay_name}: {report.get('resource')!r} != {expected_resource!r}")

services = report.get("services")
if not isinstance(services, list) or not services:
    sys.exit(f"Missing service health entries on {relay_name}")
for svc in services:
    if not (svc.get("active") is True and svc.get("executable_hash_ok") is True):
        sys.exit(f"Unhealthy service on {relay_name}: {svc!r}")

summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
if summary_path:
    svc_names = ", ".join(s.get("service", "?") for s in services)
    with open(summary_path, "a", encoding="utf-8") as fh:
        fh.write(
            f"### Relay rollout: `{relay_name}`\n"
            f"- **Status**: `{status}`\n"
            f"- **Version**: `{report.get('current_version')}` -> `{report.get('candidate_version')}`\n"
            f"- **Resource**: `{report.get('resource')}`\n"
            f"- **Services**: `{svc_names}` (active & hash verified)\n"
            f"- **Manifest SHA-256**: `{expected_digest}`\n\n"
        )
PY
