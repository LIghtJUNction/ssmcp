#!/usr/bin/env bash
# JVM-only real loopback MCP fixture. Use a locally available org.json test jar.
set -euo pipefail
cd "$(dirname "$0")/.."
json_jar=$(realpath "${1:?Pass the local org.json JVM test jar}")
[[ -f "$json_jar" ]]
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/classes"
# Only the Android Relay.now() helper is stubbed, not the MCP transport or parser.
printf '%s\n' 'package app.ssmcp.relay; final class Relay { static long now(){return System.currentTimeMillis()/1000L;} }' >"$work/Relay.java"
javac -encoding UTF-8 -cp "$json_jar" -d "$work/classes" "$work/Relay.java" \
    src/app/ssmcp/relay/{Mcp,FhsLayout,CompatibilityNotice,AccountIdentity,TerminalOutput,Directory}.java \
    tests/{FhsNavigationTest,McpNegotiationTest,DirectoryTest,CompatibilityNoticeTest}.java
for fixture in FhsNavigationTest McpNegotiationTest DirectoryTest CompatibilityNoticeTest; do
    java -ea -cp "$work/classes:$json_jar" "app.ssmcp.relay.$fixture"
done
