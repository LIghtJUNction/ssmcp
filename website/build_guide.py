"""Build the bilingual guide and homepage copy for the live portal."""

import argparse
from html import escape
from pathlib import Path
import re
from string import Template
import tomllib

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


def install_commands(version: str, directory: str) -> tuple[str, str]:
    release = f"{REPO}/releases/download/{version}"
    unix = (
        f'curl -fsSL {release}/install.sh | sh -s -- --version {version}'
        f' --dir "$HOME/.local/opt/{directory}/bin"'
        f' && export PATH="$HOME/.local/opt/{directory}/bin:$PATH"'
    )
    windows = (
        f"$bin = Join-Path $env:LOCALAPPDATA '{directory}\\bin'; "
        f"& ([scriptblock]::Create((irm '{release}/install.ps1'))) "
        f'-Version {version} -InstallDir $bin -NoModifyPath; '
        '$env:Path = "$bin;$env:Path"'
    )
    return unix, windows


def guide(language: str, hosted_version: str, release_version: str) -> str:
    hosted_unix, hosted_windows = install_commands(hosted_version, "ssmcp-hosted")
    unix, windows = install_commands(release_version, "ssmcp")
    lang = "zh" if language == "zh-CN" else "en"
    config = readme_snippet('[resources."/local/notes"]', language)
    # Keep a compact first mount. The README holds the full import and alias examples.
    config = "\n".join(line for line in config.splitlines() if line and not line.startswith("#"))
    content = Template((ROOT / "website" / f"guide-{lang}.html").read_text()).substitute(
        version=escape(hosted_version),
        hosted_unix=escape(hosted_unix),
        hosted_windows=escape(hosted_windows),
        release=escape(release_version),
        install_unix=escape(unix),
        install_windows=escape(windows),
        build=escape(readme_snippet('sudo make install-built install-systemd', language)),
        config=escape(readme_snippet('[server]', language)),
        prepare_receiver=escape(readme_snippet('sudo mkdir -p /etc/ssmcpd', language)),
        signing_key=escape(readme_snippet('openssl rand -hex 32', language)),
        systemd=escape(readme_snippet('sudo systemctl enable --now ssmcpd.service', language)),
        token=escape(readme_snippet('exec ssmcpd token alice', language)),
        mounts=escape(config.replace("localhost", "mcp.example.com")),
    )
    return PAGE.substitute(
        language=language,
        title="使用指南" if lang == "zh" else "User guide",
        description="托管中继与新版 MCP 转发自建指南" if lang == "zh"
        else "Set up the hosted relay client or run your own SSMCP receiver.",
        current_en='aria-current="page"' if lang == "en" else "",
        current_zh='aria-current="page"' if lang == "zh" else "",
        content=content,
    )


def nginx_quote(value: str) -> str:
    return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"


def homepage_filters(version: str, unix: str, windows: str) -> str:
    # Encode dollar signs as HTML so nginx does not interpret shell variables.
    def command(text: str) -> str:
        return escape(text).replace("$", "&#36;")
    heading = '<h2 id="install-title">安装客户端</h2>'
    changes = [
        (
            heading,
            heading + f'<p class="section-description">最新版 {version} 用于 MCP 直连。'
            '<a href="/guide/zh#self-hosted">查看自建接收端教程</a>。'
            '要连接本站现有账户，请使用<a href="/guide/zh#hosted">托管兼容客户端</a>。</p>',
        ),
        (
            '<h2 id="connect-title">连接你的工作目录</h2>'
            '<p class="section-description">安装客户端后，在需要操作的项目目录运行。</p>',
            '<h2 id="connect-title">连接本站托管账户</h2>'
            '<p class="section-description">先按<a href="/guide/zh#hosted">托管兼容指南</a>安装客户端，'
            '再在需要操作的项目目录运行。自建接收端请使用上方的最新版。</p>',
        ),
        (
            '<code id="install-unix">curl -fsSL '
            + f'{REPO}/releases/latest/download/install.sh | sh</code>',
            '<code id="install-unix">' + command(unix) + '</code>',
        ),
        (
            f'<code id="install-windows">irm {REPO}/releases/latest/download/install.ps1 | iex</code>',
            '<code id="install-windows">' + command(windows) + '</code>',
        ),
    ]
    return "# Managed by the SSMCP guide build.\n" + "".join(
        f"sub_filter {nginx_quote(before)} {nginx_quote(after)};\n" for before, after in changes
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--hosted-version", required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.hosted_version):
        parser.error("--hosted-version must use vMAJOR.MINOR.PATCH")
    args.output.mkdir(parents=True, exist_ok=True)
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = "v" + tomllib.load(manifest)["package"]["version"]
    unix, windows = install_commands(version, "ssmcp")
    en = guide("en", args.hosted_version, version)
    zh = guide("zh-CN", args.hosted_version, version)
    files = {
        "index.html": en,
        "en.html": en,
        "zh.html": zh,
        "style.css": (ROOT / "website/style.css").read_text(),
        "home-guide.conf": homepage_filters(version, unix, windows),
    }
    for name, content in files.items():
        (args.output / name).write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
