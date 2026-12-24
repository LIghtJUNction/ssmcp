#!/usr/bin/env bash
# JVM-only isolated loopback fixture; no Android device or credentials needed.
set -euo pipefail
cd "$(dirname "$0")/.."
jar=${1:?Usage: run-mcp-negotiation-fixture.sh /path/to/org.json.jar}
[[ -f "$jar" ]] || { echo 'org.json JAR not found' >&2; exit 1; }
jar=$(realpath "$jar")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
javac -encoding UTF-8 -cp "$jar" -d "$work" \
    src/app/ssmcp/relay/{Mcp,FhsLayout,AccountIdentity,TerminalOutput}.java tests/McpNegotiationTest.java
java -ea -cp "$work:$jar" app.ssmcp.relay.McpNegotiationTest
