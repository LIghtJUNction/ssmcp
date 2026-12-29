"""Build the bilingual guide and homepage copy for the live portal."""

import argparse
import json
from html import escape
from pathlib import Path
import re
from string import Template
from urllib.parse import quote, urlsplit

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
<body class="standalone guide-page">
<header class="site-header">
  <div class="wrap">
    <a class="brand" href="/">SSMCP<span class="brand-dot" aria-hidden="true">.</span></a>
    <nav aria-label="Language">
      <a href="/guide/en" lang="en" $current_en>English</a>
      <a href="/guide/zh" lang="zh-CN" $current_zh>简体中文</a>
      <a href="#plugins">$plugins_link</a>
    </nav>
  </div>
</header>
<main class="wrap">
$content
</main>
<script src="/install-copy.js" defer></script>
</body>
</html>
""")


def readme_snippet(name: str, language: str) -> str:
    suffix = ".zh-CN" if language == "zh-CN" else ""
    readme = (ROOT / f"README{suffix}.md").read_text()
    blocks = re.findall(r"^```(?:toml|sh|powershell)\n(.*?)^```", readme, re.M | re.S)
    return next(block.rstrip() for block in blocks if name in block)


def install_commands() -> tuple[str, str]:
    unix = readme_snippet("/releases/latest/download/install.sh | sh", "en")
    windows = readme_snippet("/releases/latest/download/install.ps1", "en")
    assert unix == readme_snippet("/releases/latest/download/install.sh | sh", "zh-CN")
    assert windows == readme_snippet("/releases/latest/download/install.ps1", "zh-CN")
    return unix, windows


SITE = "https://ssmcp.lmm.best"
PAGES = {
    "/": ("SSMCP | 可自建的 MCP 网关与跨设备文件传输",
          "通过一个 MCP 地址访问已授权设备上的文件、命令和本地 MCP 服务。查看 SSMCP 客户端安装、插件目录、只读挂载、局域网直传和自建中继指南。"),
    "/guide/zh": ("SSMCP 使用指南 | 安装、只读文件挂载与 MCP 客户端连接",
                  "从一个只读文件开始，验证 SSMCP 配置，连接 AI 客户端，探索官方插件目录、跨设备传输和自建中继。"),
    "/guide/en": ("SSMCP quickstart | Mount a read-only file and connect an MCP client",
                  "Install the SSMCP CLI, verify a read-only mount, explore the official plugin registry and learn how LAN file transfers and self-hosted relays work."),
}


def metadata(path: str, language: str = "zh-CN") -> str:
    title, description = map(escape, PAGES[path])
    if path == "/" and language == "en":
        title = "SSMCP | Self-hosted MCP gateway and device transfers"
        description = "Access authorized files, commands and local MCP services from one endpoint. Install the client, explore plugins and self-host a relay."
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



def plugin_cards(language: str) -> str:
    """Render the same reviewed manifest data bundled in the CLI, not device state."""
    zh = language == "zh-CN"
    registry = json.loads((ROOT / "plugins/registry.json").read_text())
    if registry.get("schema_version") != 1:
        raise ValueError("unsupported registry schema")
    localized = {
        "p2mcp": "将已在本机运行的 p2mcp Streamable HTTP MCP 服务接入 SSMCP。",
        "desktop-commander": "将已独立安装的开源 Desktop Commander stdio MCP 程序接入 SSMCP；预设不会自动下载安装程序。",
        "mcp-memory": "将已独立安装的官方 MCP 知识图谱记忆服务（mcp-server-memory）接入 SSMCP。",
        "mcp-sequential-thinking": "将已独立安装的官方 MCP 分步推理服务（mcp-server-sequential-thinking）接入 SSMCP。",
        "mcp-fetch": "将已独立安装的官方 MCP 网页抓取服务（mcp-server-fetch）接入 SSMCP。",
        "mcp-git": "将已独立安装的官方 MCP Git 仓库服务（mcp-server-git）接入 SSMCP。",
    }
    cards = []
    ids = set()
    for manifest in registry["plugins"]:
        plugin_id = manifest["id"]
        if (not re.fullmatch(r"[a-z](?:[a-z0-9-]{0,62}[a-z0-9])?", plugin_id)
                or plugin_id in ids or manifest.get("schema_version") != 1):
            raise ValueError(f"invalid registry entry: {plugin_id}")
        ids.add(plugin_id)
        homepage = urlsplit(manifest["homepage"])
        if homepage.scheme != "https" or not homepage.hostname or homepage.username or homepage.password:
            raise ValueError(f"invalid homepage: {plugin_id}")
        raw = json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
        download = "data:application/json;charset=utf-8," + quote(raw, safe="")
        inspect = f"ssmcp plugin inspect {plugin_id} --registry"
        install = f"ssmcp plugin install {plugin_id}"
        enable = f"ssmcp plugin enable {plugin_id} --yes"
        description = localized.get(plugin_id, manifest["description"]) if zh else manifest["description"]
        e = escape
        cards.append(f'''<article class="plugin-card" id="plugin-{e(plugin_id)}">
<h3>{e(manifest["name"])}</h3>
<p class="plugin-meta"><code>{e(plugin_id)}</code> · {"清单版本" if zh else "Manifest version"} {e(manifest["version"])}</p>
<p>{e(description)}</p>
<p><a href="{e(manifest["homepage"], quote=True)}">{"项目主页" if zh else "Project homepage"}</a> · <a href="{e(download, quote=True)}" download="{e(plugin_id)}.json">{"下载清单 JSON" if zh else "Download manifest JSON"}</a></p>
<details><summary>{"查看配置、清单和安装步骤" if zh else "Review configuration, manifest and installation"}</summary>
<pre><code class="plugin-config">{e(manifest["config"])}</code></pre>
<pre><code class="plugin-manifest">{e(raw)}</code></pre>
<p class="plugin-meta">{"1. 在发布设备上查看当前 CLI 的注册表清单：" if zh else "1. Review the current CLI registry manifest on the publishing device:"}</p>
<pre><code class="plugin-command">{e(inspect)}</code></pre>
<p class="plugin-meta">{"2. 安装配置（默认禁用）：" if zh else "2. Install configuration (disabled by default):"}</p>
<pre><code class="plugin-command">{e(install)}</code></pre>
<p class="plugin-meta">{"3. 确认信任且依赖已准备好后再启用：" if zh else "3. Enable only after confirming trust and preparing dependencies:"}</p>
<pre><code class="plugin-command">{e(enable)}</code></pre>
</details>
</article>''')
    return "\n".join(cards)

def guide(language: str) -> str:
    unix, windows = install_commands()
    lang = "zh" if language == "zh-CN" else "en"
    template = Template((ROOT / "website" / f"guide-{lang}.html").read_text())
    content = template.substitute(
        repo=REPO, install_unix=escape(unix), install_windows=escape(windows),
        mounts=escape(readme_snippet('"/hello.txt" =', language)),
        check=escape(readme_snippet("config validate", language)),
        publish=escape(readme_snippet("ssmcp -F ./config.toml alice@", language)),
        plugin_cards=plugin_cards(language),
    )
    return PAGE.substitute(
        language=language, metadata=metadata("/guide/" + lang),
        current_en='aria-current="page"' if lang == "en" else "",
        current_zh='aria-current="page"' if lang == "zh" else "",
        plugins_link="插件目录" if lang == "zh" else "Plugins",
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
- [Plugin catalog]({SITE}/guide/en#plugins): Browse the bundled registry, download manifests and copy local commands.
- [插件目录]({SITE}/guide/zh#plugins): 浏览官方预设与本地管理命令。
- [Plugin specification]({REPO}/blob/main/docs/plugins.md): Manifest, installation and registry submission.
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
        '<section class="install-card" aria-labelledby="install-title"><p class="install-badge"><span class="copy-zh" lang="zh-CN">一键安装 · 交互式首次配置</span><span class="copy-en" lang="en">ONE-LINE INSTALL · INTERACTIVE SETUP</span></p><h2 id="install-title"><span class="copy-zh" lang="zh-CN">安装客户端</span><span class="copy-en" lang="en">Install the client</span></h2>'
        '<h3>Linux / macOS</h3><div class="install-cmd-row"><pre class="cmd-box"><code id="install-unix">' + command(unix)
        + '</code></pre><button type="button" class="copy-btn primary" data-copy-target="install-unix" data-copied-label="✓"><span class="copy-zh" lang="zh-CN">一键复制</span><span class="copy-en" lang="en">Copy</span></button></div><h3>Windows PowerShell</h3><div class="install-cmd-row"><pre class="cmd-box"><code id="install-windows">'
        + command(windows) + '</code></pre><button type="button" class="copy-btn primary" data-copy-target="install-windows" data-copied-label="✓"><span class="copy-zh" lang="zh-CN">一键复制</span><span class="copy-en" lang="en">Copy</span></button></div>'
        '<h3><span class="copy-zh" lang="zh-CN">一行救援模式（无需配置，自动挂载 Shell）</span><span class="copy-en" lang="en">One-line rescue mode (zero config, auto-mounts shells)</span></h3>'
        '<div class="install-cmd-row"><pre class="cmd-box"><code id="install-rescue">ssmcp rescue ssmcp.lmm.best</code></pre><button type="button" class="copy-btn" data-copy-target="install-rescue" data-copied-label="✓"><span class="copy-zh" lang="zh-CN">复制</span><span class="copy-en" lang="en">Copy</span></button></div>'
        '<p class="copy-zh" lang="zh-CN"><a href="/guide/zh#rescue">救援模式与扫码授权</a> · <a href="/guide/zh">只读挂载指南</a> · <a href="/guide/zh#transfer">跨设备传文件</a> · <a href="/guide/zh#plugins">官方插件目录</a> · <a href="/guide/en">English guide</a></p>'
        '<p class="copy-en" lang="en"><a href="/guide/en#rescue">Rescue mode &amp; QR auth</a> · <a href="/guide/en">Read-only mount guide</a> · <a href="/guide/en#transfer">File transfers</a> · <a href="/guide/en#plugins">Plugin catalog</a> · <a href="/guide/zh">简体中文</a></p>'
        '</section>'
        '<section aria-labelledby="sponsor-title">'
        '<h2 id="sponsor-title">项目赞助 · Sponsorship</h2>'
        '<p><a href="https://www.jtti.cc/zh?g=zzChromaOS" rel="sponsored noopener" target="_blank">'
        '<img src="/guide/jtti-banner.png" alt="Jtti.cc HK/JP/US/SG CN2 Cloud Servers" width="420" height="88"></a></p>'
        '<p><strong><a href="https://www.jtti.cc/zh?g=zzChromaOS" rel="sponsored noopener" target="_blank">Jtti.cc</a></strong>'
        ' 感谢 Jtti 为 SSMCP 提供开源服务器赞助。 / Thanks to Jtti for sponsoring SSMCP open-source servers.</p>'
        '<p>Jtti.cc 港/日/美/新CN2服务器40% OFF起，CN2 GIA/9929/CMIN2精品线路，无超售，建站首选<br>'
        'Jtti.cc 一手自有硬件与IP资源，高峰期稳定，终身循环优惠，支持USDT/支付宝/PayPal</p>'
        '<p><a href="https://www.cloudns.net/" rel="sponsored">ClouDNS</a>'
        ' 为 SSMCP 官方赞助商。 / ClouDNS is an official sponsor of SSMCP.</p>'
        '</section></main>'
    )
    filters = [
        ('<meta name="description" content="通过一个 MCP 地址访问发布端挂载的本地服务、命令、技能和文件。">', ''),
        ('<title>SSMCP</title>', metadata("/").replace("\n", " ")),
        ('<meta name="description" content="Access authorized files, commands, skills and local MCP services from one endpoint.">', ''),
        ('<title>SSMCP | Self-hosted MCP gateway</title>', metadata("/", "en").replace("\n", " ")),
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
    (args.output / "jtti-banner.png").write_bytes((ROOT / "website/jtti-banner.png").read_bytes())


if __name__ == "__main__":
    main()
