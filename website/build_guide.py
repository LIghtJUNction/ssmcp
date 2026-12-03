"""Build the bilingual guide and homepage copy for the live portal."""

import argparse
from html import escape
from pathlib import Path
import re
from string import Template

ROOT = Path(__file__).resolve().parents[1]
REPO = "https://github.com/LIghtJUNction/ssmcp"

PAGE = Template("""<!doctype html>
<html lang="$language">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <meta name="description" content="$description">
  <title>$title · SSMCP</title>
  <link rel="stylesheet" href="/guide/style.css">
  <link rel="alternate" hreflang="en" href="/guide/en">
  <link rel="alternate" hreflang="zh-CN" href="/guide/zh">
</head>
<body>
<header class="site-header">
  <div class="wrap">
    <a class="brand" href="/">SSMCP</a>
    <nav aria-label="Language">
      <a href="/guide/en" lang="en" $current_en>English</a>
      <a href="/guide/zh" lang="zh-CN" $current_zh>简体中文</a>
    </nav>
  </div>
</header>
<main class="wrap">
$content
</main>
</body>
</html>
""")


def readme_snippet(name: str, language: str) -> str:
    suffix = ".zh-CN" if language == "zh-CN" else ""
    readme = (ROOT / f"README{suffix}.md").read_text()
    blocks = re.findall(r"^```(?:toml|sh)\n(.*?)^```", readme, re.M | re.S)
    return next(block.rstrip() for block in blocks if name in block)


def install_commands() -> tuple[str, str]:
    release = f"{REPO}/releases/latest/download"
    unix = (
        f'curl -fsSL {release}/install.sh | sh -s -- --version latest'
        ' --dir "$HOME/.local/opt/ssmcp/bin"'
        ' && export PATH="$HOME/.local/opt/ssmcp/bin:$PATH"'
    )
    windows = (
        "$bin = Join-Path $env:LOCALAPPDATA 'ssmcp\\bin'; "
        f"& ([scriptblock]::Create((irm '{release}/install.ps1'))) "
        '-Version latest -InstallDir $bin -NoModifyPath; '
        '$env:Path = "$bin;$env:Path"'
    )
    return unix, windows


def guide(language: str) -> str:
    unix, windows = install_commands()
    lang = "zh" if language == "zh-CN" else "en"
    config = readme_snippet('[resources."/local/notes"]', language)
    # Use the first HTTP resource and mount from the README example.
    lines = [line for line in config.splitlines() if line and not line.startswith("#")]
    substitutions = dict(install_unix=escape(unix), install_windows=escape(windows))
    if lang == "zh":
        sample = (
            "\n".join(line for line in lines if not line.startswith("alias ="))
            .replace("alice@localhost", "github-12345678@ssmcp.lmm.best")
            .replace("SSMCP_ALICE_TOKEN", "SSMCP_TOKEN")
            .replace("[mounts]", "\n[mounts]")
            .replace('[hosts."', '\n[hosts."')
        )
        substitutions["mounts"] = escape(sample)
    else:
        snippets = {
            "build": "sudo make install-built install-systemd",
            "config": "[server]",
            "prepare_receiver": "sudo mkdir -p /etc/ssmcpd",
            "signing_key": "openssl rand -hex 32",
            "systemd": "sudo systemctl enable --now ssmcpd.service",
            "token": "exec ssmcpd token alice",
        }
        substitutions.update(
            {key: escape(readme_snippet(marker, language)) for key, marker in snippets.items()}
        )
        substitutions["mounts"] = escape("\n".join(lines).replace("localhost", "mcp.example.com"))
    content = Template((ROOT / "website" / f"guide-{lang}.html").read_text()).substitute(substitutions)
    return PAGE.substitute(
        language=language,
        title="使用指南" if lang == "zh" else "User guide",
        description="安装 SSMCP 客户端并发布本机 MCP 服务" if lang == "zh"
        else "Install SSMCP and publish your local MCP services.",
        current_en='aria-current="page"' if lang == "en" else "",
        current_zh='aria-current="page"' if lang == "zh" else "",
        content=content,
    )


def nginx_quote(value: str) -> str:
    return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"


def homepage_filters(unix: str, windows: str) -> str:
    # Encode dollar signs as HTML so nginx does not interpret shell variables.
    def command(text: str) -> str:
        return escape(text).replace("$", "&#36;")
    install = (
        '<section aria-labelledby="install-title"><h2 id="install-title">安装客户端</h2>'
        '<h3>Linux / macOS</h3><pre><code id="install-unix">' + command(unix)
        + '</code></pre><h3>Windows PowerShell</h3><pre><code id="install-windows">'
        + command(windows) + '</code></pre>'
        '<p><a href="/guide/zh">使用指南</a> · <a href="/guide/en">English guide</a></p>'
        '</section></main>'
    )
    return "# Managed by the SSMCP guide build.\n" + (
        f"sub_filter {nginx_quote('</main>')} {nginx_quote(install)};\n"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    unix, windows = install_commands()
    en = guide("en")
    zh = guide("zh-CN")
    files = {
        "index.html": en,
        "en.html": en,
        "zh.html": zh,
        "style.css": (ROOT / "website/style.css").read_text(),
        "home-guide.conf": homepage_filters(unix, windows),
    }
    for name, content in files.items():
        (args.output / name).write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
