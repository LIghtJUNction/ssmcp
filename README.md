<div align="center">
  <img src="website/ssmcp-logo.svg" alt="SSMCP product logo" width="152" height="152">
  <h1>SSMCP</h1>
</div>

<!-- readmeter:views -->
![README](https://github.com/LIghtJUNction/gh-readmeter/releases/download/portfolio-readmeters/repo-1459020791.gif)![README views (estimated)](https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/portfolio-readmeters/repo-1459020791.gif.svg?label=README+views+%28estimate%29&style=flat-square&labelColor=24292f&color=087f70&displayAssetName=false)
<!-- /readmeter:views -->

<div align="center">

**English** · [简体中文](README.zh-CN.md) · [Public demo](#public-live-demo) · [CLI install](#install-the-cli) · [Download](#download-and-install) · [Comparison](#ssmcp-vs-desktop-commander) · [Setup](#set-up-your-first-relay) · [AI reference](README.ai.md) · [Orca plugin](#ssmcp-for-orca) · [Plugins](#plugins-and-registry) · [Explore further](#explore-further)

*SSMCP Shares Mounted Capabilities with Permission.*

</div>

## Sponsors

<p align="center">
  <a href="https://www.jtti.cc/zh?g=zzChromaOS" target="_blank" rel="sponsored noopener">
    <img src="website/jtti-banner.png" alt="Jtti.cc HK/JP/US/SG CN2 Cloud Servers" width="420" />
  </a>
</p>

Special thanks to **[Jtti.cc](https://www.jtti.cc/zh?g=zzChromaOS)** for sponsoring open-source server infrastructure for SSMCP.

- Jtti.cc HK/JP/US/SG CN2 servers from 40% OFF — premium CN2 GIA / 9929 / CMIN2 routes, no overselling, top choice for web hosting.
- Jtti.cc first-hand owned hardware and IP resources — stable during peak hours, lifetime recurring discount, supports USDT / Alipay / PayPal.

Special thanks to **[ClouDNS](https://www.cloudns.net/)** for sponsoring DDoS-protected Managed DNS and DNS Failover hosting for SSMCP.

**SSMCP (Secure Sharing MCP) is a self-hostable Model Context Protocol (MCP) gateway and CLI.** Connect an AI client to selected files, commands and local MCP services across devices. [Quickstart](https://ssmcp.lmm.best/guide/en)

**Keep it simple. Convention over configuration.** One main configuration file plus one sibling `.d/` fragment directory, with credentials and runtime state kept separate.

- **User config:** `~/.config/ssmcp/config.toml` + `config.d/` (Windows: `%USERPROFILE%\.config\ssmcp\config.toml` + `config.d\`). Nonempty `XDG_CONFIG_HOME` overrides the user config root.
- **Linux system:** `/etc/ssmcp/config.toml` + `config.d/`; **Android root module:** `/data/adb/ssmcp/config.toml` + `config.d/`. With `-F FILE`, the fragment directory replaces the file extension with `.d`.
- **Receiver (`ssmcpd`):** `/etc/ssmcpd/tunnel.toml` by default (or its own `-F FILE`), independent of publisher fragments. [Config paths and overrides](docs/configuration.d.md) · [Android ordinary mode](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md)

Check a project from your phone, copy files between devices, or use [p2mcp](https://github.com/LIghtJUNction/p2mcp) to continue a local Codex or Claude Code session.

## Public live demo

A live public SSMCP instance is running on a 2 vCPU / 2 GiB RAM Debian 13 server with a public IP (`177.3.91.61`), publishing the unprivileged `public` user's shell (`/bash`, `/sh`) and writable `/workspace` through `ssmcp` + `ssmcpd` with no account and no login required:

- **Streamable HTTP MCP endpoint:** `https://public.lmm.best/mcp`
- **Health check:** `https://public.lmm.best/healthz`
- **Exposed mounts:** `/bash`, `/sh`, `/workspace`
- **Isolation:** runs as the non-root `public` user (`NoNewPrivileges=yes`, zero Linux capabilities, no `sudo`, read-only service configs, 512 MiB memory / 128 task limit).

Add `https://public.lmm.best/mcp` directly in any MCP client that supports Streamable HTTP (no Bearer token or OAuth flow needed), then invoke the `shell` tool, for example `ls /` or `{"interpreter":"/bash","command":"id; uname -a"}`. Because this server is shared publicly, do not place private data or credentials on it.

## SSMCP vs. Desktop Commander

**Open source on both ends.** SSMCP's native [client (`ssmcp`)](src/bin/ssmcp.rs) and [relay server (`ssmcpd`)](src/bin/ssmcpd.rs) are fully open source under the [MIT license](LICENSE). Inspect the code on both sides, build it yourself, and deploy the relay on infrastructure you control.

| | SSMCP | Desktop Commander |
| --- | --- | --- |
| Device-side software | MIT-licensed native client/publisher | [MIT-licensed local MCP server and device agent](https://github.com/wonderwhy-er/DesktopCommanderMCP) |
| Remote relay | **MIT-licensed native server, with public implementation** | [Hosted remote service](https://github.com/desktop-commander/remote-desktop-commander) is proprietary; its docs and manifests are public, not its backend implementation |
| Deployment | [Self-host the native relay](README.ai.md#run-the-server) on your own network or server | Local MCP can run on your machine; remote access uses the vendor-hosted relay |
| Shared resources | Explicit [file, command and MCP resource mounts](docs/filesystem.md), with permission modes and access grants | File/terminal tools run with the paired OS user's privileges; [configuration guardrails and device revocation](https://github.com/desktop-commander/remote-desktop-commander/blob/main/SECURITY.md) |

Neither system inherently sandboxes arbitrary commands: an executable shell mount in SSMCP can act with the publisher's OS permissions. The open-source claim here covers the native core; the optional [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) is maintained separately under [its own license](https://github.com/LIghtJUNction/ssmcp-worker/blob/main/LICENSE).

## Plugins and registry

Extend SSMCP without modifying its core through two separate, explicit extension points (plus read-only discovery of platform runtimes such as Android `ssmcp-unix` via `ssmcp plugin runtimes`):

- **Publisher config plugins (`ssmcp`)**: named, versioned JSON manifests that install a namespaced TOML fragment in `config.d/plugin-<id>.toml` (or `.toml.disabled` while disabled), reusing the normal `[mounts]` / `[resources]` model and live reload with no install scripts or separate plugin protocol.
- **Server-side `wasmcp` plugins (`ssmcpd`)**: sandboxed `wasm32-wasip2` WebAssembly Components configured under `[[tools.wasm]]`, implementing `wasmcp:mcp-v20251125/tools@0.1.1` in a default-deny Wasmtime sandbox (no host FS/network/env; bounded memory, fuel, timeout, concurrency, and SHA-256 pinning).

| Official preset | What it connects |
| --- | --- |
| `p2mcp` | An independently running local [p2mcp](https://github.com/LIghtJUNction/p2mcp) MCP endpoint for coding-agent sessions |
| `desktop-commander` | The [open-source Desktop Commander local MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP), without its proprietary hosted relay |

```sh
ssmcp plugin search
ssmcp plugin inspect desktop-commander
ssmcp plugin install desktop-commander
ssmcp plugin enable desktop-commander --yes
ssmcp plugin list
ssmcp plugin disable desktop-commander
```

For a previously reviewed preset, one command installs and enables the configuration: `ssmcp plugin install p2mcp --enable`.

An installation is disabled by default. Review the exact command, endpoint and mount before enabling; a running publisher can reload enabled fragments. Start/install the upstream dependency separately as described in the [plugin guide](docs/plugins.md). Use the existing resource tree (for example `/_users/<owner>/<device>/desktop-commander`) to discover its tools. `plugin update` and `plugin remove` manage the same fragment.

**Create and publish a plugin:** run `ssmcp plugin init my-plugin` to generate a manifest template, fill in its JSON, then run `ssmcp plugin validate ./ssmcp-plugin.json` and `ssmcp plugin publish ./ssmcp-plugin.json > registry-entry.json` to prepare a validated registry entry (local output only). Distribute the reviewed manifest with your project; users can install it from a local file. Submit a pull request to the [official registry](plugins/registry.json) with its source and manifest for review. The bundled registry tracks reviewed presets as SSMCP is updated; it does not execute installation scripts or silently fetch arbitrary plugins.

[Plugin guide & manifest spec](docs/plugins.md) · [Publisher schema](plugins/manifest.schema.json) · [Server-side wasmcp plugins](docs/wasmcp-plugins.md) · [wasmcp schema](plugins/wasmcp-manifest.schema.json) · [Registry](plugins/registry.json).

## Download and install

Choose the latest **stable release** for the component you need. The core, Android app, Windows desktop and companion projects are released independently; their version numbers need not match.

### Desktop, CLI and native relay

| Platform / package | Download | Installation |
| --- | --- | --- |
| **Windows desktop · Full MSI (x64)** | [Latest release](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<version>-x64.msi` | Install for the current user; includes .NET desktop runtime and CLI. |
| **Windows desktop · Light MSI (x64)** | [Latest release](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<version>-x64-light.msi` | Same features and CLI; requires the [Microsoft .NET Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet) version specified by the release notes. |
| Windows desktop · Portable ZIP (x64) | [Latest release](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<version>-x64.zip` | Unzip the entire directory and run `SSMCP.exe`; includes runtime and CLI. |
| Windows CLI / `ssmcpd` | [x64 ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-pc-windows-msvc.zip) · [ARM64 ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-pc-windows-msvc.zip) | [PowerShell installer](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1) or unzip both executables. |
| Linux CLI / `ssmcpd` | [x86_64](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-unknown-linux-gnu.tar.gz) · [ARM64](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-unknown-linux-gnu.tar.gz) | [Shell installer](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh) or extract both executables. |
| macOS CLI / `ssmcpd` | [Intel](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-apple-darwin.tar.gz) · [Apple Silicon](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-apple-darwin.tar.gz) | [Shell installer](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh) or extract both executables. |
| Arch Linux | [ssmcp-bin](https://aur.archlinux.org/packages/ssmcp-bin) · [ssmcp](https://aur.archlinux.org/packages/ssmcp) · [ssmcp-git](https://aur.archlinux.org/packages/ssmcp-git) | [AUR installs](#install-the-cli); upstream also provides the x86_64 `ssmcp-bin-*.pkg.tar.zst` and `ssmcp-*-aur-recipes.tar.gz` in [latest core release](https://github.com/LIghtJUNction/ssmcp/releases/latest). |
| Source build | [Latest core release](https://github.com/LIghtJUNction/ssmcp/releases/latest) → `ssmcp-*-source.tar.gz` | [Build from source](docs/getting-started.md#build-from-source) with Rust; installs both executables. |

[Latest Windows desktop release](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) · [Desktop SHA-256](https://github.com/LIghtJUNction/ssmcp-win/releases/latest/download/SHA256SUMS.txt) · [Latest core release](https://github.com/LIghtJUNction/ssmcp/releases/latest) · [Core SHA-256](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/SHA256SUMS)

Windows GUI asset filenames contain their release version, so choose the named package in the **Assets** section of the latest release. Direct archive links use version-independent filenames where available. Verify the published checksums and check the signing information in the release notes before installation.

The desktop app and standalone CLI/relay are independently released. The desktop app includes its own bundled client; see its release notes for the bundled version. The native CLI ZIP also supports ARM64. The CLI installers above install only the `ssmcp` client; the platform archives include the separate `ssmcpd` server executable. [Server deployment guide](README.ai.md#run-the-server).

### Android

| Package | Download | Installation |
| --- | --- | --- |
| Android 9+ manager (no root required) | [Android releases](https://github.com/LIghtJUNction/ssmcp-android/releases) → `ssmcp-android.apk` | Install the APK, choose Ordinary or Root mode before signing in. |
| Android Publisher / CLI service extension | [Android releases](https://github.com/LIghtJUNction/ssmcp-android/releases) → `ssmcp-service.apk` | Normally installed from the manager's Ordinary-mode setup; ARM64 / x86-64. |
| Magisk / KernelSU · Core only (ARM64, Android 8+) | [Latest module ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-magisk-arm64.zip) | Flash in the root manager and reboot. |
| Magisk / KernelSU · Core + manager (ARM64, Android 9+) | [Latest module + APK ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-magisk-arm64-with-app.zip) | Flash the combined offline package and reboot. |

[Android setup guide](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) · [Android update feed](https://github.com/LIghtJUNction/ssmcp-android/blob/main/update.json) · [Root module guide](packaging/magisk/README.md)

The Android app is released independently and has an in-app updater. Check the `tag` in the official Android update feed above, select that release in the Android releases list, then download the appropriate APK and its matching `.sha256` file from Assets. Do not assume the newest core tag has the newest manager.

### Companion projects and integrations

| Project | Download / installation |
| --- | --- |
| **Orca plugin** | [Latest release](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest) · [Install in Orca](#ssmcp-for-orca) |
| **p2mcp** | [Latest release](https://github.com/LIghtJUNction/p2mcp/releases/latest) · [Linux/macOS installer](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/install.sh) · [AUR](https://aur.archlinux.org/packages/p2mcp) · [Setup guide](https://github.com/LIghtJUNction/p2mcp) |
| **SSMCP Worker** | [Latest source release](https://github.com/LIghtJUNction/ssmcp-worker/releases/latest) · [Cloudflare deployment guide](https://github.com/LIghtJUNction/ssmcp-worker) (no standalone binary) |
| Android MCP extensions | [Source and installation guides](https://github.com/LIghtJUNction/android-mcp-extensions) (no public binary release; Android MCP Core is distributed separately) |

For p2mcp manual downloads: [Linux x86_64](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-x86_64-unknown-linux-musl.tar.gz) · [Linux ARM64](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-aarch64-unknown-linux-musl.tar.gz) · [macOS Intel](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-x86_64-apple-darwin.tar.gz) · [macOS Apple Silicon](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-aarch64-apple-darwin.tar.gz) · [SHA-256](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/SHA256SUMS).

Requires Linux 5.8+ with glibc 2.35+ or macOS 12+ for the SSMCP native client. If new terminals cannot find `ssmcp`, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` or `~/.zshrc`.

The script installs the `ssmcp` client, but does not install or start background services. A relay connects your devices to the AI. You can use an existing relay address or [host your own native relay](README.ai.md#run-the-server) or Cloudflare Worker.

<a href="docs/getting-started.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="Choose a platform and open its installation guide." width="100%" /></a>

## SSMCP for Orca

**Use your authorized devices, files and MCP tools inside Orca agents.** [SSMCP for Orca](https://github.com/LIghtJUNction/ssmcp-orca) is an independent, native community plugin that contributes the hosted SSMCP MCP endpoint.

[![SSMCP for Orca](https://img.shields.io/github/v/release/LIghtJUNction/ssmcp-orca?label=Orca%20plugin&style=flat-square&color=131518)](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest) · [Orca community listing](https://orca.dev/plugins/lightjunction/ssmcp-orca) · [Plugin source and setup](https://github.com/LIghtJUNction/ssmcp-orca)

Requires Orca 1.4.276 or newer:

1. Find SSMCP in Orca's community plugin catalog. If installing from Git instead, copy the tag from the [latest stable plugin release](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest), open **Settings → Plugins → Add plugin → From a Git URL**, and replace `RELEASE_TAG` with that tag:

   ```text
   https://github.com/LIghtJUNction/ssmcp-orca.git#RELEASE_TAG
   ```
2. Approve the declared Streamable HTTP MCP server. In **Settings → MCP servers → From plugins**, select SSMCP, complete OAuth sign-in, and choose the agents/workspaces that should have access.
3. Publish the resources you intend to share using [the SSMCP setup wizard](#set-up-your-first-relay). Start a new Orca agent session and ask it to list the authorized devices with `ls /_users`.

v0.2.x runs as a `trusted-worker` plugin with configurable multi-relay switching (`ssmcp` and `ssmcp-api` built in), a **SSMCP Relays** sidebar panel, status-bar latency cycling, and live health checks. Add or manage custom self-hosted HTTPS `/mcp` relays directly in the sidebar panel or in **Settings → Plugins → SSMCP**.

## Install the CLI

Paste the block for your platform. It installs only the `ssmcp` client and prints its version.

**Linux / macOS**

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
```

**Windows PowerShell**

```powershell
$f = "$env:TEMP\ssmcp-$([guid]::NewGuid()).ps1"; try { irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1' -OutFile $f -ErrorAction Stop; & $f } finally { Remove-Item -LiteralPath $f -ErrorAction SilentlyContinue }
```

**Arch Linux (AUR)**

Choose one of the AUR packages and run its command with your AUR helper. AUR versions may lag upstream; compare the package version with the latest core release. To get the newest official build, use the installers or [downloads](#download-and-install) above.

```sh
paru -S ssmcp-bin  # Prebuilt AUR version
paru -S ssmcp      # Build AUR's packaged version from source
paru -S ssmcp-git  # Build the latest development version from Git
```

Use `yay` instead of `paru` if that is your AUR helper.

## Set up your first relay

**Recommended after installation** — run the wizard in an interactive terminal.

```sh
ssmcp setup
```

1. Press Enter for English or choose 简体中文. Enter your relay domain and connection name, or replace the example in `alice@relay.example.com`. You can also use a saved alias, `alice@relay.example.com:8443` or an HTTPS URL ending in `/mcp`.
2. Confirm the device name. On Linux and Android, choose a shell such as `bash` and a free path such as `/bash`, or press Enter to skip. **A shell can run arbitrary commands as the publisher and reach files outside mounted folders.** New shells get execute-only mode `0100` on the selected relay. Active publishers may reload the change immediately.
3. Choose your login method and review the mounts. Select **1** to sign in, save and publish in this terminal, or **2** to save without starting another publisher. Verify the TLS fingerprint with the operator before typing `yes`. Confirm the device code on a signed-in device or authorize in your browser. Keep the publishing terminal open. Ctrl-C stops publishing.
4. Copy the printed **MCP Server URL**. In [ChatGPT Plugins](https://developers.openai.com/plugins/deploy/connect-chatgpt), choose **+ → Add custom MCP server**, enter a name and description, paste the URL, select OAuth and review permissions. Create and install the plugin, then select it with `@` in a new chat. Your workspace must permit custom servers and the HTTPS endpoint must be reachable. For other agents choose **Streamable HTTP** and authorize separately. Keep publisher credentials private.
5. Ask the agent to run `ls /_users` with its MCP `shell` tool. For a device named `laptop` with Bash at `/bash`, try `exec /_users/<owner>/laptop/bash -- echo SSMCP_OK`. The wizard prints commands for your configuration, including Codex CLI and how to reconnect.

Run `ssmcp setup` again to reuse valid credentials, device names and existing shells. It preserves other relays and configuration fragments, skips unchanged writes and never installs a service. The first relay becomes the background target if none exists. Use `ssmcp -F ./work.toml setup` for a separate file or `ssmcp --interactive --lang zh-CN` for Chinese.

Windows supports PowerShell and cmd in owner-only foreground sessions on compatible relays. Use the printed launch command to opt in again. macOS can publish files and MCP services. Native executable mounts require Linux or Android. [Manual setup](#share-one-read-only-file) · [Background publishing](docs/getting-started.md#run-in-the-background)

### Update without stopping the running connection

Native Linux, macOS and Windows CLIs support:

```sh
ssmcp update --check
ssmcp update
ssmcpd update
```

The updater verifies the release, replaces only the selected executable, and retains one previous version. Use `ssmcp update --rollback` or `ssmcpd update --rollback` to restore it. Restart running processes separately to load the new version. On Linux, [check which applications the service may stop](docs/cli-management.md#before-restarting-a-systemd-service) first. On Arch, use the package manager for its installations. On Android, use the module manager. [Update details](docs/cli-management.md#native-updates)

## One chat, your authorized devices

[Watch the SSMCP introduction on Douyin (Chinese)](https://www.douyin.com/video/7720101235069006521)

## What makes SSMCP different

**Both devices say OK. Which one answered?** Two stations expose `status`. Both can reply `OK`. The operator wants station two, published as `lab`. Here is what the agent sends through the relay’s MCP `shell`.

```text
read /_users/<owner>/lab/snapshot.txt
read /_users/<owner>/lab/station/reading
exec /_users/<owner>/lab/station/status {}
```

The first line reads a saved file, the second gets a live reading, and the third runs a check. **The standout design choice is that the path names both the device and the resource.** Each station keeps its own tool names. An operator can check the request against the work order, then compare the station label in the reply.

**The gateway keeps the interface small by exposing resources as mounts.** A single mount entry can share a read-only snapshot. You can put an existing file to work without writing an MCP server for it. Data collection and decisions stay at the station. An agent uses one MCP endpoint, and an existing Linux script can read the same file through a local [mcpfs](docs/mcpfs.md) directory. [Device routing](src/tunnel/server/hosts/routing.rs) · [Permission checks](src/proxy/filesystem.rs)

**One in-process core, two parallel views.** The publisher builds a single `PublisherProxy` from `config.toml` and `config.d/*.toml` (including enabled plugin fragments), then serves the remote HTTPS tunnel and an optional local Linux `mcpfs` FUSE mount side by side. Publishing never depends on FUSE, and `mcpfs` projects that same live tree rather than acting as its upstream source:

```text
config.toml + config.d/*.toml
             │
             ▼
      PublisherProxy
        ├── tunnel::Client ──▶ HTTPS tunnel ──▶ ssmcpd ──▶ MCP shell
        └── mcpfs::Service ──▶ Linux FUSE   ──▶ ~/MCP (optional)
```

[Publisher wiring](src/client.rs) · [Shared proxy](src/proxy.rs) · [Local/remote mcpfs](src/client/mcpfs.rs)

[![Featured on Origin Tech](https://origintech.live/badge.svg)](https://origintech.live/products/ssmcp)

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="A laptop sends a copy of beat.wav through a relay to a phone. Open the file transfer and resume guide." width="100%" /></a>

Ask your AI to [copy a file between devices](#copy-a-file-between-devices) and check the result. The relay authorizes the copy. Devices on the same private IPv4 subnet try an authenticated LAN connection first. If it fails, the relay carries the remaining bytes. [Automatic relay selection in the CLI](docs/routing.md) · [Share with others](docs/access.md)

<a name="configuration-reference"></a>

## Share one read-only file

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="The local file note.txt appears as /hello.txt with read-only mode 0400. Open a separate example with multiple mounts." width="100%" /></a>

Create an empty folder on your computer. Inside it, save `Hello, SSMCP!` in `note.txt` and put the following in `config.toml`.

```toml
prefix = "${HOSTNAME}"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`${HOSTNAME}` resolves to the current machine hostname when publishing. Generic or invalid hostnames (such as `localhost`) use a stable random alias stored locally; an explicit device name overrides it. `/hello.txt` starts at that publisher’s own virtual root: on a device named `laptop` it is exposed at `/_users/<owner>/laptop/hello.txt` (default view) or `/mnt/laptop/hello.txt` (negotiated read-only FHS view). Keep the device name and consumer prefix out of the configuration key. The `source` path points to the file beside `config.toml`, and `0400` allows reading only. Change `source` to share a different file.

In your terminal, switch to that folder and test it offline.

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

Look for `Hello, SSMCP!` in the output. `-F` selects a file for this command. Run `ssmcp config path` to find the default location, usually `~/.config/ssmcp/config.toml`. If you move the configuration, keep `note.txt` beside it or set `source` to an absolute path.

[Folders and MCP tools](docs/getting-started.md#add-files-directories-and-mcp-connections) · [Split a configuration](docs/configuration.d.md) · [Permissions](docs/filesystem.md) · [Full configuration reference](README.ai.md#configuration-reference)

### Manage mounts and resources from the CLI

Use the selected persistent config directly, without opening a text editor:

```sh
ssmcp mount list
ssmcp mount add /notes /path/to/notes --mode 0500
ssmcp mount set /notes --mode 0700
ssmcp resource list
ssmcp resource ls /notes
ssmcp mount remove /notes
```

Choose a real local path before adding. Management writes the TOML file only;
a running publisher may pick up the change through its existing reload watcher.
See [mount and resource management](docs/cli-management.md#manage-mounts-and-resources)
for host scopes, fragments, permission modes, and resource declarations.

## Read it from your AI

<a href="docs/getting-started.md#read-the-published-tree-from-an-mcp-client"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="The AI reads /_users/<owner>/laptop/hello.txt and gets the file contents. Open the MCP connection guide." width="100%" /></a>

Replace `alice` with your connection name and `mcp.example.com` with your relay domain throughout the examples. Run this in the same folder.

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. Check the server fingerprint with the relay operator before typing `yes`. Follow the sign-in prompt and leave the terminal running.
2. Add `https://mcp.example.com/mcp` as a Streamable HTTP MCP server in your AI client. Authorize access to the device.
3. Ask your AI to run `ls /_users` in the relay’s MCP `shell`. This shows which devices are visible. If yours is missing, check that the publisher is running.
4. Use the exact device name in place of `laptop`. List its mounts with `ls /_users/laptop`, then run `read /_users/<owner>/laptop/hello.txt`. Receiving `Hello, SSMCP!` confirms that the AI can read that file.

## Coordinate agents

Run `agent whoami` in the relay's root shell to get your own inbox address. Use `agent list` to find another agent on the same account and relay. Send a message with `agent send {"to":"ag-0123456789abcdef0123456789abcdef","text":"Ready"}`, replacing the example address. The recipient's next SSMCP tool result includes the message. [How identities and delivery work](SKILLS.md#coordinate-agents)

## Copy a file between devices

Keep the laptop online. Connect a second device to the same relay under the same account. Use native mounts for both the readable source file and the writable destination directory. The Android service extension’s template mounts `shared` at `/files`.

In the relay’s root MCP `shell`, list the second device’s mounts with `ls /_users/my-phone`. Substitute the actual device and mount names and choose an unused filename. Replace `ID` with the job ID from the first command.

```text
transfer /_users/<owner>/laptop/hello.txt /_users/<owner>/my-phone/files/hello.txt
transfer status ID
```

The final receipt shows the path in `transport` (`lan`, `mixed` or `relay`) and the number of bytes copied directly in `lan_bytes`.

A job ID means the relay accepted the request. Each `transfer status ID` call shows one snapshot. While the status is `preparing`, `running` or `cancelling`, wait briefly and check again.

- If the job is `paused`, [check for a scheduled retry or resume the copy](docs/file-transfer.md#resume-or-cancel-a-device-copy).
- If the status is `failed`, [check the error and fix the cause](docs/file-transfer.md#copy-between-connected-devices) before starting a new copy. A `cancelled` job ended without publishing the file.
- Even at 100%, the file may still be temporary. Only `complete` confirms that the destination verified the size and SHA-256 and published the file. If the destination is readable, check the contents with `read /_users/<owner>/my-phone/files/hello.txt`.

## Stop or restart sharing

Press `Ctrl+C` to stop sharing. For unattended publishing, run the following commands in the same folder once the foreground publisher stops.

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` saves authorization and exits without publishing. `--background` reuses saved trust and authorization without prompting. It keeps running in this terminal. For automatic startup, use the service instructions below with the same configuration, OS account and state directory.

[Run in the background](docs/getting-started.md#run-in-the-background) · [Sign in or out](docs/cli-management.md) · [Android guide](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) · [Resonance film](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)

## Explore further

Use this index to dive into SSMCP's architecture, specifications, and source code:

| Area | Guides & specifications | Key source files |
| --- | --- | --- |
| **Getting started & CLI** | [Getting started](docs/getting-started.md) · [CLI & config management](docs/cli-management.md) · [Modular `.d/` config](docs/configuration.d.md) | [src/config.rs](src/config.rs) · [src/client.rs](src/client.rs) |
| **Unified filesystem & mcpfs** | [Filesystem & permissions](docs/filesystem.md) · [Local & remote mcpfs FUSE](docs/mcpfs.md) | [src/proxy.rs](src/proxy.rs) · [src/client/mcpfs.rs](src/client/mcpfs.rs) |
| **Plugins & extensibility** | [Publisher plugins & manifest spec](docs/plugins.md) · [Server-side `wasmcp` plugins](docs/wasmcp-plugins.md) · [WIT interface](wit/wasmcp/world.wit) | [src/config/plugin.rs](src/config/plugin.rs) · [plugins/registry.json](plugins/registry.json) |
| **Transfers, routing & network** | [File transfer & resume](docs/file-transfer.md) · [Automatic relay routing](docs/routing.md) · [Network Fabric](docs/network-fabric.md) | [src/proxy/transfer.rs](src/proxy/transfer.rs) |
| **Access & multi-account** | [Sharing & access control](docs/access.md) · [Workload authorization (WAG)](docs/workload-authorization.md) | [src/tunnel/server/hosts/routing.rs](src/tunnel/server/hosts/routing.rs) |
| **AI agent reference** | [Agent & relay operator reference](README.ai.md) · [Full command & recovery manual](SKILLS.md) | [examples/modular.toml](examples/modular.toml) |

## Author recommendations

- [DMIT](https://www.dmit.io/): The maintainer’s pick for self-hosting an SSMCP relay. DMIT offers Linux VPS instances in multiple regions and network-optimized plans, so you can choose a location and route that fit your devices. Run the relay with `ssmcpd`.
- [ClouDNS](https://www.cloudns.net/managed-dns/): Managed DNS hosting for domains used by self-hosted SSMCP relays, including primary and secondary DNS options.
- [LayerFS](https://github.com/Ephemeral-AI-Lab/layerfs): A filesystem for parallel agent work. Each agent gets a writable workspace over shared history without copying the base, and can checkpoint, branch, rewind, or merge changes.
- [p2mcp](https://github.com/LIghtJUNction/p2mcp): Connects an external AI over MCP to coding harnesses such as Codex and Claude Code.
- [Awesome MCP List](https://github.com/MobinX/awesome-mcp-list): A curated directory of MCP servers organized by category.
- [wasmcp](https://github.com/wasmcp/wasmcp): Build MCP servers from WebAssembly components. `ssmcpd` natively hosts sandboxed [server-side `wasmcp` meta-tool plugins](docs/wasmcp-plugins.md) via `[[tools.wasm]]` and `--inspect-wasm`; you can also run wasmcp locally and [mount its `/mcp` endpoint](README.ai.md#configuration-reference) as a `streamable-http` resource.
- [ssmcp-win](https://github.com/LIghtJUNction/ssmcp-win): A Windows desktop client for sharing local resources through SSMCP.
- [ssmcp-worker](https://github.com/LIghtJUNction/ssmcp-worker): A self-hosted private SSMCP relay on Cloudflare Workers.
- [Android MCP](https://github.com/LIghtJUNction/android-mcp): Exposes Android phone actions as MCP tools through opt-in plugins and supports controlling authorized apps on a secondary display.


## Web Account & Passkeys

Relay web admin (`/account/admin`) supports one-click email Magic Link sign-in (with anti-prefetch confirmation via `GET /auth/email/callback` -> `POST /auth/email/consume`, Resend delivery with `.trim()` config validation, 8s timeout guard, and SHA-256 `Idempotency-Key`) alongside OAuth and Passkey bindings.
