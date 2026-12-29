"""Run with python3 -m unittest discover -s website."""
import json
import re
import unittest
from html import unescape
from html.parser import HTMLParser
from urllib.parse import unquote
from xml.etree import ElementTree

import build_guide as site


class PublicPages(unittest.TestCase):
    def test_public_urls(self):
        files = site.discovery_files()
        urls = ElementTree.fromstring(files["sitemap.xml"])
        self.assertEqual({node.text for node in urls.iterfind(".//{*}loc")},
                         {site.SITE + path for path in ("/", "/guide/en", "/guide/zh")})
        self.assertIn(site.SITE + "/sitemap.xml", files["robots.txt"])
        self.assertIn("Disallow: /account", files["robots.txt"])
        for path in site.PAGES:
            head = site.metadata(path)
            self.assertIn(f'rel="canonical" href="{site.SITE}{path}"', head)
            data = json.loads(re.search(r'<script[^>]*>(.*?)</script>', head)[1])
            self.assertEqual(data["url"], site.SITE + path)

    def test_homepage_filters_localize_without_duplication(self):
        filters = site.homepage_filters(*site.install_commands())
        self.assertIn('class="copy-zh"', filters)
        self.assertIn('class="copy-en"', filters)
        self.assertIn('Install the client', filters)
        self.assertIn('安装客户端', filters)
        self.assertIn('/guide/en#plugins', filters)
        self.assertIn('/guide/zh#plugins', filters)
        self.assertIn('Self-hosted MCP gateway and device transfers', filters)
        self.assertEqual(filters.count('id="install-unix"'), 1)
        for language in ("en", "zh-CN"):
            self.assertIn('class="standalone guide-page"', site.guide(language))
            self.assertNotIn('src="/guide/ssmcp-logo.svg"', site.guide(language))

    def test_official_sponsor_is_linked_on_homepage_only(self):
        filters = site.homepage_filters(*site.install_commands())
        self.assertEqual(filters.count('id="sponsor-title"'), 1)
        self.assertEqual(filters.count('href="https://www.cloudns.net/" rel="sponsored"'), 1)
        self.assertEqual(filters.count('href="https://www.jtti.cc/zh?g=zzChromaOS" rel="sponsored noopener"'), 2)
        self.assertIn('src="/guide/jtti-banner.png"', filters)
        self.assertLess(filters.index('jtti-banner.png'), filters.index('cloudns.net'))
        self.assertIn('Jtti.cc 港/日/美/新CN2服务器40% OFF起，CN2 GIA/9929/CMIN2精品线路，无超售，建站首选', filters)
        self.assertIn('Jtti.cc 一手自有硬件与IP资源，高峰期稳定，终身循环优惠，支持USDT/支付宝/PayPal', filters)
        self.assertIn('ClouDNS is an official sponsor of SSMCP.', filters)
        self.assertIn('为 SSMCP 官方赞助商。', filters)
        self.assertIn('项目赞助 · Sponsorship', filters)
        for language in ("en", "zh-CN"):
            self.assertNotIn('id="sponsor-title"', site.guide(language))

    def test_unix_install_is_one_cli_script_everywhere(self):
        unix, windows = site.install_commands()
        self.assertEqual(unix.count(' | '), 1)
        self.assertTrue(unix.endswith('/releases/latest/download/install.sh | sh'))
        self.assertNotIn('export PATH', unix)
        self.assertNotIn('--dir', unix)
        for language in ("en", "zh-CN"):
            self.assertIn(unix, unescape(site.guide(language)))
        self.assertIn(unix, unescape(site.homepage_filters(unix, windows)).replace("\\'", "'"))

    def test_windows_install_uses_installer_defaults_and_preserves_policy(self):
        _, command = site.install_commands()
        self.assertEqual(len(command.splitlines()), 1)
        self.assertIn("releases/latest/download/install.ps1", command)
        self.assertIn("& $f", command)
        for forbidden in ("-Version", "-InstallDir", "-NoModifyPath",
                          "$env:Path", "ExecutionPolicy", "Create(", "Unblock-File"):
            self.assertNotIn(forbidden, command)
        for language in ("en", "zh-CN"):
            self.assertIn(command, unescape(site.guide(language)))
        for filename in ("getting-started.md", "getting-started.zh-CN.md"):
            self.assertIn(command, (site.ROOT / "docs" / filename).read_text())

    def test_examples_match(self):
        examples = []
        for language in ("en", "zh-CN"):
            page = site.guide(language)
            for slug in ("en", "zh"):
                self.assertIn(site.SITE + "/guide/" + slug, page)
                self.assertIn(site.SITE + "/guide/" + slug, site.discovery_files()["llms.txt"])
            blocks = re.findall(r"<pre><code>(.*?)</code></pre>", unescape(page), re.S)
            self.assertIn('mode = "0400"', blocks[2])
            self.assertIn("read /hello.txt", blocks[3])
            examples.append(blocks)
        self.assertEqual(*examples)


class RegistryLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.downloads = {}

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "a" and "download" in attrs:
            self.downloads[attrs["download"]] = attrs["href"]


class PluginCatalog(unittest.TestCase):
    def test_bilingual_manifest_downloads_match_registry(self):
        manifests = json.loads((site.ROOT / "plugins/registry.json").read_text())["plugins"]
        expected = {manifest["id"] + ".json": manifest for manifest in manifests}
        for language in ("en", "zh-CN"):
            page = site.guide(language)
            parser = RegistryLinks()
            parser.feed(page)
            self.assertEqual(set(parser.downloads), set(expected))
            for filename, href in parser.downloads.items():
                self.assertTrue(href.startswith("data:application/json;charset=utf-8,"))
                self.assertEqual(json.loads(unquote(href.split(",", 1)[1])), expected[filename])
                plugin_id = expected[filename]["id"]
                for command in (f"ssmcp plugin inspect {plugin_id} --registry",
                                f"ssmcp plugin install {plugin_id}",
                                f"ssmcp plugin enable {plugin_id} --yes"):
                    self.assertIn(f'<code class="plugin-command">{command}</code>', page)
                self.assertIn(expected[filename]["homepage"], page)
            self.assertIn('id="plugins"', page)
            self.assertIn('href="#plugins"', page)
            self.assertIn("plugins/registry.json", page)
            self.assertIn("plugins/manifest.schema.json", page)
            self.assertNotIn("plugin install p2mcp --enable", page)
        self.assertIn('/guide/zh#plugins', site.homepage_filters(*site.install_commands()))
        self.assertIn('/guide/en#plugins', site.discovery_files()["llms.txt"])
