# SSMCP

**English** · [简体中文](README.zh-CN.md) · [Download](#download-and-install) · [Configure](#share-one-read-only-file) · [AI reference](README.ai.md)

**Give your AI access to the files and tools you choose.** Check a project from your phone, copy files between devices, or use [p2mcp](https://github.com/LIghtJUNction/p2mcp) to continue a local Codex or Claude Code session.

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="A laptop sends a copy of beat.wav through a relay to a phone. Open the file transfer and resume guide." width="100%" /></a>

For example, ask your AI to copy a recording from your laptop to your phone. Connect both devices to the same relay under one account. Share a readable file on the laptop and a writable folder on the phone. The relay streams the audio while the AI tracks progress. [Transfer files](docs/file-transfer.md) · [Choose a relay](docs/routing.md) · [Share with others](docs/access.md)

## Download and install

<a href="docs/getting-started.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="Choose the Android APK, Windows desktop ZIP or Linux and macOS installer. Open the installation guide." width="100%" /></a>

| What you want to do | What to install |
| --- | --- |
| Android 9+ manager | [Download the Android APK](https://github.com/LIghtJUNction/ssmcp/releases/download/android-v0.2.5/ssmcp-android.apk), enter your relay address and sign in. No root required. |
| Android file sharing | Install the [ARM64 service extension](apps/ssmcp-android/README.md#本机服务可选) from **Local service** to share files in `shared`, `inbox` or `notes`. The app also manages an existing [Magisk module](packaging/magisk/README.md). |
| Windows desktop | [Download the x64 app](https://github.com/LIghtJUNction/ssmcp-win/releases/latest). Extract the entire ZIP and run `SSMCP.exe`. |
| Windows CLI | On x64 or ARM64, follow the [PowerShell steps](docs/getting-started.md#windows-powershell) to run `install.ps1`, then open a new terminal. |
| Linux / macOS | Run the commands below. The installer selects x86_64 or ARM64. On Arch, you can also run `paru -S ssmcp-bin`. |

```sh
curl -fsSLo install.sh https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh
sh install.sh
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

Requires Linux 5.8+ with glibc 2.35+ or macOS 12+. If new terminals cannot find `ssmcp`, add the `export` line to `~/.bashrc` or `~/.zshrc`.

The script installs the `ssmcp` client, but does not install or start background services. A relay connects your devices to the AI. You can use an existing relay address. To host a relay, deploy a [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) or use `ssmcpd` from a [release archive](https://github.com/LIghtJUNction/ssmcp/releases/latest) and follow the [server guide](README.ai.md#run-the-server).

<a name="configuration-reference"></a>

## Share one read-only file

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="The local file note.txt appears as /hello.txt with read-only mode 0400. Open an example configuration." width="100%" /></a>

Create an empty folder on your computer. Inside it, save `Hello, SSMCP!` in `note.txt` and put the following in `config.toml`.

```toml
publisher_name = "laptop"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`laptop` is the device name. The AI sees `/hello.txt`. The `source` path points to the file beside `config.toml`, and `0400` allows reading only. Change `source` to share a different file.

In your terminal, switch to that folder and test it offline.

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

Look for `Hello, SSMCP!` in the output. `-F` selects a file for this command. For everyday use, `ssmcp config path` shows where to put your default configuration, usually `~/.config/ssmcp/config.toml`.

[Folders and MCP tools](docs/getting-started.md#add-files-directories-and-mcp-connections) · [Split a configuration](docs/configuration.d.md) · [Permissions](docs/filesystem.md) · [Full configuration reference](README.ai.md#configuration-reference)

## Read it from your AI

<a href="docs/getting-started.md#read-the-published-tree-from-an-mcp-client"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="The AI reads /_hosts/laptop/hello.txt and gets the file contents. Open the MCP connection guide." width="100%" /></a>

Replace `alice` with your connection name and both instances of `mcp.example.com` with your relay domain. Run this in the same folder.

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. Check the server fingerprint with the relay operator before typing `yes`. Follow the sign-in prompt and leave the terminal running.
2. Add `https://mcp.example.com/mcp` as a Streamable HTTP MCP server in your AI client. Authorize access to the device.
3. Ask your AI to “use SSMCP to read /hello.txt on laptop.” Look for `Hello, SSMCP!` in the reply.

Press `Ctrl+C` to stop sharing. If the device is missing, check that the publisher is still running and ask the AI to list devices with `ls /_hosts`.

To prepare an unattended publisher, stop the foreground publisher first, then run these commands in the same folder:

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` saves authorization and exits without publishing. `--background` reuses saved trust and authorization without prompting; it keeps running in this terminal. For automatic startup, use the service instructions below with the same configuration, OS account and state directory.

[Run in the background](docs/getting-started.md#run-in-the-background) · [Sign in or out](docs/cli-management.md) · [Android guide](apps/ssmcp-android/README.md) · [Research paper](paper/README.md) · [Resonance film](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)
