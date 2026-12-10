# SSMCP

<!-- github-gif-gallery:start -->

<a href="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.mp4"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.gif" alt="SSMCP configuration becomes device-owned mount interfaces: a laptop, phone and server running ssmcp connect over HTTPS to the ssmcpd MCP gateway. Open the 36-second film with sound." width="100%" /></a>

<!-- github-gif-gallery:end -->

[Open or download the 36-second film with sound](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.mp4) · [Static poster](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.png) · [Film source](docs/promo/config-to-infrastructure-v3/)

SSMCP mounts and forwards MCP services. It ships two independent commands.

- `ssmcp` reads local resources and publishes them directly to the selected host over HTTPS.
- `ssmcpd` runs on the receiving host, where it verifies bearer tokens and forwards requests to mounted MCP endpoints.

**Meter** is the separate account and billing project. It provides GitHub sign-in and OAuth authorization for the deployment described here; commercial deployments also use it for Waffo orders and traffic quotas. [Receiver and OAuth deployment](docs/commercial.md)

English · [简体中文](README.zh-CN.md)

Mounts accept per-mount read-only options. Hosted accounts can share individual resources with Linux-style permissions and password locks; human-only steps return a same-site confirmation link. See [users, resource permissions, and human actions](docs/access.md).

**Want your AI to control Codex or Claude Code on your own computer?** Use [p2mcp](https://github.com/LIghtJUNction/p2mcp) with SSMCP. Launch your local harness with `p2mcp wrap codex` or `p2mcp wrap claude`, then connect your AI through SSMCP.

## Authorize agent workloads

Meter and SSMCP support the Workload Authorization Grant (WAG) Internet-Draft -02. Register a trusted workload identity provider once, then let dynamically created agents exchange signed assertions for short-lived MCP access tokens. Each workload has its own identity and sessions; local device, path, and operation permissions intersect the existing resource rules. The receiver checks current policy on subsequent requests.

WAG is optional and requires both an updated Meter and receiver. Configure explicit issuer and tenant trust using the [workload authorization guide](docs/workload-authorization.md).

## Transfer large files

ChatGPT can also send a selected conversation or Library file through the root MCP `receive_file` tool. SSMCP fetches the platform-provided HTTPS reference and delivers it to an authorized device mount; no direct sandbox connection or device port forwarding is needed. Both ends need v0.17.0 for this tool.

Copy a mounted file between your connected devices with `transfer SOURCE DESTINATION` in the root MCP shell. The receiver streams the file through the existing device connections and returns a background job ID. Use `transfer status ID` to check completion, or `transfer resume ID` after an interrupted request. Files are verified by size and SHA-256 before the destination is published; existing files are protected by default.

For files on an HTTP client's machine, use `upload` or `download` to obtain a short-lived HTTPS URL. Both workflows support files up to 8 GiB and preserve the original authorization and file access rules.

[Transfer setup and examples](docs/file-transfer.md)

## Install the client

Linux and macOS:

```sh
curl -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

Windows PowerShell:

```powershell
& ([scriptblock]::Create((irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1')))
ssmcp --version
```

| System | Release architectures | Default installation directory |
| --- | --- | --- |
| Linux, glibc 2.35+ | x86_64, ARM64 | `~/.local/bin` |
| macOS | Intel, Apple Silicon | `~/.local/bin` |
| Windows | x86_64, ARM64 | `%LOCALAPPDATA%\ssmcp\bin` |

The installers verify the archive checksum and install the client. [GitHub Releases](https://github.com/LIghtJUNction/ssmcp/releases/latest) also provides the receiver binary. Arch Linux users can choose the AUR source package `ssmcp` or the official binary package `ssmcp-bin`. Android uses the [Magisk module](packaging/magisk/README.md).

**First connection:** follow the [Linux, macOS, and Windows guide](docs/getting-started.md). Its [example configuration](examples/quickstart.toml) publishes a local file and directory, then reads them back through MCP. The guide covers fixed versions, source builds, paths, background jobs, and upgrades. See [platform verification](docs/platforms.md) for the native test scope.

## Command-line behavior

`ssmcp --help` (`-h`) and `ssmcp --version` (`-V`) write to stdout and exit successfully without reading configuration. A leading `-F FILE` is accepted with either option, even when that file is missing or contains invalid TOML.

```sh
ssmcp -F path/to/config.toml --help
ssmcp -F path/to/config.toml --version
```

| Exit code | Meaning |
| --- | --- |
| `0` | Success, including help and version output. |
| `2` | Invalid command-line usage, such as an unknown option or missing argument. |
| `1` | Configuration, input, or runtime failure. |

Command-line syntax is checked before loading configuration. Usage errors and runtime diagnostics go to stderr. Configuration queries, edits, scans, and validation return JSON; `config path` prints a path and `config generate` prints TOML. A successful `config save` retains its empty stdout output. See [configuration JSON input](docs/getting-started.md#configuration-commands-on-linux) for the existing editor interface.

## Login and configuration quick reference

`login` saves authorization and returns to the terminal. The existing `ssmcp user@host` command authorizes and publishes. `auth list` shows saved identities and logout history on this machine; `logout` clears the selected local credentials.

```sh
ssmcp login your-name@mcp.example.com
ssmcp auth list
ssmcp config set publisher_name laptop --string
ssmcp config scan
ssmcp config generate --source codex --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp logout your-name@mcp.example.com
```

See [login, logout, and atomic configuration commands](docs/cli-management.md) for configuration edits, `.d` source selection, logout by ID, JSON output, and running with a candidate file. Scanning reads local sources. Generation writes file references with `mount = false` by default; add `--mount` explicitly for automatic mounting.

## Configuration reference

Split modules into `config.d/*.toml` beside `config.toml`, or use the matching `.d` directory for a file selected with `-F`. Check the combined configuration with `ssmcp --check-config`. See [modular configuration](docs/configuration.d.md) for ordering, conflicts, reloads, and the [two-file example](examples/modular.toml).

The default configuration is `~/.config/ssmcp/config.toml` on Linux/macOS and `%USERPROFILE%\.config\ssmcp\config.toml` on Windows. `XDG_CONFIG_HOME` overrides the configuration root; `ssmcp -F FILE` selects a file explicitly. The HTTP resource below expects a local MCP server on port 4100.

```toml
# Uncomment a complete preset to mount servers under its prefix. Edit path or prefix as needed.
#
# Codex → /mcp/codex/…
# [[imports]]
# path = "~/.codex/config.toml"
# prefix = "/codex"
# mount = true
#
# Claude Code → /mcp/claude/…
# [[imports]]
# path = "~/.claude.json"
# prefix = "/claude"
# mount = true
#
# Pi → /mcp/pi/…
# [[imports]]
# path = "~/.pi/agent/mcp.json"
# prefix = "/pi"
# mount = true
#
# Pi MCP Adapter → /mcp/pi-adapter/…
# [[imports]]
# path = "~/.pi/agent/mcp-adapter.json"
# prefix = "/pi-adapter"
# mount = true
#
# Gemini CLI → /mcp/gemini/…
# [[imports]]
# path = "~/.gemini/settings.json"
# prefix = "/gemini"
# mount = true
#
# Cursor → /mcp/cursor/…
# [[imports]]
# path = "~/.cursor/mcp.json"
# prefix = "/cursor"
# mount = true
#
# Shared MCP → /mcp/shared/…
# [[imports]]
# path = "~/.config/mcp/mcp.json"
# prefix = "/shared"
# mount = true

# Define a loopback HTTP MCP server named /local/notes.
[resources."/local/notes"]
url = "http://127.0.0.1:4100/mcp"

# A stdio server starts when an MCP client initializes a session.
# [resources."/local/tools"]
# command = "python3"
# args = ["notes_server.py"]
# cwd = "./tools"

# Left side: path under the account’s MCP root. /notes is served at /mcp/notes.
# Right side: publishing machine’s resource, written as resource:<name>.
# Use "/" on the left to mount directly at /mcp.
[mounts]
"/notes" = "resource:/local/notes"
# "/codex-notes" = "resource:/codex/notes"
# Uncomment installed CLI tools to publish them on /mcp/bin/!<name>.
# "/bin/!zrun" = "!zrun" # Execute shell commands efficiently.
# "/bin/!bash" = "!bash"
# "/bin/!zsh" = "!zsh"
# "/bin/!ssh" = "!ssh"
# "/bin/!python3" = "!python3"
# "/bin/!system-python" = "!/usr/bin/python3"
# Publish a local skill directory at /mcp/skills/$skill_a.
# "/skills/$skill_a" = "~/.agents/skills/skill_a"
# Publish all skills in a local directory at /mcp/skills/$$skills_a/<name>.
# "/skills/$$skills_a/" = "~/.agents/skills"

# Share an existing file or a directory from the publishing device.
# "/files/notes.txt" = "file:~/Documents/notes.txt"
# "/files/project" = "dir:~/Documents/project"
```

Run `ssmcp your-name@mcp.example.com` with your chosen connection name and verify the server identity before approving publishing in your browser. SSMCP saves the authorization and starts publishing. Put environment variables for mounted resources in the publisher’s `ssmcp.env`.

While publishing, add `https://mcp.example.com/mcp/notes` to your OAuth-capable MCP client and sign in using the same account.

On connection, the publisher shows its hostname, the receiving endpoint and the mount counts by type.

```text
laptop -> https://mcp.example.com/mcp (your-name) | MCP 1 · Meta MCP 1 · Skill 0 · Skills 0 · CLI2MCP 0
```

Existing mount values such as `"/local/notes"` also work.

Imports and definitions register resources. For example, a server called `notes` imported with the `/codex` prefix becomes `/codex/notes`. Reference a resource from `[mounts]` or a host's `mounts` to expose it.

Imports read the TOML `mcp_servers` table or the JSON `mcpServers` and `servers` objects. Relative import paths resolve from the SSMCP config. Later imports replace resources with the same name, and explicitly defined resources take precedence. For the selected host, the first mount declared for a path owns it. Later collisions are logged with both sources and skipped. A trailing slash does not create a new path.

Set `mount = true` to publish the imported server names below the chosen prefix. SSMCP reads the config at startup and prepares each imported transport on first access. Idle stdio sessions and their processes are reclaimed after five minutes without work, including when an event stream remains open. Loopback HTTP servers manage their own lifecycle.

A mount value starting with `!` runs a CLI executable on the publishing host. Bare names are looked up on its `PATH` and relative paths such as `!./bin/formatter` resolve from the SSMCP config directory. Each CLI mount exposes one tool that takes an optional `args` array of strings and returns stdout, stderr, and the exit code. For example, call `zrun` with `{"args":["run","printf hello"]}`.

A mount whose final path segment begins with `$` serves a local skill directory. Its value is an absolute path, a path relative to the config, or a `~/` path under the publishing account’s home. Use the `read` tool to open `SKILL.md` or pass a relative `path` to read another text file inside the directory.

A path segment beginning with `$$` creates a Meta directory. At publisher startup, each visible immediate subdirectory containing a `SKILL.md` is mounted under its directory name. Discovered skills claim their paths at the point where the collection is declared.

## Local MCP filesystem (Linux)

Add `[mcpfs]` with `directory = "~/MCP"` to mount MCP tools, resources, and skills locally while HTTPS publishing continues. With multiple background destinations, set `target` to the intended host alias. The filesystem and tool helper are built into SSMCP; the host supplies FUSE 3 and Bash. See [configuration and examples](docs/mcpfs.md).

## Define resources and their environment

| Transport | Configuration |
| --- | --- |
| `stdio` | Set `command`. Use `args` for arguments and `cwd` for the working directory. `env` sets subprocess values and `env_vars` passes through variables by name. |
| `streamable-http` | Set a loopback `url`. Set request headers with `headers`, or map a header to a variable with `env_http_headers`. Set `bearer_token_env_var` or `bearer_token_file` if the upstream requires a bearer token. |

Both transports are prepared on first access. The publisher starts a stdio process on MCP initialization. Streamable HTTP connects to an independently running upstream and forwards its SSE streams. Local resource paths and working directories resolve relative to the TOML file. Imported resource paths resolve relative to their source configuration.

| Publisher | Environment file |
| --- | --- |
| Foreground or user service | `$XDG_CONFIG_HOME/ssmcp/ssmcp.env`, or `~/.config/ssmcp/ssmcp.env` by default |
| Foreground with `-F FILE` | `ssmcp.env` beside `FILE` |
| System service | `/etc/ssmcp/ssmcp.env` |

Use one `NAME=value` assignment per line and set the file to mode `0600`. Quotes preserve a value with spaces. Use `${NAME}` in TOML to look up a value and `${NAME:-default}` to provide a fallback when the variable is unset. Exported variables take precedence over the companion file when publishing from a terminal. Restart the publisher after editing the file.

## Browse mounts with Meta MCP

Connect to `https://<receiver>/mcp` and authorize via OAuth. The root and any directories implied by nested mounts automatically serve the built-in Meta MCP. Use `"meta"` in a mount entry to create an empty directory. An explicit resource mount at any path takes precedence. To use your own Meta MCP implementation, mount it as a regular resource.

```toml
[mounts]
# SSMCP serves /mcp, /mcp/dev and /mcp/dev/tools automatically.
"/dev/tools/notes" = "resource:/local/notes"
# Give an empty directory its own MCP endpoint at /mcp/dev/empty.
"/dev/empty" = "meta"
```

The only MCP tool is `shell`. Pass one command as its `command` argument.

Start with `read /SKILLS.md` at the resource-tree root. This built-in, read-only guide covers device selection, tool calls, file operations, context recovery, and mounted skills. It is available without configuring a mount, including when no publisher is online; `/SKILLS.md` and its subtree are reserved.

| Command | Action |
| --- | --- |
| `help` | Show command syntax. |
| `ls [path]` | List immediate children or inspect a file. With no path, list the current directory. |
| `read [path]` | Read a mounted UTF-8 text file. |
| `edit {"path":"/files/notes.txt","old_text":"draft","new_text":"updated"}` | Change one matching fragment in a text file. |
| `write {"path":"/files/notes.txt","text":"new contents"}` | Overwrite an existing file. |
| `create {"path":"/files/project/new.txt","text":"hello"}` | Create a text file in a mounted directory without overwriting an existing entry. |
| `cd [path]` | Change directory. Use `cd ..` for the parent or `cd` to return to the session root. |
| `chroot <path>` | Use a directory as the new session root. Absolute paths start at that root. |
| `exec [path]` | Select a mounted MCP and see its tool definitions. For a built-in Meta directory, enter the directory. Omit the path to clear the selection. |
| `call <tool> [JSON object]` | Invoke a tool on the selected downstream MCP. |
| `call /mount <tool> [JSON object]` | Invoke a mounted MCP directly and return its tool result unchanged. |

File and directory rows include modification time (Unix seconds) and permissions. Use a JSON path such as `read {"path":"/files/project/my notes.txt"}` when the filename contains spaces. File operations support up to 256 KiB per file. Use `"encoding":"base64"` when reading binary data, or provide a `base64` field instead of `text` with `write` or `create`. `edit` requires one exact match. Include surrounding text to make repeated text unique, or set `new_text` to an empty string to delete the match. A native mount owns its subtree, and the first configured mount wins on overlap. To disable writes, define a resource with `type = "file"` or `type = "directory"`, `path`, and `read_only = true`, then mount its `resource:/...` name. Meter's **Mounted resources** page can browse directories and preview text.

For a known tool, run `call /dev/tools/notes read_note {"id":"42"}` in one command. The absolute mount path starts at the current shell root. Each direct call opens and closes its own downstream MCP session, leaves the current directory and selection unchanged, and creates no shell context. It works when the client starts a fresh MCP session for every call. For a stdio mount, this starts and stops the downstream process for each call.

Use `exec /dev/tools/notes` to discover tools or keep a downstream session for several calls, then `call read_note {"id":"42"}`. The root, working directory and selected MCP belong to the current session. The receiver authenticates and initializes `/mcp` even when the account has no publisher online. A session started in the empty receiver view can reconnect to browse newly published mounts.

Use `enter /bash` to save the current directory and selection, then `exit` to return to them. `exec /bash` replaces the current selection in place.

To continue a selection or directory state when the client opens a fresh MCP session per tool call, use the `context` returned by `exec`, `enter`, `cd`, or `chroot`. For example, after `enter /bash`, run `resume <context> call bash {"args":["-c","printf hello"]}`, and then `resume <context> exit`. The context keeps the original shell state for the same endpoint and expires after five minutes of inactivity.

A direct `ssmcp user@host` works without a host profile. It uses HTTPS port 443 and the shared `[mounts]` table. Use a host profile for an alias, a custom port, or per-host mounts.

## Server identity

Before sending HTTP requests or publishing credentials, SSMCP verifies the TLS certificate chain and hostname, then checks the SHA-256 fingerprint of the peer certificate's public key (SPKI). The first foreground connection displays the exact host, port, and fingerprint. Verify it with the server operator and type `yes` to save that identity. A matching saved key connects automatically. A changed key blocks the connection and displays both fingerprints; renewing a certificate with the same key does not change its identity.

Each HTTPS authority is separate, including a delegated discovery endpoint or relay. `--background` and redirected input never approve an unknown server. The Android Action menu displays the observed identity and requires an explicit **Trust and continue** confirmation for each authority. For unattended clients, preconfigure trust only after verifying the exact identity, using the same OS account and state directory as the publisher:

```sh
ssmcp trust list
ssmcp trust add mcp.example.com:443 'SHA256:VERIFIED_BASE64_FINGERPRINT'
```

Replace the example fingerprint with the complete value you verified. `trust add` is idempotent for the same key and refuses to overwrite another key. For a verified rotation, first run `ssmcp trust remove HOST:PORT 'SHA256:EXACT_OLD_FINGERPRINT'`, then approve the new key separately. Pins do not bypass CA, hostname, or certificate-validity checks. Saved OAuth credentials do not establish a server's public-key identity.

Trust is stored in `$XDG_STATE_HOME/ssmcp/known_servers.json`, defaulting to `~/.local/state/ssmcp/known_servers.json` on Linux/macOS and `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json` on Windows. Unix trust files use mode `0600`; updates are locked and replaced atomically. The Android Action menu and background publisher share `/data/adb/ssmcp/.local/state/ssmcp/known_servers.json`. For manual module administration, set `XDG_STATE_HOME=/data/adb/ssmcp/.local/state`.

## Authorize publishing

On a [Meter-enabled relay](docs/commercial.md), choose an available connection name or use one from your account page. Connect directly:

```sh
ssmcp user@mcp.example.com
```

You can also use a configured alias, such as `ssmcp work`. After server identity is trusted, updated relays display a short device code. Open the printed verification address on a signed-in phone or computer, confirm the code and device, and publishing continues. Later connections reuse and refresh the saved credentials.

Use `ssmcp --device-code user@mcp.example.com` to require device-code login, or `ssmcp --browser user@mcp.example.com` for a local browser callback. Ordinary connections fall back to browser authorization on older relays. Device login requires an updated Meter. [Device-code login](docs/device-login.md)

In a remote MCP client, add the HTTPS mount URL and sign in with the same GitHub account. In Codex:

```sh
codex mcp add notes --url https://mcp.example.com/mcp/notes
```

If Codex does not prompt for authorization, run `codex mcp login notes`.

Before enabling a systemd publisher, run the connection command under the service’s user and approve it in your browser. Stop the foreground publisher after it connects so the service can publish with the saved authorization.

## Background publishing

This section covers Linux systemd. See the [platform guide](docs/getting-started.md) for macOS launchd and Windows Task Scheduler. `--background` requires trusted server identities and reuses saved authorization; the service manager keeps the process running.

The Arch `ssmcp` and `ssmcp-bin` packages install system and user variants of `ssmcp.service`, plus the receiver unit `ssmcpd.service`. To install the units from source, run `sudo make install-systemd`.

Select a configured host alias or `user@host` in the publisher TOML:

```toml
[background]
# Use the alias or the full user@host from one of your [hosts] entries.
target = "dev"
```

Choose the service scope that fits the resources each publisher serves.

- **User service.** Put the configuration in `$XDG_CONFIG_HOME/ssmcp/config.toml`, which defaults to `~/.config/ssmcp/config.toml`. Put resource environment variables in `ssmcp.env` in the same directory with mode `0600`. Run `systemctl --user enable --now ssmcp.service`. Use `loginctl enable-linger "$USER"` if it needs to run after logout.
- **System service.** Put the configuration in `/etc/ssmcp/config.toml` and environment variables in `/etc/ssmcp/ssmcp.env`. Both files can be root-owned with mode `0600`. Relative paths resolve from `/etc/ssmcp`. The service account needs access to imported files, CA certificates and stdio programs. Its home is `/var/lib/ssmcp`. Run `sudo systemctl enable --now ssmcp.service`.

Foreground publishers, user services, and the Android publisher reload mounts automatically after you save their TOML configuration. The publisher keeps its relay connection and lets requests already in progress finish. Unchanged mounts retain their active Meta MCP and stdio sessions; replaced resources need a new initialization. If the configuration cannot be loaded, the publisher logs the error and keeps serving the previous mounts.

Restart the publisher to change its destination, port, or CA. The system service reads protected systemd credentials at startup and needs a restart after configuration changes. Changes to imported files or `ssmcp.env` alone also need a restart. Use one `NAME=value` per line in `ssmcp.env`. Check published addresses and reload messages with `journalctl --user -u ssmcp.service -f` or `sudo journalctl -u ssmcp.service -f`.

To use a configured alias as the service target, start an instance of `ssmcp@.service`. For example, run `systemctl --user start ssmcp@dev.service` for the alias `dev`. The instance supplies the target directly. For a full destination or an alias requiring escaping, run:

```sh
unit=$(systemd-escape --template=ssmcp@.service 'alice@example.com')
systemctl --user start "$unit"
```

For the system scope, use `sudo systemctl start "$unit"` with the alias or destination configured for that scope. Stop the regular service before starting an instance for the same account.

The Omarchy widget shows both service scopes, selects template instances, follows the selected unit’s journal, and edits TOML with completion and theme colors. Stop also disables an enabled unit. Copy the contents of `/usr/share/ssmcp/omarchy` into `~/.config/omarchy/plugins/io.github.lightjunction.ssmcp/` and run `omarchy plugin enable io.github.lightjunction.ssmcp`. Editing system configuration uses Polkit authorization. Use `systemctl cat ssmcp.service` to check paths selected by a custom unit or drop-in.

Left-click the Omarchy widget to manage mounts. Right-click to open the publisher services. Drag a registered resource from a local folder such as `/codex/` to the receiver tree. An alias such as `/dev/` points to `/mcp.example.com:443/`. Right-click a receiver directory to create an MCP, CLI, skill, collection, or directory mount. **Edit TOML** opens the text editor. The widget defaults to English and follows Omarchy’s language setting for Simplified Chinese. Right-click the local pane to register another resource without mounting it. The live log groups repeated messages and shows their count.

Each account can publish multiple devices at once. Hosted traffic quotas apply to the account across its devices. In the root MCP shell, use `ls /_hosts` to find connected devices, then `ls /_hosts/DEVICE` to inspect their mounts. Invoke a known tool with `call /_hosts/DEVICE/MOUNT TOOL {}`. Both the receiver and publisher must support direct calls for this device-qualified form. To discover tools or keep a selection, use `exec /_hosts/DEVICE/MOUNT` and then `resume CONTEXT call TOOL {}`, using the context returned by `exec`. Devices can also be connected directly under `/mcp/_hosts/DEVICE`. To keep a device's path stable across restarts, set `publisher_name` in its `[hosts."user@server"]` entry.


### Connect several servers from one background process

Use `targets` instead of `target` to publish to several receivers:

```toml
publisher_name = "my-device"

[background]
targets = ["primary", "secondary"]

[hosts."alice@first.example"]
alias = "primary"

[hosts."alice@second.example"]
alias = "secondary"
```

Complete trust verification and sign-in for each receiver before unattended startup. Run `ssmcp --background` or the regular `ssmcp.service` once. Each target has its own authorization, connection pool and retry loop. A receiver that is initially unavailable, loses DNS resolution, or restarts does not stop the other targets. Retry delays grow from 2 to at most 30 seconds.

Set either `target` or a nonempty `targets` list. Duplicate destinations, including an alias and its full address, are rejected. Restart after changing the target list or connection settings; each target's mounts continue to reload independently. The top-level `publisher_name` sets a stable device name for every receiver; a host-specific name overrides it.

On Android, the module derives its initial device name from the phone model and saves it in `publisher_name`. A custom name is preserved. The status lists each receiver and distinguishes a partially connected device from a fully disconnected one.

The receiver reuses completed HTTP connections over their existing WSS channels. Each device keeps at most two reusable HTTP connections in addition to its two spare channels. Interrupted requests are not replayed automatically.

## Run the server

Use systemd to run `ssmcpd` on the receiving host. To install from source, build as your regular user, then install the binaries and the unit.

```sh
make build
sudo make install-built install-systemd
```

If a package already installed the binary under `/usr/bin` and did not include a unit, run `sudo make install-systemd PREFIX=/usr` from the source checkout.

Write the following to `/etc/ssmcpd/tunnel.toml` and place the TLS files where the configuration points.

```sh
sudo mkdir -p /etc/ssmcpd
sudoedit /etc/ssmcpd/tunnel.toml
```

```toml
[server]
# One HTTPS listener for MCP requests and publishing tunnels.
listen = "0.0.0.0:443"
# PEM files for the TLS certificate chain and private key.
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# Server-only key used to sign and verify account tokens.
token_key_env = "SSMCP_TOKEN_KEY"

[meter]
listen = "127.0.0.1:18444"
key_env = "METER_INTERNAL_KEY"
public_url = "https://mcp.example.com"
```

Create the server signing key once. Systemd reads it from the root-only `/etc/ssmcpd/ssmcpd.env` file. This command preserves an existing file.

```sh
sudo sh -c 'umask 077; set -C; key=$(openssl rand -hex 32) && printf "SSMCP_TOKEN_KEY=%s\n" "$key" > /etc/ssmcpd/ssmcpd.env'
```

Configure Meter and the shared `METER_INTERNAL_KEY` before starting the receiver. See the [Meter deployment guide](docs/commercial.md).

Enable the service and start it.

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now ssmcpd.service
systemctl status ssmcpd.service
```

Use `journalctl -u ssmcpd.service -f` to follow the logs. After editing the configuration or environment file, run `sudo systemctl restart ssmcpd.service` to apply the changes.

### LAN deployment

Use local accounts on a LAN receiver. The operating system's mDNS service resolves the receiver's `.local` name. Install a TLS certificate for that name and distribute the issuing private CA to the clients.

```toml
[server]
listen = "192.168.1.20:443"
cert = "workstation.pem"
key = "workstation.key"

[lan]
accounts_dir = "lan-accounts"
```

Bind the receiver to its LAN address. The HTTPS origin defaults to the short hostname plus `.local` and the listen port. An explicit `server.public_url` selects another `.local` name. Run LAN and OAuth receivers as separate instances with separate configurations.

Manage accounts as the OS user that runs the receiver. With the default system service:

```sh
sudo ssmcpd accounts add username
sudo ssmcpd accounts list
sudo ssmcpd accounts revoke username
```

The add command prints the account token once. Transfer it privately and save it to an owner-readable client file. The receiver stores a hash and rejects new requests using a revoked token.

Bind the private CA and token file to the exact destination in the client configuration:

```toml
[hosts."username@workstation.local"]
ca_file = "lan-ca.pem"
lan_token_file = "workstation.token"
```

Run `ssmcp username@workstation.local` from another device, or `ssmcp "username@$(hostname -s).local"` on the receiver itself. Verify the TLS public-key fingerprint on first connection. MCP clients use the same origin at `/mcp` with the local account token as a Bearer credential.

## MCP resources

- [Awesome MCP Servers](https://github.com/punkpeye/awesome-mcp-servers) is a community-maintained directory for finding MCP servers to run and publish with SSMCP.

### Connect an external AI to Codex or Claude Code

Run p2mcp and SSMCP on the machine running the harness. In `~/.config/p2mcp/p2mcp.toml`, use the loopback MCP listener below and keep the model configuration for your harness. [p2mcp configuration example](https://github.com/LIghtJUNction/p2mcp/blob/main/p2mcp.example.toml)

```toml
[mcp]
host = "127.0.0.1"
port = 7330
```

Add the resource to `~/.config/ssmcp/config.toml` and merge the mount entry into the existing `[mounts]` table if present.

```toml
[resources."/local/p2mcp"]
url = "http://127.0.0.1:7330/mcp"

[mounts]
"/p2mcp" = "resource:/local/p2mcp"
```

Start the p2mcp service, then publish with `ssmcp your-name@mcp.example.com`. Add `https://mcp.example.com/mcp/p2mcp` to the external AI as a Streamable HTTP MCP server and sign in with the publishing account. Call `list_models` to verify the connection. From the SSMCP root shell, `call /p2mcp list_models {}` reaches the same mount in one command. For Codex, start the local harness with `p2mcp wrap codex`. [Claude Code setup](https://github.com/LIghtJUNction/p2mcp#接入-harness)

## Open-source paper

**System Safety Design and Implementation for Tool-Using AI Agents: A Case Study of SSMCP**

Author: **lightjunction** · Open-source revision **v0.4 · 2026-12-09**

[Chinese manuscript](paper/ssmcp-paper.md) · [Typst layout](paper/ssmcp-paper.typ) · [Build and reproduction notes](paper/README.md) · [Revision review](paper/review.md)

The paper takes a safety-engineering perspective on tool-using agents. STPA connects losses, hazardous system states, unsafe control actions, causal scenarios and safety constraints. SSMCP provides the engineering case for allocating and enforcing execution controls, including shared checks for remote MCP forwarding and local mcpfs access, and coordinated mount ownership during target changes.

The historical software baseline is **0.12.19 at a741509**, with **30 Rust tests passed, 1 ignored, and four integration suites passed** in the [original record](paper/validation.json). The native mcpfs extension at **5e67c3b** has **111 library tests passed, 1 ignored**, and a passing real FUSE/TLS suite covering two-way target handoff. Its [separate validation record](docs/validation/mcpfs-2026-12-08.json) includes commands, environment and binary hashes. The experiments exercise controlled clients and tools; agent decision-making and task semantics are analyzed as system design responsibilities.

Revision v0.4 adds WAG -02 workload identity, scoped grants, session renewal and revocation analysis. Its [E2 record](docs/validation/wag-2026-12-09.json) pins both SSMCP and Meter source commits: 109 Meter and 127 SSMCP tests passed (1 SSMCP test ignored), with 16 WAG and 14 existing resource-access scenario groups passed. These are isolated functional checks; real Anthropic beta interoperability is not claimed.

Read the [v0.4 PDF, 30 pages](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.4/ssmcp-paper.pdf), or rebuild it from the Markdown source. The earlier gateway-focused paper remains available as the [historical v0.2 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf).

Paper text, original figures and generated PDFs use [CC BY 4.0](paper/LICENSE). Git stores editable sources; software and third-party components retain their corresponding licenses.

### Citation

> lightjunction. 面向工具调用的智能体系统安全设计与实现——以 SSMCP 为例. Open-source revision v0.4, 2026-12-09.

Machine-readable metadata: [CITATION.cff](CITATION.cff) · [BibTeX](paper/citation.bib).

## Development

Run `cargo test --locked` for the Rust tests. `make test` also runs the portable MCP checks and the full Linux HTTPS suite using Python and OpenSSL fixtures. The release workflow runs `tests/portable-smoke.py` on all six native architectures and exercises each platform's published-client installer. [Test commands and coverage](docs/platforms.md)

[Software: MIT](LICENSE) · [Paper: CC BY 4.0](paper/LICENSE)
