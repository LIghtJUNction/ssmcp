"""Assertions for the future readonly layout capability in the isolated TLS fixture.

The receiver must implement the contract before these assertions can execute.
No account, filesystem or network outside the caller's own fixture is used.
"""
import json


def verify_layout_contract(actor):
    expected = {
        "schema": 1,
        "active": "legacy",
        "supported": ["legacy"],
        "preview_only": ["fhs"],
    }
    before = actor.structured("pwd")
    assert actor.structured("layout") == expected
    assert actor.structured("layout " + json.dumps({"schema": 1, "view": "legacy"})) == expected
    for query in (
        '{"schema":1,"view":"fhs"}',
        '{"schema":2,"view":"legacy"}',
        '{"schema":1,"view":"future"}',
        '{"schema":1,"view":"legacy","extra":true}',
        '{"schema":1,"schema":1,"view":"legacy"}',
        '{}',
    ):
        result = actor.command("layout " + query)
        assert result["isError"], result
        assert actor.structured("pwd") == before
    assert actor.structured("layout") == expected
