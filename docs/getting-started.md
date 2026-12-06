# Getting started

[简体中文](getting-started.zh-CN.md) · [README and configuration reference](../README.md)

SSMCP publishes resources from your computer through an HTTPS receiver. Install the client on the computer that owns the files and MCP servers, then authorize a connection to your receiver. This guide publishes a text file, a directory, and an empty Meta directory without another local server.

## Install the client

The [release page](https://github.com/LIghtJUNction/ssmcp/releases/latest) provides these native packages:

| System | Architectures | Installer |
| --- | --- | --- |
| Linux with glibc 2.35 or newer | x86_64, ARM64 | `install.sh` |
| macOS | Intel, Apple Silicon | `install.sh` |
| Windows | x64, ARM64 | `install.ps1` |

The installers install **`ssmcp` only**. They verify the archive against the release's `SHA256SUMS` and run the downloaded client's `--version` before installation. They do not install `ssmcpd`, create background services, or install programs used by your mounts. Release archives contain both executables.

### Linux and macOS

```sh
curl --proto '=https' --tlsv1.2 -fsSLo install.sh \
  https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh
sh install.sh --version latest
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

The default directory is `~/.local/bin`. Add the `export PATH` line to your shell's startup file, such as `~/.zshrc` or `~/.bashrc`, for new terminals. The installer selects Apple Silicon even when run from a Rosetta shell.

To select a specific release or installation directory:

```sh
sh install.sh --version v0.12.17 --dir "$HOME/.local/bin"
```

For a matching version of the installer itself, replace `releases/latest/download/install.sh` in its URL with `releases/download/v0.12.17/install.sh`.

### Windows PowerShell

Use PowerShell 7, or Windows PowerShell with .NET Framework 4.7.2 or newer.

```powershell
$ssmcpInstaller = Join-Path $env:TEMP 'ssmcp-install.ps1'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpInstaller -Uri `
    'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File $ssmcpInstaller -Version latest
$ssmcpExe = Join-Path $env:LOCALAPPDATA 'ssmcp\bin\ssmcp.exe'
& $ssmcpExe --version
```

The installer adds `%LOCALAPPDATA%\ssmcp\bin` to your user `PATH`. Open a new terminal to call `ssmcp` by name. The example uses its full path because a child installer cannot update the parent terminal's environment. `-ExecutionPolicy Bypass` applies only to that PowerShell process. If Windows PowerShell lacks the required .NET version, invoke the installer with `pwsh.exe` instead.

Use `-Version v0.12.17` for a specific release and `-InstallDir 'C:\Tools\ssmcp'` for another directory. Update `$ssmcpExe` to match a custom directory. `-NoModifyPath` leaves `PATH` unchanged. To pin the installer too, use `releases/download/v0.12.17/install.ps1` in its URL.

Arch users can choose the AUR source package `ssmcp` or binary package `ssmcp-bin`. Android has a separate [Magisk guide](../packaging/magisk/README.md). From a source checkout, `cargo install --path . --locked` installs both Rust executables; it does not install service units.

### Build from source

Install [Rust through rustup](https://www.rust-lang.org/tools/install). The checkout pins Rust 1.100.0. Linux needs a C compiler and libc development files; macOS needs Xcode Command Line Tools (`xcode-select --install`); Windows needs the MSVC C++ build tools and Windows SDK. Rustup selects the repository's toolchain when you run Cargo.

```sh
git clone https://github.com/LIghtJUNction/ssmcp.git
cd ssmcp
cargo install --path . --locked
```

Cargo installs both executables into its bin directory (`~/.cargo/bin`, or `%USERPROFILE%\.cargo\bin`). Add that directory to `PATH` if rustup has not already done so. Service units are installed separately.

On Windows, select the Cargo-installed client before continuing:

```powershell
$ssmcpExe = Join-Path $env:USERPROFILE '.cargo\bin\ssmcp.exe'
& $ssmcpExe --version
```

This is Cargo's default installation path. If you customized the installation root, use the executable path printed by Cargo.

## Publish a local demo

The [example configuration](../examples/quickstart.toml) accompanies this source revision. The commands below download its current `main` version. Its relative file and directory mounts are also supported by release `0.12.17`. For an exact source revision, replace `main` in the download URL with that commit ID.

Choose the block for your system. Each creates a separate demo directory, leaving your usual configuration in place.

### Linux and macOS

```sh
ssmcp_demo_dir="$HOME/ssmcp-demo-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$ssmcp_demo_dir/demo-shared"
curl --proto '=https' --tlsv1.2 -fsSLo "$ssmcp_demo_dir/config.toml" \
  https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/examples/quickstart.toml
printf 'Hello from SSMCP\n' > "$ssmcp_demo_dir/demo-hello.txt"
printf 'A shared note\n' > "$ssmcp_demo_dir/demo-shared/note.txt"
ssmcp -F "$ssmcp_demo_dir/config.toml" your-name@mcp.example.com
```

### Windows PowerShell

```powershell
$ssmcpDemoDir = Join-Path $env:USERPROFILE ('ssmcp-demo-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
$ssmcpSharedDir = Join-Path $ssmcpDemoDir 'demo-shared'
[IO.Directory]::CreateDirectory($ssmcpSharedDir) | Out-Null
$ssmcpDemoConfig = Join-Path $ssmcpDemoDir 'config.toml'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpDemoConfig -Uri `
    'https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/examples/quickstart.toml'
$ssmcpUtf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $ssmcpDemoDir 'demo-hello.txt'), "Hello from SSMCP`n", $ssmcpUtf8)
[IO.File]::WriteAllText((Join-Path $ssmcpSharedDir 'note.txt'), "A shared note`n", $ssmcpUtf8)
if (-not (Get-Variable ssmcpExe -ErrorAction SilentlyContinue)) {
    $ssmcpExe = (Get-Command ssmcp -CommandType Application -ErrorAction Stop).Source
}
& $ssmcpExe -F $ssmcpDemoConfig your-name@mcp.example.com
```

`UTF8Encoding($false)` writes UTF-8 without a byte-order mark in both Windows PowerShell and PowerShell 7.

The demo keeps the `$ssmcpExe` selected during installation. In a new terminal it uses `PATH`; to choose a particular installation, set `$ssmcpExe` to that executable's full path before running the block.

Replace `your-name@mcp.example.com` with your connection name and receiver. On the first connection, verify and accept the displayed [server public-key fingerprint](../README.md#server-identity), then approve publishing in the browser and leave the publisher running. The example mounts two read-only resources and an empty Meta directory:

| Mount | Local source | Purpose |
| --- | --- | --- |
| `/demo/hello.txt` | `demo-hello.txt` | Read one text file |
| `/demo/shared` | `demo-shared` | Browse a directory and read its files |
| `/empty` | `meta` | Browse an empty directory |

Relative paths resolve from `config.toml`, so the demo works from any terminal directory. The `/demo` parent is created automatically.

## Read the demo from an MCP client

Add `https://mcp.example.com/mcp` as a Streamable HTTP MCP server and authorize the same account used by the publisher. Its Meta MCP exposes a tool named `shell`; pass each command below as its `command` argument.

| Command | Expected result |
| --- | --- |
| `ls` | The root contains `demo` and `empty` |
| `read /demo/hello.txt` | `Hello from SSMCP` |
| `ls /demo/shared` | Contains `note.txt` |
| `read /demo/shared/note.txt` | `A shared note` |
| `ls /empty` | An empty directory |

For example, call `shell` with `{"command":"read /demo/hello.txt"}`. These are Meta MCP commands; they are not commands to paste into your operating system's terminal. Keep the publisher online while using its mounts.

## Add your own resources

Use the [configuration reference](../README.md) for HTTP MCP, stdio MCP, CLI, skill, and file mounts. Merge entries into existing TOML tables instead of adding a second `[mounts]` table. A local HTTP MCP server must already be running; SSMCP starts stdio servers when a client initializes them.

Programs run on the publishing computer. Imported Linux commands and paths need their Windows equivalents. In an existing Node MCP definition on Windows, use `command = "npx.cmd"` and retain that server's argument list. Rust can omit `.exe` when finding a program, but [other extensions must be explicit](https://doc.rust-lang.org/std/process/struct.Command.html#method.new).

To run a PowerShell script, use `powershell.exe` or `pwsh.exe` as `command`, with `-NoProfile`, `-File`, and its path as separate `args`. Background jobs do not load your interactive shell profile; use absolute program paths for user-managed Node or Python installations.

In TOML, write Windows paths with forward slashes, such as `"C:/Users/Alice/Documents"`, or literal single quotes, such as `'C:\Users\Alice\Documents'`. Keep the executable in `command` and its arguments in `args`.

Publishing uses the receiver's OAuth service. `bearer_token_env_var` and `bearer_token_file` configure credentials for a local upstream MCP server. The receiver's `SSMCP_TOKEN_KEY` stays on the server. The old `ssmcpd token` and `token-publisher` commands are no longer supported; see the [receiver deployment guide](commercial.md).

## Configuration and environment

| Location | Linux / macOS | Windows |
| --- | --- | --- |
| Default configuration | `$HOME/.config/ssmcp/config.toml` | `%USERPROFILE%\.config\ssmcp\config.toml` |
| Resource environment | `ssmcp.env` beside the selected configuration | Same |
| Saved OAuth authorization | `$HOME/.local/state/ssmcp/oauth` | `%USERPROFILE%\AppData\Local\ssmcp\oauth` |
| Trusted server identities | `$HOME/.local/state/ssmcp/known_servers.json` | `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json` |
| Home used for `~/` | `HOME` | `USERPROFILE` |

The Windows local-resource `~/` fix is in the current source. With release 0.12.17, use an absolute file or skill path in native PowerShell. The relative-path demo above works with that release.

`-F FILE` selects a configuration explicitly. A nonempty `XDG_CONFIG_HOME` changes the default to `ssmcp/config.toml` below that directory. An absolute `XDG_STATE_HOME` places authorization in `ssmcp/oauth` and server trust in `ssmcp/known_servers.json` below it. Windows configuration is under `.config`; the default authorization state is under `AppData\Local`.

Write one `NAME=value` assignment per line in `ssmcp.env`. Use `${NAME}` or `${NAME:-default}` in supported TOML settings. Process environment values take precedence. On Unix, use `chmod 600` for files containing secrets; on Windows, limit access to the publishing account through file permissions.

Saving the publisher TOML reloads mounts in foreground and user-managed background processes. Restart after changing the destination, port, CA, imported files, or `ssmcp.env`. Linux system services using protected systemd credentials also need a restart after configuration edits.

### Configuration commands on Linux

`ssmcp config read` returns the user configuration as a JSON string, or `null` if it does not exist. `ssmcp config save < update.json` reads an object with `original` and `contents`: use the value returned by `read` as `original`, and the new TOML text as `contents`. The save fails if the file has changed since it was read. Append `--system` to select `/etc/ssmcp/config.toml`; these commands otherwise use the default user configuration path.

For a configuration that does not yet exist, `update.json` can contain:

```json
{
  "original": null,
  "contents": "[mounts]\n"
}
```

`config save`, `config mount`, and `config resource` each read one JSON request from stdin. Compact and formatted multiline JSON are accepted. If the writer keeps stdin open, finish the last JSON line with a newline and flush it; SSMCP processes the complete request without waiting for EOF. When input reaches EOF, the final newline is optional.

The request limit is 14 MiB + 1 KiB across all lines, including JSON escaping and whitespace; the saved TOML file is limited to 1 MiB. Malformed JSON, an incomplete request at EOF, or an oversized request produces a diagnostic on stderr and exit code `1`. A successful save returns `0` without writing to stdout. Other CLI output and exit codes are described in [command-line behavior](../README.md#command-line-behavior).

## Run in the background

Establish server trust and complete foreground authorization under the same OS account, configuration, and state directory that the job will use. Stop that foreground publisher before starting the job. `--background` requires trusted server identities and reuses saved authorization without interactive confirmation or login; it does not detach the process. The OS service manager keeps it running.

### Linux

Use the [systemd instructions](../README.md#background-publishing). The AUR packages include the units. A client installed by `install.sh` alone does not provide them. `ssmcp config`, systemd integration, and the Omarchy widget are Linux-specific.

### macOS: LaunchAgent

Create `~/Library/LaunchAgents` and `~/Library/Logs`. Save the following as `~/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist`, replacing every example path and destination with your actual values. Use absolute paths; the plist does not expand `~` or shell variables.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.lightjunction.ssmcp</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/Alice/.local/bin/ssmcp</string>
    <string>-F</string>
    <string>/Users/Alice/.config/ssmcp/config.toml</string>
    <string>--background</string>
    <string>your-name@mcp.example.com</string>
  </array>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>/Users/Alice/Library/Logs/ssmcp.log</string>
  <key>StandardErrorPath</key><string>/Users/Alice/Library/Logs/ssmcp-error.log</string>
</dict>
</plist>
```

```sh
plutil -lint "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"
launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"
launchctl print "gui/$(id -u)/io.github.lightjunction.ssmcp"
```

Stop the current job with `launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"`. Remove this plist to stop loading it at future logins. A user LaunchAgent runs while that user is logged in; it is not a system daemon. See [Apple's launchd guide](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html).

If foreground authorization used a custom `XDG_STATE_HOME`, set the same value in the plist's `EnvironmentVariables`. Use absolute paths for mounted executables rather than relying on shell startup files.

### Windows: Task Scheduler

Open **Task Scheduler → Create Task** and configure:

| Field | Value |
| --- | --- |
| Name | `SSMCP` |
| Account | The account that completed foreground authorization; run only when that user is logged on |
| Trigger | At logon, for that user |
| Action: program | Full path to the installed `ssmcp.exe` |
| Action: arguments | `-F "C:\Users\Alice\.config\ssmcp\config.toml" --background your-name@mcp.example.com` |
| Action: start in | The actual configuration directory, without quotes |
| Settings | Disable the maximum running-time limit; do not start another instance while one is running |
| Restart on failure | Every 1 minute, up to 3 times, so a brief network delay at logon can recover |

Replace the example account, paths, and destination. Under **Conditions**, allow battery operation if you need it. Save the task, select **Run**, and check that its status is **Running**. Use **Disable**, then **End**, to stop it and prevent future starts. For connection errors, stop the task and run its exact command in a terminal to read the output.

Task Scheduler [runs an action from `System32` when no working directory is supplied](https://learn.microsoft.com/en-us/powershell/module/scheduledtasks/new-scheduledtaskaction), and its [default execution limit is three days](https://learn.microsoft.com/en-us/powershell/module/scheduledtasks/new-scheduledtasksettingsset). Use the explicit paths and settings above. A custom authorization-state environment must also be available to the scheduled process.

## Upgrade and verify

Stop the background job, rerun the installer, check `ssmcp --version`, and start the job again. Use a version argument to select a particular release. Installation replaces the executable and preserves configuration and saved authorization. Stop a running Windows client before replacing its executable.

If a command is missing, check the installation directory and `PATH`. If a mount fails, run its upstream program on that computer and check the configured path, extension, and arguments. If background authorization is missing, complete foreground authorization with the same user and state directory.

Repeat the demo reads after installation or an upgrade. For source validation, see [Development](../README.md#development) and the [native build workflow](../.github/workflows/release.yml). Native build, unit-test, and loopback protocol results describe those checks; they do not verify real browser OAuth or login/logout behavior of background jobs. Test those interactions on the machine where you will use them.
