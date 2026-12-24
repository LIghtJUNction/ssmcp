from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

def test_device_login_mentions_email_magic_link_and_bindings():
    content = (ROOT / "docs/device-login.md").read_text(encoding="utf-8")
    assert "Magic Link" in content
    assert "/account/admin" in content
    assert "Passkey" in content

def test_cli_management_mentions_anti_prefetch_and_passkey():
    content = (ROOT / "docs/cli-management.zh-CN.md").read_text(encoding="utf-8")
    assert "/auth/email/callback" in content
    assert "/auth/email/consume" in content
    assert "Passkey" in content

def test_readme_mentions_web_account_and_passkeys():
    readme = ROOT / "README.md"
    if readme.exists():
        content = readme.read_text(encoding="utf-8")
        assert "/account/admin" in content
        assert "Passkey" in content
