# SSMCP

**[Download SSMCP for Android](https://github.com/LIghtJUNction/ssmcp/releases/download/android-v0.1.10/ssmcp-android.apk)** · Android 9+ · [Release notes](https://github.com/LIghtJUNction/ssmcp/releases/tag/android-v0.1.10)

<!-- github-gif-gallery:start -->

<a href="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/SSMCP-Resonance.mp4"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/SSMCP-Resonance.gif" alt="SSMCP Resonance — four notes become an offline music box, illustrating local AI coding, authorized device access, file transfer and resumable delivery. Open the full film with sound." width="100%" /></a>

<!-- github-gif-gallery:end -->

[Resonance · 86-second film with sound](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/SSMCP-Resonance.mp4) · [Playable music box (HTML)](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/box.html) · [Chinese subtitles](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/SSMCP-Resonance.zh-CN.srt) · [Film source](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-resonance-2026-12-10/SSMCP-Resonance-source.zip)

The device and transfer scenes are illustrated, not live recordings.

SSMCP places authorized device resources in one file tree, operated through one shell. Files and directories use Unix permission bits; local paths and MCP connections share the same path rules.

- `ssmcp` serves local files and registered MCP connections, locally or over HTTPS to the selected host.
- `ssmcpd` runs on the receiving host, verifies bearer tokens, and serves the authorized file tree through one MCP shell.

**Meter** is the separate account and billing project. It provides GitHub sign-in and OAuth authorization for the deployment described here; commercial deployments also use it for Waffo orders and traffic quotas. [Receiver and OAuth deployment](docs/commercial.md)

**Cloudflare Workers:** Self-host a private SSMCP receiver without a VPS. The existing SSMCP client publishes with device-code authorization. [SSMCP Worker and deployment guide](https://github.com/LIghtJUNction/ssmcp-worker)

[Cloud instructions and skills](docs/cloud-agents.md) · Read `/AGENTS.md`, then `/_users/me/AGENTS.md` and the selected device's guide. Load individual `_skills/NAME/SKILL.md` files on demand.

English · [简体中文](README.zh-CN.md)

**Windows GUI:** [SSMCP for Windows (ssmcp-win)](https://github.com/LIghtJUNction/ssmcp-win) — a desktop client with a bundled CLI for managing publishing, resources, configuration, and saved accounts.

Mounts and shares use rwx permission bits. Hosted accounts can share files and directories and protect them with password locks; human-only steps return a same-site confirmation link. See [users, resource permissions, and human actions](docs/access.md).

**Want your AI to control Codex or Claude Code on your own computer?** Use [p2mcp](https://github.com/LIghtJUNction/p2mcp) with SSMCP. Launch your local harness with `p2mcp wrap codex` or `p2mcp wrap claude`, then connect your AI through SSMCP.

## Network Fabric

Publish an explicitly authorized `/network` resource to share a device's network exit. AI agents use the existing root MCP shell:

```text
net list
net test --host light --via arch-dmit --target example.com:443
net run --host light --via arch-dmit -- git pull
net fetch --via arch-dmit --url https://example.com/ --output /transfers/example.html
```

Native TCP streams reuse the existing HTTPS/WSS tunnel. SOCKS5 CONNECT is an authenticated loopback adapter created only on demand. Network sharing defaults off; leases enforce destination, port, source-device, lifetime, traffic and concurrency limits. `net close` and `net revoke` release the temporary resources.

`net run` configures proxy-aware child processes; it does not provide OS-level network isolation for arbitrary applications. [Configuration, security boundaries and all commands](docs/network-fabric.md)

## Authorize agent workloads

Meter and SSMCP support the Workload Authorization Grant (WAG) Internet-Draft -02. Register a trusted workload identity provider once, then let dynamically created agents exchange signed assertions for short-lived MCP access tokens. Each workload has its own identity and sessions; local device, path, and operation permissions intersect the existing resource rules. The receiver checks current policy on subsequent requests.

WAG is optional and requires both an updated Meter and receiver. Configure explicit issuer and tenant trust using the [workload authorization guide](docs/workload-authorization.md).

## Transfer large files

ChatGPT can send a selected conversation or Library file through the single `shell` tool: pass its optional `file` input together with a `receive_file` command. SSMCP fetches the platform-provided HTTPS reference and delivers it to an authorized device path without a direct sandbox connection or device port forwarding. Both ends must use this filesystem protocol.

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
| Linux 5.8+, glibc 2.35+ | x86_64, ARM64 | `~/.local/bin` |
| macOS 12+ | Intel, Apple Silicon | `~/.local/bin` |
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

### Start with temporary settings

Place launch options before the destination or command. Use `--set KEY=VALUE` to override one field for this process. Repeat it for multiple fields. The last value for the same key wins, including after a file reload.

```sh
ssmcp --set /publisher_name=light your-name@mcp.example.com
ssmcp -F ./lab.toml --set publisher_name=light --set /hosts/your-name@mcp.example.com/server_port=8443 --check-config
ssmcp --config-toml 'publisher_name = "light"' --check-config
printf '%s\n' 'publisher_name = "light"' | ssmcp -F - your-name@mcp.example.com
```

A key can be a top-level name or a JSON Pointer. Values accept TOML literals and plain strings. Preserve TOML quotes for a numeric-looking name, as in `--set 'publisher_name="123"'`. Use `--check-config` to validate without connecting. Use `config set` to persist an edit.

`-F -` reads a complete UTF-8 TOML document through EOF. `--config-toml` takes it as a single argument. Both accept up to 1 MiB, resolve relative paths from the working directory and skip file watching, configuration fragments and the adjacent `ssmcp.env`. Choose one source and add any overrides. Prefer stdin for private data because other processes may see command arguments. Launch options also work with `--background`, local `shell` and supported `mount` commands. Login, trust and configuration editing keep their usual storage behavior.

## Configuration reference

The default configuration is `~/.config/ssmcp/config.toml`. Select another file with `-F FILE`; adjacent `config.d/*.toml` files form the same configuration. See [configuration modules](docs/configuration.d.md) for ordering and conflict handling.

```toml
[mounts]
"/docs" = { source = "~/Documents", mode = "0700" }
"/notes.txt" = "~/Documents/notes.txt"
"/skills" = "~/.agents/skills"
"/bin/bash" = { source = "/usr/bin/bash", mode = "0500" }
"/empty" = { mode = "0755" }
"/p2mcp" = "resource:/local/p2mcp"

[resources."/local/p2mcp"]
type = "streamable-http"
url = "http://127.0.0.1:15767/mcp"

[hosts."your-name@mcp.example.com"]
alias = "main"
publisher_name = "laptop"
```

Use paths and ports that exist on your device. Local sources are identified as files or directories automatically. An executable remains executable. An omitted `source` creates an empty directory. `resource:` locates a configured connection; its mounted directory contains executable tool files and readable MCP resources. A skill package and its `SKILL.md` are ordinary directories and files.

`mode` is an octal string or TOML octal integer, such as `"0750"` or `0o750`, restricting the mounted node. Directory bits govern enumeration, lookup and directory entries; directory `x` does not grant execution of every child. Source permissions, receiver authorization and workload scopes still apply. See the [filesystem model and upgrade guide](docs/filesystem.md).

Existing MCP configurations can be imported explicitly:

```toml
[[imports]]
path = "~/.codex/config.toml"
prefix = "/codex"
mount = true
```

`ssmcp config scan` reads known local configuration locations. `config generate` writes references with `mount = false` by default; add `--mount` to opt into publishing discovered sources. Conflicts report both declarations; the first declaration owns the path. Native directories do not follow internal symbolic links.

## Local filesystem (Linux)

`ssmcp mount ~/SSMCP` mounts the local configured tree without a login or server. `[mcpfs] directory = "~/SSMCP"` mounts the same tree while publishing. A remote tree can be mounted with `--remote URL --token-env NAME`. The filesystem reuses mcpfs's executable wrappers and ioctl protocol; paths are preserved. See [local and remote mounting](docs/mcpfs.md).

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

## One shell, one file tree

The public MCP catalog contains one `shell` tool. Use the same paths for discovery, reads, writes and execution:

```text
ls /_hosts
ls /_hosts/laptop
ls /_hosts/laptop/p2mcp
read /_hosts/laptop/p2mcp/list_sessions
exec /_hosts/laptop/p2mcp/list_sessions {"workspace":"/home/me/project"}
exec /_hosts/laptop/bin/bash {"args":["-lc","pwd"]}
read /_hosts/laptop/skills/example/SKILL.md
stat /_hosts/laptop/docs/notes.txt
```

Use actual names from listings. Nodes have only `kind: file|directory` and an octal `mode`. Reading an MCP executable gives its argument schema. Executing it needs one path and a JSON object; no provider selection is required.

| Operation | Required permission |
| --- | --- |
| Read a file | File `r`, ancestor directory `x` |
| Execute a file | File `x`, ancestor directory `x` |
| List a directory | Directory `r+x` |
| Enter or look up a known child | Directory `x` |
| Modify a file | File `w`; atomic replacement also checks source parent `w+x` |
| Create a file | Parent directory `w+x` |

`cd`, `pwd`, `chroot` and `resume` retain only cwd/root state. Use JSON paths for whitespace, for example `exec {"path":"/tool with spaces","args":{}}`. Single operations preserve the provider's `content`, `structuredContent` and `isError`. Execution and append are never automatically replayed after a disconnect.

Run a full script in one call. Set `interpreter` to a mounted shell or use `exec PATH -- SCRIPT` to send it the rest of the command. You can also [chain mount operations](docs/filesystem.md) and pipe a file directly to standard input.

```text
exec /_hosts/laptop/bin/bash -- for n in 1 2 3; do echo "$n"; done | grep 2 && echo found
read /_hosts/laptop/docs/notes.txt | exec /_hosts/laptop/bin/bash -- grep -i todo | head
```

```sh
ssmcp shell 'ls /'
ssmcp shell 'read /docs/notes.txt'
ssmcp shell --remote https://mcp.example.com/mcp --token-env SSMCP_MCP_TOKEN \
  'exec /_hosts/laptop/bin/bash {"args":["-lc","pwd"]}'
ssmcp mount ~/SSMCP
ssmcp mount ~/Remote --remote https://mcp.example.com/mcp --token-env SSMCP_MCP_TOKEN
```

Remote CLI access and FUSE currently require Linux. The remote token needs MCP consumer authorization for that instance; a publish credential is not substituted. See the [full filesystem guide](docs/filesystem.md) for write atomicity and native-versus-remote execution details.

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

In a remote MCP client, add the root HTTPS MCP URL and authorize the consumer account. In Codex:

```sh
codex mcp add notes --url https://mcp.example.com/mcp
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

Foreground publishers, user services, and the Android publisher reload mounts automatically after you save their TOML configuration. The publisher keeps its relay connection and lets requests already in progress finish. Unchanged mounts retain their active shell and stdio sessions; replaced resources need a new initialization. If the configuration cannot be loaded, the publisher logs the error and keeps serving the previous mounts.

Restart the publisher to change its destination, port, or CA. The system service reads protected systemd credentials at startup and needs a restart after configuration changes. Changes to imported files or `ssmcp.env` alone also need a restart. Use one `NAME=value` per line in `ssmcp.env`. Check published addresses and reload messages with `journalctl --user -u ssmcp.service -f` or `sudo journalctl -u ssmcp.service -f`.

To use a configured alias as the service target, start an instance of `ssmcp@.service`. For example, run `systemctl --user start ssmcp@dev.service` for the alias `dev`. The instance supplies the target directly. For a full destination or an alias requiring escaping, run:

```sh
unit=$(systemd-escape --template=ssmcp@.service 'alice@example.com')
systemctl --user start "$unit"
```

For the system scope, use `sudo systemctl start "$unit"` with the alias or destination configured for that scope. Stop the regular service before starting an instance for the same account.

The Omarchy widget shows both service scopes, selects template instances, follows the selected unit’s journal, and edits TOML with completion and theme colors. Stop also disables an enabled unit. Copy the contents of `/usr/share/ssmcp/omarchy` into `~/.config/omarchy/plugins/io.github.lightjunction.ssmcp/` and run `omarchy plugin enable io.github.lightjunction.ssmcp`. Editing system configuration uses Polkit authorization. Use `systemctl cat ssmcp.service` to check paths selected by a custom unit or drop-in.

Left-click the Omarchy widget to manage mounts. Right-click to open the publisher services. Drag a registered resource from a local folder such as `/codex/` to the receiver tree. An alias such as `/dev/` points to `/mcp.example.com:443/`. Right-click a receiver directory to mount a local file or folder using its source and mode. Registered MCP connections mount as ordinary directories. **Edit TOML** opens the text editor. The widget defaults to English and follows Omarchy’s language setting for Simplified Chinese. Right-click the local pane to register another resource without mounting it. The live log groups repeated messages and shows their count.

Each account can publish multiple devices at once. Hosted traffic quotas apply across its devices. Use the root shell’s `ls /_hosts` to find devices, `ls /_hosts/DEVICE` to list their paths, `read /_hosts/DEVICE/PROVIDER/TOOL` to inspect an executable file, and `exec /_hosts/DEVICE/PROVIDER/TOOL {}` to execute it. Connect MCP clients to the single `/mcp` endpoint. Set `publisher_name` in the device’s host entry to preserve its path across restarts.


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

Start p2mcp, then publish with `ssmcp your-name@mcp.example.com`. Add `https://mcp.example.com/mcp` to the external AI as a Streamable HTTP MCP server and authorize its consumer account. In the root shell, use `ls /_hosts` to locate the device, then `exec /_hosts/DEVICE/p2mcp/list_models {}` to check its harness connection. For Codex, start the local harness with `p2mcp wrap codex`. [Claude Code setup](https://github.com/LIghtJUNction/p2mcp#接入-harness)

## Open-source paper

**Design and Implementation of a Secure MCP Gateway for AI Agents**

Author: **lightjunction** · Open-source draft **v0.6-draft · 2026-12-11**

[Chinese manuscript](paper/ssmcp-paper.md) · [Typst layout](paper/ssmcp-paper.typ) · [Build and reproduction notes](paper/README.md) · [Revision review](paper/review.md)

The paper takes a safety-engineering perspective on tool-using agents. STPA connects losses, hazardous system states, unsafe control actions, causal scenarios and safety constraints. SSMCP provides the engineering case for allocating and enforcing execution controls, including shared checks for remote MCP forwarding and local mcpfs access, and coordinated mount ownership during target changes.

The historical software baseline is **0.12.19 at a741509**, with **30 Rust tests passed, 1 ignored, and four integration suites passed** in the [original record](paper/validation.json). The native mcpfs extension at **5e67c3b** has **111 library tests passed, 1 ignored**, and a passing real FUSE/TLS suite covering two-way target handoff. Its [separate validation record](docs/validation/mcpfs-2026-12-08.json) includes commands, environment and binary hashes. The experiments exercise controlled clients and tools; agent decision-making and task semantics are analyzed as system design responsibilities.

Revision v0.4 adds WAG -02 workload identity, scoped grants, session renewal and revocation analysis. Its [E2 record](docs/validation/wag-2026-12-09.json) pins both SSMCP and Meter source commits: 109 Meter and 127 SSMCP tests passed (1 SSMCP test ignored), with 16 WAG and 14 existing resource-access scenario groups passed. These are isolated functional checks; real Anthropic beta interoperability is not claimed.

Revision v0.5 adds a three-relay deployment diagram and a [controlled failure experiment](paper/relay-validation.json). When the first relay was unavailable at startup or stopped during operation, the other two continued serving new requests. The test used independent authorizations and did not migrate active sessions.

Read the [v0.5 PDF, 31 pages](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.5/ssmcp-paper.pdf), published under its original title. The renamed draft is available as source; a corresponding PDF has not been published. The earlier gateway-focused paper remains available as the [historical v0.2 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf).

Paper text, original figures and generated PDFs use [CC BY 4.0](paper/LICENSE). Git stores editable sources; software and third-party components retain their corresponding licenses.

### Citation

> lightjunction. 面向智能体的 MCP 安全网关设计与实现. Open-source draft v0.6-draft, 2026-12-11.

Machine-readable metadata: [CITATION.cff](CITATION.cff) · [BibTeX](paper/citation.bib).

## Development

Run `cargo test --locked` for the Rust tests. `make test` also runs the portable MCP checks and the full Linux HTTPS suite using Python and OpenSSL fixtures. The release workflow runs `tests/portable-smoke.py` on all six native architectures and exercises each platform's published-client installer. [Test commands and coverage](docs/platforms.md)

[Software: MIT](LICENSE) · [Paper: CC BY 4.0](paper/LICENSE)
