# SSMCP

<img src="website/ssmcp-logo.svg" alt="SSMCP product logo" width="88" height="88">

<!-- readmeter:views -->
![README](https://github.com/LIghtJUNction/gh-readmeter/releases/download/portfolio-readmeters/repo-1459020791.gif)![README views (estimated)](https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/portfolio-readmeters/repo-1459020791.gif.svg?label=README+views+%28estimate%29&style=flat-square&labelColor=24292f&color=087f70&displayAssetName=false)
<!-- /readmeter:views -->

**English** · [简体中文](README.zh-CN.md) · [CLI install](#install-the-cli) · [Download](#download-and-install) · [Setup](#set-up-your-first-relay) · [AI reference](README.ai.md) · [Reproduce](#reproduce-the-experiments)

**SSMCP (Secure Sharing MCP) is a self-hostable Model Context Protocol (MCP) gateway and CLI.** Connect an AI client to selected files, commands and local MCP services across devices. [Quickstart](https://ssmcp.lmm.best/guide/en)

*SSMCP Shares Mounted Capabilities with Permission.*

Check a project from your phone, copy files between devices, or use [p2mcp](https://github.com/LIghtJUNction/p2mcp) to continue a local Codex or Claude Code session.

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

## Set up your first relay

**Recommended after installation** — run the wizard in an interactive terminal.

```sh
ssmcp setup
```

1. Press Enter for English or choose 简体中文. Enter your relay domain and connection name, or replace the example in `alice@relay.example.com`. You can also use a saved alias, `alice@relay.example.com:8443` or an HTTPS URL ending in `/mcp`.
2. Confirm the device name. On Linux and Android, choose a shell such as `bash` and a free path such as `/bash`, or press Enter to skip. **A shell can run arbitrary commands as the publisher and reach files outside mounted folders.** New shells get execute-only mode `0100` on the selected relay. Active publishers may reload the change immediately.
3. Choose your login method and review the mounts. Select **1** to sign in, save and publish in this terminal, or **2** to save without starting another publisher. Verify the TLS fingerprint with the operator before typing `yes`. Confirm the device code on a signed-in device or authorize in your browser. Keep the publishing terminal open. Ctrl-C stops publishing.
4. Copy the printed **MCP Server URL**. In [ChatGPT Plugins](https://developers.openai.com/plugins/deploy/connect-chatgpt), choose **+ → Add custom MCP server**, enter a name and description, paste the URL, select OAuth and review permissions. Create and install the plugin, then select it with `@` in a new chat. Your workspace must permit custom servers and the HTTPS endpoint must be reachable. For other agents choose **Streamable HTTP** and authorize separately. Keep publisher credentials private.
5. Ask the agent to run `ls /_hosts` with its MCP `shell` tool. For a device named `laptop` with Bash at `/bash`, try `exec /_hosts/laptop/bash -- echo SSMCP_OK`. The wizard prints commands for your configuration, including Codex CLI and how to reconnect.

Run `ssmcp setup` again to reuse valid credentials, device names and existing shells. It preserves other relays and configuration fragments, skips unchanged writes and never installs a service. The first relay becomes the background target if none exists. Use `ssmcp -F ./work.toml setup` for a separate file or `ssmcp --interactive --lang zh-CN` for Chinese.

Windows supports PowerShell and cmd in owner-only foreground sessions on compatible relays. Use the printed launch command to opt in again. macOS can publish files and MCP services. Native executable mounts require Linux or Android. [Manual setup](#share-one-read-only-file) · [Background publishing](docs/getting-started.md#run-in-the-background)

### Update without stopping the running connection

From v0.29.2 on native Linux, macOS and Windows:

```sh
ssmcp update --check
ssmcp update
ssmcpd update
```

The updater verifies the release, replaces only the selected executable, and retains one previous version. Use `ssmcp update --rollback` or `ssmcpd update --rollback` to restore it. Running processes keep their existing image; restart them separately to activate the new one. On Arch, use the package manager for its installations. On Android, use the module manager. [Update details](docs/cli-management.md#native-updates)

## One chat, your authorized devices

[Watch the SSMCP introduction on Douyin (Chinese)](https://www.douyin.com/video/7720101235069006521)

## What makes SSMCP different

**Both devices say OK. Which one answered?** Two stations expose `status`. Both can reply `OK`. The operator wants station two, published as `lab`. Here is what the agent sends through the relay’s MCP `shell`.

```text
read /_hosts/lab/snapshot.txt
read /_hosts/lab/station/reading
exec /_hosts/lab/station/status {}
```

The first line reads a saved file, the second gets a live reading, and the third runs a check. **The standout design choice is that the path names both the device and the resource.** Each station keeps its own tool names. An operator can check the request against the work order, then compare the station label in the reply.

**The gateway keeps the interface small by exposing resources as mounts.** A single mount entry can share a read-only snapshot. You can put an existing file to work without writing an MCP server for it. Data collection and decisions stay at the station. An agent uses one MCP endpoint, and an existing Linux script can read the same file through a local [mcpfs](docs/mcpfs.md) directory. [Device routing](src/tunnel/server/hosts/routing.rs) · [Permission checks](src/proxy/filesystem.rs) · [Reproduce the experiments](#reproduce-the-experiments)

[![Featured on Origin Tech](https://origintech.live/badge.svg)](https://origintech.live/products/ssmcp)

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="A laptop sends a copy of beat.wav through a relay to a phone. Open the file transfer and resume guide." width="100%" /></a>

Ask your AI to [copy a file between devices](#copy-a-file-between-devices) and check the result. The relay authorizes the copy. Devices on the same private IPv4 subnet try an authenticated LAN connection first. If it fails, the relay carries the remaining bytes. [Automatic relay selection in the CLI](docs/routing.md) · [Share with others](docs/access.md)

## Download and install

<a href="docs/getting-started.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="Choose the Android APK, Windows desktop ZIP or Linux and macOS installer. Open the installation guide." width="100%" /></a>

| What you want to do | What to install |
| --- | --- |
| Android 9+ manager | [Download the 0.2.12 APK](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.30.0/ssmcp-android.apk). Choose a setup mode before signing in. |
| Android setup | Install the [CLI extension](apps/ssmcp-android/README.md#本机服务) without root, or grant root and verify the installed [Magisk or KernelSU module](packaging/magisk/README.md) before signing in. |
| Windows desktop | [Download the x64 app](https://github.com/LIghtJUNction/ssmcp-win/releases/latest). Extract the entire ZIP and run `SSMCP.exe`. |
| Windows CLI | On x64 or ARM64, follow the [PowerShell steps](docs/getting-started.md#windows-powershell) to run `install.ps1`. |
| Linux / macOS | Use the CLI install block above. The installer selects x86_64 or ARM64. On Arch, you can also run `paru -S ssmcp-bin`. |

Run the [CLI install block](#install-the-cli) above.

Requires Linux 5.8+ with glibc 2.35+ or macOS 12+. If new terminals cannot find `ssmcp`, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` or `~/.zshrc`.

The script installs the `ssmcp` client, but does not install or start background services. A relay connects your devices to the AI. You can use an existing relay address. To host a relay, deploy a [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) or use `ssmcpd` from a [release archive](https://github.com/LIghtJUNction/ssmcp/releases/latest) and follow the [server guide](README.ai.md#run-the-server).

<a name="configuration-reference"></a>

## Share one read-only file

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="The local file note.txt appears as /hello.txt with read-only mode 0400. Open a separate example with multiple mounts." width="100%" /></a>

Create an empty folder on your computer. Inside it, save `Hello, SSMCP!` in `note.txt` and put the following in `config.toml`.

```toml
publisher_name = "laptop"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`laptop` is the device name. `/hello.txt` is the path on that device. The `source` path points to the file beside `config.toml`, and `0400` allows reading only. Change `source` to share a different file.

In your terminal, switch to that folder and test it offline.

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

Look for `Hello, SSMCP!` in the output. `-F` selects a file for this command. Run `ssmcp config path` to find the default location, usually `~/.config/ssmcp/config.toml`. If you move the configuration, keep `note.txt` beside it or set `source` to an absolute path.

[Folders and MCP tools](docs/getting-started.md#add-files-directories-and-mcp-connections) · [Split a configuration](docs/configuration.d.md) · [Permissions](docs/filesystem.md) · [Full configuration reference](README.ai.md#configuration-reference)

## Read it from your AI

<a href="docs/getting-started.md#read-the-published-tree-from-an-mcp-client"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="The AI reads /_hosts/laptop/hello.txt and gets the file contents. Open the MCP connection guide." width="100%" /></a>

Replace `alice` with your connection name and `mcp.example.com` with your relay domain throughout the examples. Run this in the same folder.

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. Check the server fingerprint with the relay operator before typing `yes`. Follow the sign-in prompt and leave the terminal running.
2. Add `https://mcp.example.com/mcp` as a Streamable HTTP MCP server in your AI client. Authorize access to the device.
3. Ask your AI to run `ls /_hosts` in the relay’s MCP `shell`. This shows which devices are visible. If yours is missing, check that the publisher is running.
4. Use the exact device name in place of `laptop`. List its mounts with `ls /_hosts/laptop`, then run `read /_hosts/laptop/hello.txt`. Receiving `Hello, SSMCP!` confirms that the AI can read that file.

## Coordinate agents

Run `agent whoami` in the relay's root shell to get your own inbox address. Use `agent list` to find another agent on the same account and relay. Send a message with `agent send {"to":"ag-0123456789abcdef0123456789abcdef","text":"Ready"}`, replacing the example address. The recipient's next SSMCP tool result includes the message. [How identities and delivery work](SKILLS.md#coordinate-agents)

## Copy a file between devices

Keep the laptop online. Connect a second device to the same relay under the same account. Use native mounts for both the readable source file and the writable destination directory. The Android service extension’s template mounts `shared` at `/files`.

In the relay’s root MCP `shell`, list the second device’s mounts with `ls /_hosts/my-phone`. Substitute the actual device and mount names and choose an unused filename. Replace `ID` with the job ID from the first command.

```text
transfer /_hosts/laptop/hello.txt /_hosts/my-phone/files/hello.txt
transfer status ID
```

The final receipt shows the path in `transport` (`lan`, `mixed` or `relay`) and the number of bytes copied directly in `lan_bytes`.

A job ID means the relay accepted the request. Each `transfer status ID` call shows one snapshot. While the status is `preparing`, `running` or `cancelling`, wait briefly and check again.

- If the job is `paused`, [check for a scheduled retry or resume the copy](docs/file-transfer.md#resume-or-cancel-a-device-copy).
- If the status is `failed`, [check the error and fix the cause](docs/file-transfer.md#copy-between-connected-devices) before starting a new copy. A `cancelled` job ended without publishing the file.
- Even at 100%, the file may still be temporary. Only `complete` confirms that the destination verified the size and SHA-256 and published the file. If the destination is readable, check the contents with `read /_hosts/my-phone/files/hello.txt`.

## Stop or restart sharing

Press `Ctrl+C` to stop sharing. For unattended publishing, run the following commands in the same folder once the foreground publisher stops.

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` saves authorization and exits without publishing. `--background` reuses saved trust and authorization without prompting. It keeps running in this terminal. For automatic startup, use the service instructions below with the same configuration, OS account and state directory.

[Run in the background](docs/getting-started.md#run-in-the-background) · [Sign in or out](docs/cli-management.md) · [Android guide](apps/ssmcp-android/README.md) · [Research paper v1.1 + 2026-12-21 reproduction supplement](paper/README.md) · [PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1/ssmcp-paper.pdf) · [Resonance film](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)

## Reproduce the experiments

**Try the same append twice, changing just one digit in the mount configuration.** A useful permission check needs both outcomes. The file should stay intact when the write is denied and grow by exactly the expected amount when it is allowed.

| Question | Test | What to verify |
| --- | --- | --- |
| Does the read-only mount work? | Read and append to a writable four-byte file through `0400`, then `0600` | Both reads work. The first append is denied and the file stays at four bytes. The second adds four bytes, bringing the total to eight. [Write check](src/proxy/shell.rs) |
| Which station answered? | Switch between two local fixtures with identical paths for a file, a resource and a tool | All 180 [E7 replies](paper/mounts.json) matched the configured station. In a separate control, pairing a file from A with a service from B gave three successful replies from A, B and B. |
| Can identical files lead to different decisions? | Check an ID alone, then check the ID, finding and entry count together | All 15 pairs in [E6](paper/identity.json) ended with identical files. The ID-only rule falsely confirmed six cases. The stricter rule referred those six for review. |

The mount restricts this access path. Check the privileges of other exposed programs separately. The fixture supplies station labels, and the caller makes handover decisions. The [paper](paper/ssmcp-paper.md) documents 14 safety constraints. It classifies ten as implemented, three as partial and one as proposed. [Verification record](paper/review.md)

**Step 1. Rebuild the published tables.** From the root of the [source tree with the runner](https://github.com/LIghtJUNction/ssmcp/tree/e872c6da8678ae509d7c54a9afed4237cd96ad56), use Python 3.11 or later. Only the standard library is needed. The check runs offline without a login or an SSMCP installation.

```sh
python3 paper/reproduce.py
```

The first line prints the output directory. A new independent batch is committed under `paper/reproductions/2026-12-21/`. Validate its 357 records with `python3 paper/check_reproduction_batch.py paper/reproductions/2026-12-21`. All nine CSVs under `archive/` should match the [paper-v1.1 release data](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1) byte for byte. The runner also verifies archived E0–E3 inputs. Follow the [version-specific steps](paper/README.md#复现历史批次) to rebuild those environments.

**Step 2. Collect fresh observations.** On Linux x86_64 with `/usr/bin/python3`, run this in the same project root. The commands verify the archive and extract only the [v0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2) client. The runner checks the executable digest. Your installed version stays in place.

```sh
(
  set -eu
  bin_dir=$(mktemp -d)
  trap 'rm -f -- "$bin_dir/cli.tar.gz" "$bin_dir/ssmcp" && rmdir -- "$bin_dir"' EXIT
  url=https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2
  curl -fLsS "$url/ssmcp-x86_64-unknown-linux-gnu.tar.gz" -o "$bin_dir/cli.tar.gz"
  echo "3db26ce63f91cdcaefe8ff082c70237213794b6c0a29978ff9070226e6f89a10  $bin_dir/cli.tar.gz" | sha256sum -c -
  tar -xzf "$bin_dir/cli.tar.gz" -C "$bin_dir" ssmcp
  python3 paper/reproduce.py --ssmcp "$bin_dir/ssmcp" --batches 5
)
```

E4, E5 and E6 run 72, 60 and 45 trials. Their seven tables under `measured/` should match the release. E7 runs five batches of 180 operations, each with its own warm-up. Inspect the local timings in `medians.csv` and the separate permission and station controls in `controls.json`. Timings include process startup and exclude relay traffic.

[Start from an empty directory](paper/README.md#从空目录复现实验) · [Online readback](paper/README.md#在线读回两个版本) · [Hosted instance](https://ssmcp.lmm.best/) · [MCP endpoint](https://ssmcp.lmm.best/mcp)

## Author recommendations

- [LayerFS](https://github.com/Ephemeral-AI-Lab/layerfs): A filesystem for parallel agent work. Each agent gets a writable workspace over shared history without copying the base, and can checkpoint, branch, rewind, or merge changes.
- [p2mcp](https://github.com/LIghtJUNction/p2mcp): Connects an external AI over MCP to coding harnesses such as Codex and Claude Code.
- [Awesome MCP List](https://github.com/MobinX/awesome-mcp-list): A curated directory of MCP servers organized by category.
- [wasmcp](https://github.com/wasmcp/wasmcp): Build MCP servers from WebAssembly components. To share their tools through SSMCP, run wasmcp locally and [mount its `/mcp` endpoint](README.ai.md#configuration-reference) as a `streamable-http` resource.
- [ssmcp-win](https://github.com/LIghtJUNction/ssmcp-win): A Windows desktop client for sharing local resources through SSMCP.
- [ssmcp-worker](https://github.com/LIghtJUNction/ssmcp-worker): A self-hosted private SSMCP relay on Cloudflare Workers.
- [Android MCP](https://github.com/LIghtJUNction/android-mcp): Exposes Android phone actions as MCP tools through opt-in plugins and supports controlling authorized apps on a secondary display.
