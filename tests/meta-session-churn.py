#!/usr/bin/env python3
"""Reproduce owner-session exhaustion with isolated loopback services.

Uses the existing resource-access-e2e.py Site fixture, synthetic credentials,
temporary state and executable paths supplied by the caller. No production URL
or credentials are accepted. It intentionally sends no DELETE during churn.

Baseline:
  python3 tests/meta-session-churn.py --mode baseline \
    --fixture tests/resource-access-e2e.py --ssmcp PATH --ssmcpd PATH --meter PATH
Candidate: repeat with --mode fixed and the candidate ssmcpd binary.
"""

import argparse
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile


def load_fixture(path):
    spec = importlib.util.spec_from_file_location("resource_access_churn_fixture", path)
    if spec is None or spec.loader is None:
        raise ValueError("could not load the existing resource-access fixture")
    fixture = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fixture)
    return fixture


def reproduce(fixture, site, mode, attempts):
    endpoint = "/mcp"
    token = site.token(fixture.OWNER, endpoint)
    guest = fixture.Mcp(site, fixture.GUEST)
    sessions = []
    saved_context = None
    counter = 0

    def rpc(method, params=None, *, session=None, bearer=None, notification=False):
        nonlocal counter
        counter += 1
        value = {"jsonrpc": "2.0", "method": method}
        if not notification:
            value["id"] = counter
        if params is not None:
            value["params"] = params
        return site.request("POST", endpoint, token if bearer is None else bearer, value, session)

    def initialize(bearer=None):
        return rpc("initialize", {
            "protocolVersion": fixture.PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "isolated-session-churn", "version": "1"},
        }, bearer=bearer)

    def command(session, text, bearer=None):
        return rpc("tools/call", {"name": "shell", "arguments": {"command": text}},
                   session=session, bearer=bearer)

    def result(response, label):
        status, _, body = response
        fixture.require(status == 200 and isinstance(body, dict) and "result" in body,
                        label + " did not return a tool result")
        value = body["result"]
        fixture.require(value.get("isError") is not True, label + " returned a tool error")
        return value

    for attempt in range(1, attempts + 1):
        status, headers, response = initialize()
        if status != 200:
            fixture.require(mode == "baseline", f"fresh initialization {attempt} failed with HTTP {status}")
            fixture.require(attempt == 129 and status == 503,
                            f"baseline failed at unexpected initialization {attempt}: HTTP {status}")
            result(command(sessions[-1], "help"), "existing owner session at quota")
            fixture.require(guest.command("help").get("isError") is not True,
                            "one owner's quota blocked a different owner")
            rotated = site.token(fixture.OWNER, endpoint)
            fixture.require(rotated != token, "fixture did not rotate client credentials")
            fresh_status, _, _ = initialize(rotated)
            fixture.require(fresh_status == 503, "credential rotation unexpectedly bypassed the owner quota")
            return {"mode": mode, "successful_initializations": len(sessions),
                    "first_failure": {"attempt": attempt, "http_status": status},
                    "existing_session_works": True, "other_owner_works": True,
                    "fresh_credential_initialize_status": fresh_status}
        fixture.require(isinstance(response, dict) and "result" in response,
                        "fresh initialization omitted its JSON-RPC result")
        session = headers.get("Mcp-Session-Id")
        fixture.require(isinstance(session, str) and session.startswith("access-") and session not in sessions,
                        "fresh initialization did not allocate a distinct receiver session")
        sessions.append(session)
        initialized, _, _ = rpc("notifications/initialized", session=session, notification=True)
        fixture.require(initialized == 202, "receiver rejected initialized notification")
        result(command(session, "help"), "fresh owner session help")
        if attempt == 1:
            navigation = result(command(session, "cd /_users"), "saved-context setup")
            saved_context = navigation.get("structuredContent", {}).get("context")
            fixture.require(isinstance(saved_context, str), "navigation omitted the saved context")

    fixture.require(mode == "fixed", "baseline did not reproduce its expected owner-session limit")
    evicted_status, _, _ = command(sessions[0], "help")
    fixture.require(evicted_status == 404, "oldest owner session was not reclaimed")
    result(command(sessions[-1], "help"), "latest owner session")
    restored = result(command(sessions[-1], f"resume {saved_context} exec"), "context after session eviction")
    fixture.require(restored.get("structuredContent", {}).get("cwd") == "/_users",
                    "session eviction discarded the saved shell state")
    fixture.require(guest.command("help").get("isError") is not True,
                    "owner-session churn affected another owner")

    rotated = site.token(fixture.OWNER, endpoint)
    fixture.require(rotated != token, "fixture did not rotate client credentials")
    replay_status, _, _ = command(sessions[-1], "help", rotated)
    fixture.require(replay_status == 404, "session was rebound to another client credential")
    status, headers, response = initialize(rotated)
    fixture.require(status == 200 and isinstance(response, dict) and "result" in response,
                    "a fresh client could not initialize after churn")
    rotated_session = headers.get("Mcp-Session-Id")
    fixture.require(isinstance(rotated_session, str), "fresh client did not receive a session")
    initialized, _, _ = rpc("notifications/initialized", session=rotated_session,
                            bearer=rotated, notification=True)
    fixture.require(initialized == 202, "fresh client initialization notification failed")
    denied_status, _, denied = command(rotated_session, f"resume {saved_context} exec", rotated)
    fixture.require(denied_status == 200 and isinstance(denied, dict)
                    and denied.get("result", {}).get("isError") is True,
                    "saved context was rebound to another client credential")
    return {"mode": mode, "successful_initializations": len(sessions),
            "oldest_session_status": evicted_status, "saved_context_survives": True,
            "other_owner_works": True, "client_session_and_context_binding_preserved": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("baseline", "fixed"), required=True)
    parser.add_argument("--attempts", type=int, default=160)
    parser.add_argument("--fixture", type=Path,
                        default=Path(__file__).with_name("resource-access-e2e.py"))
    parser.add_argument("--ssmcp", default=os.environ.get("SSMCP_BIN"))
    parser.add_argument("--ssmcpd", default=os.environ.get("SSMCPD_BIN"))
    parser.add_argument("--meter", default=os.environ.get("METER_BIN"))
    args = parser.parse_args()
    if not 129 <= args.attempts <= 512:
        parser.error("--attempts must be 129-512")
    fixture = load_fixture(args.fixture.resolve(strict=True))
    fixture.require(shutil.which("openssl") is not None, "openssl is required")
    fixture.require(sys.platform.startswith("linux"), "the isolated fixture requires Linux")
    binaries = {name: fixture.binary(getattr(args, name), name) for name in ("ssmcp", "ssmcpd", "meter")}
    with tempfile.TemporaryDirectory(prefix="ssmcp-session-churn-") as temporary:
        root = Path(temporary)
        processes = fixture.Processes(root)
        try:
            site = fixture.Site("churn", root / "churn", processes, binaries)
            report = reproduce(fixture, site, args.mode, args.attempts)
        except Exception:
            processes.diagnostics()
            raise
        finally:
            processes.close()
    print(json.dumps({"result": "PASS", "network": "loopback only",
                      "delete_during_churn": False, **report}, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"result": "FAIL", "error": str(error)}, ensure_ascii=False))
        sys.exit(1)
