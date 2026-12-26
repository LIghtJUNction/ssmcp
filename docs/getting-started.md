# Getting started

[简体中文](getting-started.zh-CN.md) · [Quick start](../README.md) · [Configuration reference](../README.ai.md#configuration-reference)

**SSMCP (Secure Sharing MCP)**: *SSMCP Shares Mounted Capabilities with Permission.*

SSMCP organizes local sources as one tree of files, directories, and permission bits. Inspect it locally first, then log in to a receiver and publish the same paths. The online endpoint has one shell tool; Linux can also mount the local or remote tree through FUSE. This guide uses the matching client and receiver version.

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
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
```

The client installs in `~/.local/bin` without sudo. The installer does not edit shell startup files. If that directory is not on your PATH, run `~/.local/bin/ssmcp` directly or add the directory to PATH. The installer selects Apple Silicon even when run from a Rosetta shell.

An older copy in `~/.local/opt/ssmcp/bin` is left untouched. If it comes first on PATH, the installer points you to the new executable; adjust your PATH when you are ready to switch.

For a specific release or installation directory, pass options to the same script:

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh -s -- --version v0.20.0 --dir "$HOME/.local/bin"
```

For a matching version of the installer itself, replace `releases/latest/download/install.sh` in its URL with `releases/download/v0.20.0/install.sh`.

### Windows PowerShell

Use PowerShell 7, or Windows PowerShell with .NET Framework 4.7.2 or newer.

```powershell
$f = "$env:TEMP\ssmcp-$([guid]::NewGuid()).ps1"; try { irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1' -OutFile $f -ErrorAction Stop; & $f } finally { Remove-Item -LiteralPath $f -ErrorAction SilentlyContinue }
```

Run this in your current PowerShell as a regular user. The script installs only the CLI in %LOCALAPPDATA%\ssmcp\bin and makes it available in this session and new terminals. PowerShell still enforces your organization’s script policy; if blocked, ask your administrator about an approved installer.

Use `-Version v0.20.0` for a specific release and `-InstallDir 'C:\Tools\ssmcp'` for another directory. `-NoModifyPath` leaves `PATH` unchanged. To pin the installer too, use `releases/download/v0.20.0/install.ps1` in its URL.

Arch users can choose the AUR source package `ssmcp` or binary package `ssmcp-bin`. On Android, start with the [manager guide](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md): ordinary mode installs its CLI service extension, not a Termux command; root mode authorizes an already installed [Magisk or KernelSU module](../packaging/magisk/README.md). From a source checkout, `cargo install --path . --locked` installs both Rust executables but not service units.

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


## Try the file tree locally

For a minimal files-only configuration that preserves your existing setup, see [Files first](file-first.md).

The [example configuration](../examples/quickstart.toml) uses the 0.20.0 `source` and `mode` syntax. The following commands create a separate demo directory and download the matching release example. When working from this checkout, you can copy its `examples/quickstart.toml` instead.

### Linux and macOS

```sh
ssmcp_demo_dir="$HOME/ssmcp-demo-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$ssmcp_demo_dir/demo-shared"
curl --proto '=https' --tlsv1.2 -fsSLo "$ssmcp_demo_dir/config.toml" \
  https://raw.githubusercontent.com/LIghtJUNction/ssmcp/v0.20.0/examples/quickstart.toml
printf 'Hello from SSMCP\n' > "$ssmcp_demo_dir/demo-hello.txt"
printf 'A shared note\n' > "$ssmcp_demo_dir/demo-shared/note.txt"
ssmcp -F "$ssmcp_demo_dir/config.toml" shell 'ls /'
ssmcp -F "$ssmcp_demo_dir/config.toml" shell 'read /demo/hello.txt'
```

### Windows PowerShell

```powershell
$ssmcpDemoDir = Join-Path $env:USERPROFILE ('ssmcp-demo-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
$ssmcpSharedDir = Join-Path $ssmcpDemoDir 'demo-shared'
[IO.Directory]::CreateDirectory($ssmcpSharedDir) | Out-Null
$ssmcpDemoConfig = Join-Path $ssmcpDemoDir 'config.toml'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpDemoConfig -Uri `
    'https://raw.githubusercontent.com/LIghtJUNction/ssmcp/v0.20.0/examples/quickstart.toml'
$ssmcpUtf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $ssmcpDemoDir 'demo-hello.txt'), "Hello from SSMCP`n", $ssmcpUtf8)
[IO.File]::WriteAllText((Join-Path $ssmcpSharedDir 'note.txt'), "A shared note`n", $ssmcpUtf8)
if (-not (Get-Variable ssmcpExe -ErrorAction SilentlyContinue)) {
    $ssmcpExe = (Get-Command ssmcp -CommandType Application -ErrorAction Stop).Source
}
& $ssmcpExe -F $ssmcpDemoConfig shell 'ls /'
& $ssmcpExe -F $ssmcpDemoConfig shell 'read /demo/hello.txt'
```

`UTF8Encoding($false)` writes UTF-8 without a byte-order mark in Windows PowerShell and PowerShell 7. The example retains the executable chosen during installation; in a new terminal it finds `ssmcp` on `PATH`.

The local `shell` command runs an operation, [a chain or a script](filesystem.md) and exits. It does not log in, start a publishing connection, or require a receiver. When an operation supplies structured data, the CLI prints that JSON object directly; otherwise it prints the original result.

| Path | Source | Operation |
| --- | --- | --- |
| `/demo/hello.txt` | `demo-hello.txt` | Read one file |
| `/demo/shared` | `demo-shared` | List a directory and access its files |
| `/empty` | No source | List an empty virtual directory |

Relative sources resolve beside `config.toml`; `/demo` is an implicit parent directory. Local sources are detected as files or directories. `mode` limits the permissions of the specified node. Directory permissions do not recursively change child-file permissions: directory `w+x` controls creation and atomic replacement, while a child's `w` controls its own writes and append operations.

On Linux, the same demo can be mounted without logging in:

```sh
ssmcp -F "$ssmcp_demo_dir/config.toml" mount "$ssmcp_demo_dir/local"
```

While it runs, open another terminal, set `ssmcp_demo_dir` to the absolute demo directory created above, and run `cat "$ssmcp_demo_dir/local/demo/hello.txt"`. The mount needs `/dev/fuse`, `fusermount3`, and Bash. See the [filesystem guide](mcpfs.md) for installation requirements, remote mounts, and supported writes.

## Log in, list identities, and publish

Replace `your-name@mcp.example.com` with your configured connection name and receiver. Save authorization first, then start publishing:

```sh
ssmcp -F "$ssmcp_demo_dir/config.toml" login your-name@mcp.example.com
ssmcp auth list
ssmcp -F "$ssmcp_demo_dir/config.toml" your-name@mcp.example.com
```

In the PowerShell demo terminal, use:

```powershell
& $ssmcpExe -F $ssmcpDemoConfig login your-name@mcp.example.com
& $ssmcpExe auth list
& $ssmcpExe -F $ssmcpDemoConfig your-name@mcp.example.com
```

On first contact, verify the displayed [server public-key fingerprint](../README.ai.md#server-identity). Then follow the authorization URL and device code shown in the terminal. `login` saves authorization and exits; `--device-code` explicitly chooses device authorization, while `--browser` requests the browser callback flow. Starting `ssmcp user@server` remains a direct way to log in and publish.

`auth list` reads the identities and login history stored by this client. It includes logged-out records and does not query whether a server or another device is currently online. Use `auth list --json` for machine-readable output.

To stop using a saved identity from another terminal:

```sh
ssmcp -F ./config.toml logout your-name@mcp.example.com
ssmcp auth list --json
ssmcp -F ./config.toml auth forget your-name@mcp.example.com
```

Use the configuration containing that target, or an explicit `user@server`. `logout` removes the local OAuth secrets and stops matching publishers running this version. Entry points sharing one credential record are logged out together. The history remains until `auth forget`; forget requires that the record is already logged out. `logout --all` and `auth forget --all` apply to all local records. These commands do not revoke other devices or delete the mount configuration.

## Read the published tree from an MCP client

Add `https://mcp.example.com/mcp` as a Streamable HTTP MCP server and authorize the account that may consume this tree. Use the `command` argument of the `shell` tool. On a hosted relay, run `ls /_users/<owner>` first (legacy `ls /_users` is deprecated). Substitute the listed device name for `laptop` in `read /_users/<owner>/laptop/demo/hello.txt` and prefix the other demo paths the same way. See [hosted discovery](../README.ai.md#discover-the-device).

For a single publisher with the demo tree at `/`, send this request.

```json
{"command":"read /demo/hello.txt"}
```

| Command | Result |
| --- | --- |
| `ls /` | Lists the root, including `demo` and `empty` |
| `stat /demo/hello.txt` | Reports a file and its mode |
| `read /demo/hello.txt` | Reads `Hello from SSMCP` |
| `ls /demo/shared` | Lists `note.txt` |
| `read /demo/shared/note.txt` | Reads `A shared note` |
| `cd /demo` followed by `pwd` | Changes and reports the session directory |
| `ls /empty` | Lists an empty directory |

These are filesystem-shell operations. They can be sent through the MCP tool or through `ssmcp shell`; they are not installed as standalone OS commands named `read` or `exec`. Keep the publisher online while consuming its remote tree.

On Linux, an explicit consumer token can also be used from the terminal:

```sh
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'read /demo/hello.txt'
ssmcp mount "$HOME/RemoteMCP" --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN
```

Set `SSMCP_MCP_TOKEN` to an access token authorized for that MCP endpoint; the [filesystem guide](mcpfs.md#use-the-online-shell) shows an input example. Publisher login credentials are not reused for consumption. The remote mount preserves paths, so the demo file is `$HOME/RemoteMCP/demo/hello.txt`.

## Add files, directories, and MCP connections

Use `source` for a local path or an explicit `resource:` reference to an MCP connection, and `mode` when a node needs a permission limit:

```toml
[mounts]
"/docs" = { source = "./docs", mode = "0755" }
"/skills" = "./skills"
"/empty" = { mode = "0555" }
"/notes" = "resource:/services/notes"

[resources."/services/notes"]
url = "http://127.0.0.1:3000/mcp"
```

Create the local sources and start the HTTP MCP server before using those entries. Merge entries into existing TOML tables. A stdio resource instead keeps its existing `command` and `args` settings; SSMCP starts it when the backend is needed. See the [configuration reference](../README.ai.md#configuration-reference) for imports and upstream credentials.

If the notes service advertises a `search` tool, the path is `/notes/search`. `read /notes/search` returns its description and input schema; `exec /notes/search {"query":"plan"}` calls it. A directory containing a skill is read using the same operations, such as `read /skills/review/SKILL.md`.

Native `exec` runs on the computer providing the namespace. A native executable read from FUSE runs through the mounting computer's kernel; use `ssmcp shell --remote … 'exec …'` when execution must happen on the remote publisher. MCP executable files in FUSE use the mcpfs wrapper and shared remote execution backend. The [execution table](mcpfs.md#reads-execution-and-permission-bits) explains the byte/schema representation and the read-permission requirement for native FUSE execution.

On Windows, use Windows-compatible programs and paths in stdio definitions. For Node MCP definitions, use `command = "npx.cmd"` with the server's normal argument list. Rust can omit `.exe` when finding a program, but [other extensions must be explicit](https://doc.rust-lang.org/std/process/struct.Command.html#method.new). A PowerShell-hosted MCP server uses `powershell.exe` or `pwsh.exe` as `command`, with `-NoProfile`, `-File`, and its script path as separate arguments.

Use forward slashes in Windows TOML paths, such as `"C:/Users/Alice/Documents"`, or single-quoted literal paths, such as `'C:\Users\Alice\Documents'`. Background jobs do not load the interactive shell profile; use absolute paths for user-managed Node or Python installations.

The receiver's `SSMCP_TOKEN_KEY` stays on the server. Upstream MCP credentials belong to their upstream connection settings. A consumer access token belongs to the consuming client. The [receiver deployment guide](commercial.md) describes server setup.


## Configuration and environment

| Location | Linux / macOS | Windows |
| --- | --- | --- |
| Default configuration | `$HOME/.config/ssmcp/config.toml` | `%USERPROFILE%\.config\ssmcp\config.toml` |
| Resource environment | `ssmcp.env` beside the selected configuration | Same |
| Saved OAuth authorization | `$HOME/.local/state/ssmcp/oauth` | `%USERPROFILE%\AppData\Local\ssmcp\oauth` |
| Trusted server identities | `$HOME/.local/state/ssmcp/known_servers.json` | `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json` |
| Home used for `~/` | `HOME` | `USERPROFILE` |

The system service, receiver and Magisk module use different paths; see the [path table](configuration.d.md#paths-and-loading-order). A remote `/_users/<owner>/DEVICE/MOUNT` path (legacy `/_users/<owner>/DEVICE/MOUNT`) is not an operating-system path on that device.

`-F FILE` selects a configuration explicitly. A nonempty `XDG_CONFIG_HOME` changes the default to `ssmcp/config.toml` below that directory. An absolute `XDG_STATE_HOME` places authorization in `ssmcp/oauth` and server trust in `ssmcp/known_servers.json` below it. Windows configuration is under `.config`; the default authorization state is under `AppData\Local`.

Write one `NAME=value` assignment per line in `ssmcp.env`. Use `${NAME}` or `${NAME:-default}` in supported TOML settings. Process environment values take precedence. On Unix, use `chmod 600` for files containing secrets; on Windows, limit access to the publishing account through file permissions.

Changes to the main configuration and its ordered `.d` fragments reload mounts; `config list` reports the effective entries and their sources. Restart the connection after changing its identity, port, CA, or process environment. System services using protected systemd credentials also need a restart to read updated credentials.

### Edit, scan, and generate configuration

Configuration operations are separate commands. They do not sign in, start a publisher, scan the network, or execute discovered programs:

```sh
ssmcp -F ./config.toml config path
ssmcp -F ./config.toml config list
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml config get /mounts/~1notes
ssmcp -F ./config.toml config set /mounts/~1notes '{ source = "./notes", mode = "0755" }'
ssmcp -F ./config.toml config add /mounts/~1skills ./skills --string
ssmcp -F ./config.toml config unset /mounts/~1skills
```

Create `notes` and `skills` beside the configuration before adding these example sources. Keys use JSON Pointer: `~1` represents `/` inside a key, so `/mounts/~1notes` selects the mount named `/notes`. Values are TOML literals unless `--string` is supplied. `add` rejects an existing key, `set` replaces it, and `unset` succeeds when the key is already absent.

Edits validate the result and atomically replace the owning configuration file under a lock. Existing entries are changed in their source file, including a configuration fragment. `--fragment NAME.toml` selects a fragment explicitly. Each invocation is one file update; a sequence of invocations is not a transaction across multiple files.

If both `$$skills` and `_skills` appear at a device root, the relay provides `_skills`. On the publisher, check `ssmcp config get '/mounts/~1$$skills'`. If the local directory no longer needs sharing, run `ssmcp config unset '/mounts/~1$$skills'`. This removes the global share across relays and keeps the local files. For a relay-specific mount, check the corresponding `[hosts."user@relay".mounts]` section. Single quotes prevent shell expansion of `$$`.

Discover and import existing MCP definitions:

```sh
ssmcp config scan
ssmcp config scan ./existing-mcp.json
ssmcp config generate --source ./existing-mcp.json --mount --output ./generated.toml
ssmcp -F ./generated.toml config validate
ssmcp -F ./generated.toml shell 'ls /'
```

Use a real existing file in place of `existing-mcp.json`. With no paths, `scan` checks known local MCP configuration locations and returns its findings as JSON. `generate` writes TOML references to selected source files rather than copying credentials. `--mount` enables the imported entries; without it, imports are registered without automatic mounts. `--output` creates a new file atomically and rejects an existing destination unless `--force` is given. Omitting `--output` prints the TOML for review.

The Linux JSON editor interface remains available for callers that need compare-and-save behavior: `config read` returns the original TOML as a JSON string, and `config save` accepts `{"original":…, "contents":…}` from stdin. A concurrent change causes the save to fail. `config mount` and `config resource` also accept JSON requests; `ssmcp config --help` lists the command interfaces. See [command-line behavior](../README.ai.md#command-line-behavior) for output and exit codes.


## Run in the background

Run `ssmcp login` with the OS account, configuration, and state directory that the job will use, establishing server trust and saved authorization. `--background` reuses that state without interactive confirmation or login and does not detach the process; the OS service manager keeps it running. If the target already has a foreground publisher, stop it before starting its background job.

### Linux

Use the [systemd instructions](../README.ai.md#background-publishing). The AUR packages include the units. A client installed by `install.sh` alone does not provide them. The systemd integration and Omarchy widget are Linux-specific; atomic configuration commands and the local shell do not require a service manager.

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

Repeat the local and online demo reads after upgrading. The [account/config CLI integration test](../tests/auth-cli.py) covers identity and configuration operations; the [filesystem test](../tests/mcpfs.py) covers offline, local, remote, and FUSE behavior. See [Development](../README.ai.md#development) and the [native build workflow](../.github/workflows/release.yml) for source and platform checks.
