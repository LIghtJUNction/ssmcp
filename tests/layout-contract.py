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
    before = {key: actor.structured("pwd")[key] for key in ("root", "cwd")}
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
        after = actor.structured("pwd")
        assert {key: after[key] for key in ("root", "cwd")} == before
    assert actor.structured("layout") == expected


def verify_scoped_layout_denial(site, owner, make_client, stack):
    # Run after the existing no-publisher public resource assertions.
    site.start_publishers(owner)
    scoped = make_client(site, owner.subject, token=owner.token)
    stack.callback(scoped.close)
    scoped.structured("chroot /_hosts/light")
    before = scoped.structured("pwd")
    assert before["root"] == "/_hosts/light"
    result = scoped.command("layout")
    assert result["isError"], result
    assert scoped.structured("pwd") == before
    verify_layout_contract(owner)
