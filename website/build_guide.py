"""Build the bilingual guide and homepage copy for the live portal."""

import argparse
import json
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
  $metadata
  <link rel="stylesheet" href="/guide/style.css">
</head>
<body>
<header class="site-header">
  <div class="wrap">
    <a class="brand" href="/"><img src="/guide/ssmcp-logo.svg" width="32" height="32" alt="">SSMCP</a>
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
    # Keep the CLI-only command exactly in sync with the platform READMEs.
    unix = readme_snippet("/releases/latest/download/install.sh | sh", "en")
    assert unix == readme_snippet("/releases/latest/download/install.sh | sh", "zh-CN")
    windows = (
        "$bin = Join-Path $env:LOCALAPPDATA 'ssmcp\\bin'; "
        f"& ([scriptblock]::Create((irm '{release}/install.ps1'))) "
        '-Version latest -InstallDir $bin -NoModifyPath; '
        '$env:Path = "$bin;$env:Path"'
    )
    return unix, windows


SITE = "https://ssmcp.lmm.best"
PAGES = {
    "/": ("SSMCP | 可自建的 MCP 网关与跨设备文件传输",
          "通过一个 MCP 地址访问已授权设备上的文件、命令和本地 MCP 服务。查看 SSMCP 客户端安装、只读挂载、局域网直传和自建中继指南。"),
    "/guide/zh": ("SSMCP 使用指南 | 安装、只读文件挂载与 MCP 客户端连接",
                  "从一个只读文件开始，验证 SSMCP 配置，连接 AI 客户端，了解跨设备传输和自建中继。"),
    "/guide/en": ("SSMCP quickstart | Mount a read-only file and connect an MCP client",
                  "Install the SSMCP CLI, verify a read-only mount, connect an AI client and learn how LAN file transfers and self-hosted relays work."),
}


def metadata(path: str) -> str:
    title, description = map(escape, PAGES[path])
    url = SITE + path
    tags = [
        f'<title>{title}</title>',
        f'<meta name="description" content="{description}">',
        f'<link rel="canonical" href="{url}">',
        '<meta property="og:type" content="website">',
        f'<meta property="og:title" content="{title}">',
        f'<meta property="og:url" content="{url}">',
        f'<meta property="og:description" content="{description}">',
        '<meta name="twitter:card" content="summary">',
    ]
    software = {"@type": "SoftwareSourceCode", "@id": SITE + "/#source",
                "name": "SSMCP", "codeRepository": REPO, "url": SITE + "/"}
    if path == "/":
        data = dict(software, description=description)
    else:
        for language, suffix in (("en", "en"), ("zh-CN", "zh"), ("x-default", "en")):
            tags.append(f'<link rel="alternate" hreflang="{language}" href="{SITE}/guide/{suffix}">')
        data = {"@type": "TechArticle", "headline": title, "description": description,
                "url": url, "inLanguage": "en" if path.endswith("/en") else "zh-CN",
                "about": software}
    data["@context"] = "https://schema.org"
    tags.append('<script type="application/ld+json">' + json.dumps(data, ensure_ascii=False) + '</script>')
    return "\n  ".join(tags)


def guide(language: str) -> str:
    unix, windows = install_commands()
    lang = "zh" if language == "zh-CN" else "en"
    template = Template((ROOT / "website" / f"guide-{lang}.html").read_text())
    content = template.substitute(
        repo=REPO, install_unix=escape(unix), install_windows=escape(windows),
        mounts=escape(readme_snippet('"/hello.txt" =', language)),
        check=escape(readme_snippet("config validate", language)),
        publish=escape(readme_snippet("ssmcp -F ./config.toml alice@", language)),
    )
    return PAGE.substitute(
        language=language, metadata=metadata("/guide/" + lang),
        current_en='aria-current="page"' if lang == "en" else "",
        current_zh='aria-current="page"' if lang == "zh" else "",
        content=content,
    )


def discovery_files() -> dict[str, str]:
    excluded = ("account", "oauth", "mcp", "_/", "api/", "internal/", "payments/", "tunnel/", "healthz")
    robots = "User-agent: *\n" + "".join(f"Disallow: /{p}\n" for p in excluded)
    urls = "".join(f"  <url><loc>{SITE}{path}</loc></url>\n" for path in PAGES)
    return {
        "robots.txt": robots + f"\nSitemap: {SITE}/sitemap.xml\n",
        "sitemap.xml": '<?xml version="1.0" encoding="UTF-8"?>\n'
                       '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
                       + urls + '</urlset>\n',
        "llms.txt": f"""# SSMCP

> SSMCP is a self-hostable Model Context Protocol gateway and CLI for accessing selected files, commands and local MCP services across authorized devices.

## Guides
- [Quickstart]({SITE}/guide/en): Install the CLI, verify a read-only file and connect via Streamable HTTP.
- [中文入门]({SITE}/guide/zh): 安装、只读挂载、AI 客户端接入与自建中继。
- [Source and installation]({REPO}): Client platforms and release links.
- [Configuration and hosting]({REPO}/blob/main/README.ai.md): CLI and ssmcpd reference.
- [Mount permissions]({REPO}/blob/main/docs/filesystem.md): File access modes.
- [File transfers]({REPO}/blob/main/docs/file-transfer.md): Relay authorization, direct LAN copies and fallback.
""",
    }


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
        '<p><a href="/guide/zh">只读挂载指南</a> · <a href="/guide/zh#transfer">跨设备传文件</a> · <a href="/guide/en">English guide</a></p>'
        '</section></main>'
    )
    filters = [
        ('<meta name="description" content="通过一个 MCP 地址访问发布端挂载的本地服务、命令、技能和文件。">', ''),
        ('<title>SSMCP</title>', metadata("/").replace("\n", " ")),
        ('把本机资源<br>挂到同一个入口', 'SSMCP<br>跨设备 MCP 网关'),
        ('用 SSMCP 发布本地 MCP 服务、命令行工具、技能和文件。',
         'SSMCP 是可自建的模型上下文协议（MCP）网关。你可以发布指定的文件、命令行工具、技能和本地 MCP 服务。'),
        ('</main>', install),
    ]
    return "# Managed by the SSMCP guide build.\n" + "".join(
        f"sub_filter {nginx_quote(old)} {nginx_quote(new)};\n" for old, new in filters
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
        **discovery_files(),
        "ssmcp-logo.svg": (ROOT / "website/ssmcp-logo.svg").read_text(),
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
