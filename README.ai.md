# SSMCP for AI agents

[English quick start](README.md) · [中文入门](README.zh-CN.md) · [Full command and recovery guide](SKILLS.md)

**SSMCP (Secure Sharing MCP)**: *SSMCP Shares Mounted Capabilities with Permission.*

Use this reference for the hosted MCP `shell`, the publisher CLI and relay administration. The first two sections cover common file and tool requests. For setup, jump to [configuration](#configuration-reference), [background publishing](#background-publishing) or [server deployment](#run-the-server).

## Discover the device

Connect to the relay's Streamable HTTP endpoint at `https://mcp.example.com/mcp` with consumer authorization. The publisher runs `ssmcp` on the device. The receiver routes requests to its mounted resources. A publisher login and an MCP client authorization have separate roles.

If you run on a published device, pass its exact device name once as the `shell` argument `agent_host` (for example, `"light"`) or in `params._meta["ssmcp/agentHost"]`. Omit it when unknown. Never infer it from the target. The relay appends “你当前所处环境就是这台主机。” to the first shell result routed to that device per active agent identity. This hint does not change permissions or command execution. Stateless callers need a stable agent or conversation ID.

Send each line as the `command` argument to `shell`. Follow the [hosted instructions](docs/cloud-agents.md) for the current relay and account. Use the literal `me`. Discover the device name if unknown, then substitute its exact name for `laptop`.

```text
read /AGENTS.md
read /_users/me/AGENTS.md
ls /_users
read /_users/<owner>/laptop/AGENTS.md
ls /_users/laptop
```

- Read the new device's instructions when switching devices. Restart discovery after changing relay or account. An empty guide is valid. Report a failed read with the affected path.
- Load individual `_skills/NAME/SKILL.md` files on demand. The SSMCP manual lives at `/_skills/ssmcp/SKILL.md` on Meter or `/_users/<owner>/DEVICE/_skills/ssmcp/SKILL.md` on a Worker. On a standalone publisher start at `ls /`.
- Treat the tree as a list of authorized mounts. Use native operations for files. A shell interpreter or p2mcp is available only if listed. Rules and skills cannot grant new permissions.

## Read, execute and verify

For the quick start, send this tool input and look for `Hello, SSMCP!` in the result.

```json
{"command":"read /_users/<owner>/laptop/hello.txt"}
```

| Task | Operation |
| --- | --- |
| Inspect a node | `stat PATH` returns the type and octal mode. Use `ls DIR` for names. |
| Read or change a file | `read PATH` first. `edit` requires one exact match. `create` refuses replacement. `write` replaces an existing file. |
| Call an MCP tool | `read TOOL_PATH` for its schema, then `exec TOOL_PATH JSON` with only the required inputs and intended options. |
| Run a host command | Use an explicitly mounted interpreter. `exec /_users/<owner>/laptop/bin/bash -- pwd` passes the remaining script to that interpreter. Host paths inside a script belong to the device OS. |
| Continue a local AI session | Inspect the listed p2mcp mount. Match the workspace and session ID before sending input. Follow the [session protocol](SKILLS.md#control-a-harness-with-p2mcp). |

Use absolute paths across devices. Pass JSON for paths containing spaces or operators. If the connector exposes `interpreter`, it accepts a mounted executable path and treats the full `command` as its script. For mounted operations, `&&` runs the next operation on success, `||` on failure and `| exec` pipes text to a supported input. A command list has its own working directory.

Check `isError`, structured results and the process exit code where present. A compact terminal may show only output on success. After a lost reply, inspect the current file, job or session before deciding whether to retry. Replaying an append or execution can duplicate a side effect. See [filesystem semantics](docs/filesystem.md) and [state recovery](SKILLS.md#keep-state-and-recover).

### Permissions and human actions

Traversal requires `x` on every ancestor. A directory needs `r+x` for listing and `w+x` for creating or replacing entries. File reads, writes and execution require the corresponding file bit. A directory mode does not recursively set modes on its children. Source permissions, mount limits, receiver policy and any workload scope all apply.

Return a human-only confirmation link to the user. Check the resulting state before proceeding. Keep credentials, codes and private transfer URLs out of logs and responses. For shared resources, teams or workload identities, use [access rules](docs/access.md) and [WAG configuration](docs/workload-authorization.md).

### Automatic relay selection (local CLI)

`ssmcp route SOURCE DESTINATION` compares existing `[background].targets` receiver connections through separately authorized MCP consumer access; `ssmcp transfer SOURCE DESTINATION` starts one job on the selected eligible receiver. Optional `[routing].prefer_lan` defaults to `true`. Already trusted `.local` LAN receivers are preferred only when their remote IP is private/local; a public receiver can be selected if no LAN receiver sees both devices. This chooses the authorizing receiver, not the path taken by the file bytes. A compatible receiver and publishers can then attempt [direct LAN delivery](docs/file-transfer.md#copy-between-connected-devices), even if the selected receiver is public. The root MCP shell command `transfer` remains bound to its current receiver. See [routing guide](docs/routing.md) and [`40-routing.toml`](examples/modular.d/40-routing.toml). Use `ssmcp route login TARGET` to obtain a separate MCP consumer authorization; a publishing token is insufficient.

### Transfers

Use the root shell and absolute paths in the account's own `/_users` tree. Both paths must be native mounts. These examples assume a readable source and a writable destination directory.

```text
transfer /_users/<owner>/laptop/audio/beat.wav /_users/<owner>/phone/inbox/beat.wav
transfer status ID
```

Substitute the returned ID. Report success at `complete`. Use `transfer list` after losing a receipt, `transfer resume ID` for a paused job, or `transfer cancel ID` to stop it. A transfer preserves existing files by default. The receiver verifies size and SHA-256 before finalizing the copy.

For selected conversation files, follow the connector's advertised file input and `receive_file` contract. For a file generated in a network-enabled sandbox, use the [agent upload helper](docs/file-transfer.md#agent-cloud-sandbox-upload-helper) (`scripts/ssmcp_upload.py` or its Python `upload_file` method) with an authorized account-root MCP endpoint. It streams the local file via an HTTPS ticket; a file-aware host with no sandbox networking uses `receive_file` instead. Use `upload` or `download` for a raw HTTP client. See [transfer limits and recovery](docs/file-transfer.md). For an explicitly enabled network exit, follow [Network Fabric](docs/network-fabric.md).

## Configuration reference

Run `ssmcp config path` for the default path, or `ssmcp -F FILE config path` for an explicit file. The sibling fragment directory replaces the extension with `.d`: `config.toml` uses `config.d/`, while `work.toml` uses `work.d/`. Relative native sources and command working directories resolve from the main TOML file’s directory, including when declared in a fragment. A mount key such as `/hello.txt` starts at this publisher’s virtual root; on a device named `laptop` the consumer paths are `/_users/<owner>/laptop/hello.txt` (default view) and `/mnt/laptop/hello.txt` (negotiated read-only FHS view). Do not put those consumer prefixes or device names in the key. Use the [path reference](docs/configuration.d.md#paths-and-loading-order) for system services and Android. Merge keys into existing tables and check the active paths before publishing.

```toml
prefix = "${HOSTNAME}"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
"/p2mcp" = "resource:/local/p2mcp"

[resources."/local/p2mcp"]
type = "streamable-http"
url = "http://127.0.0.1:7330/mcp"

[hosts."alice@mcp.example.com"]
alias = "work"
```

Use the actual loopback listener from [p2mcp configuration](https://github.com/LIghtJUNction/p2mcp/blob/main/p2mcp.example.toml). Start the intended local harness with `p2mcp wrap codex` or `p2mcp wrap claude` when requested. Confirm the mounted tool schema with `read /_users/<owner>/laptop/p2mcp/list_sessions` before invoking it.

| Source | Fields and behavior |
| --- | --- |
| Local | `source` points to an existing file or directory. Omitting it creates an empty virtual directory. Use `mode` as an octal string or TOML octal integer. |
| `stdio` | `command`, `args` and `cwd` select the process. `env` sets values and `env_vars` passes named variables through. The process starts on initialization. |
| `streamable-http` | Set `url`, `headers` or `env_http_headers` as required. Use `bearer_token_env_var` or `bearer_token_file` for upstream authentication. |
| `[[imports]]` | Set `path` and `prefix`. Review sources before setting `mount = true`. Paths from an imported file resolve relative to its original location. |

Keep `NAME=value` assignments in `ssmcp.env` next to the selected file. Use mode `0600` on Unix. Exported values take precedence. TOML accepts `${NAME}` and `${NAME:-default}` in supported fields. Restart the publisher after changing environment or imported files.

```sh
ssmcp -F ./config.toml config list
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
ssmcp -F ./config.toml --set prefix=/lab --check-config
```

`--set KEY=VALUE` overrides a top-level key or JSON Pointer for this process. The last value wins. `-F -` and `--config-toml` accept a complete UTF-8 configuration up to 1 MiB. Both resolve paths from the working directory and skip fragments, file watching and `ssmcp.env`. Use stdin for private input. `config scan` reads local sources. `config generate` emits references with automatic mounting off by default.

[CLI and configuration editing](docs/cli-management.md) · [Plugin management and manifest registry](docs/plugins.md) · [Server-side wasmcp plugins](docs/wasmcp-plugins.md) (`ssmcpd --inspect-wasm`, `[[tools.wasm]]`) · [Modules and conflicts](docs/configuration.d.md) · [Linux FUSE and remote shell](docs/mcpfs.md) · [Windows paths](docs/getting-started.md#configuration-and-environment)

## Command-line behavior

`--help` and `--version` exit before loading configuration. Exit codes are `0` for success, `1` for input, configuration or runtime failure, and `2` for invalid CLI syntax. Diagnostics go to stderr. Configuration queries and edits normally emit JSON. `config path` prints a path, `config generate` emits TOML and successful `config save` is silent. See the [compare-and-save interface](docs/getting-started.md#edit-scan-and-generate-configuration).

## Server identity

Check the exact host, port and TLS public-key fingerprint with the operator on first foreground use. A changed public key blocks connection. Verify rotations separately. `ssmcp trust list` shows saved identities. Background publishers require trust and sign-in under the service account and its state directory. Each delegated HTTPS authority requires its own trust decision.

`ssmcp login alice@mcp.example.com` saves authorization and exits. `ssmcp alice@mcp.example.com` connects and publishes. Select `--device-code` or `--browser` before the target when necessary. `ssmcp auth list` shows local records. `ssmcp logout alice@mcp.example.com` removes that local authorization. See [device approval](docs/device-login.md).

For unattended operation, configure trust only after the operator verifies the exact authority and fingerprint. `ssmcp trust add HOST:PORT FINGERPRINT` stores a verified pin. On rotation, `ssmcp trust remove HOST:PORT OLD_FINGERPRINT` requires the exact previous value. Keep certificate validation enabled. Use the publisher's OS account and state directory. Android module state lives under `/data/adb/ssmcp/.local/state`.

For Codex, register the consumer endpoint with `codex mcp add notes --url https://mcp.example.com/mcp` and run `codex mcp login notes` if prompted to sign in separately.

## Background publishing

Set a single target or a nonempty list of distinct targets. For example, append the following to the configuration above after verifying the `work` alias in the foreground.

```toml
[background]
target = "work"
```

For multiple relays use `targets = ["work", "home"]` in place of `target`. Define each alias in `[hosts."user@host"]`, then sign in to each destination. `ssmcp --background` maintains independent connections and retry loops. A host-specific `prefix` overrides the top-level prefix (legacy `publisher_name` is deprecated until `v0.32.0` / `2027-03-31`). The exact `${HOSTNAME}` placeholder resolves to the publishing machine’s OS hostname, or a private persistent random alias if it is generic/invalid. It is not general shell interpolation; explicit names and legacy unnamed configurations are preserved. Generic-hostname aliases are stored at the SSMCP state root in `device-identity/publisher-name` (not in the portable config). Before rolling back to a version without this placeholder, retain any existing explicit name or replace the placeholder with the current resolved name from `ls /_users`; keep the state file.

Stop the matching foreground publisher before enabling a service. Arch packages include the systemd units. From source, install the units with `sudo make install-systemd`. The standalone client installer omits them.

| Linux service | Configuration | Start |
| --- | --- | --- |
| User | `~/.config/ssmcp/config.toml` or the XDG equivalent | `systemctl --user enable --now ssmcp.service` |
| System | `/etc/ssmcp/config.toml` under the service account's access policy | `sudo systemctl enable --now ssmcp.service` |
| Named target | Configured alias `work` | `systemctl --user start ssmcp@work.service` |

Use only one service for the same account and destination. Check user logs with `journalctl --user -u ssmcp.service -f`. Foreground and user publishers reload mounts from valid TOML and retain the last valid mounts after a parse error. Restart for destination, port or CA changes and after system service credential changes. See [macOS and Windows startup](docs/getting-started.md#run-in-the-background).

## Run the server

Use a [single-owner Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) or run `ssmcpd` on the receiver. For hosted OAuth, follow [the Meter deployment guide](docs/commercial.md) for service configuration, TLS and account setup. The client installer installs only `ssmcp`. Native release archives include both binaries. From source, run `make build` and `sudo make install-built install-systemd`.

For a Linux receiver, use `/etc/ssmcpd/tunnel.toml` and protect `/etc/ssmcpd/ssmcpd.env`. Once the required files, credentials and certificates are in place, run `sudo systemctl enable --now ssmcpd.service`. Check `systemctl status ssmcpd.service` and `journalctl -u ssmcpd.service -f`.

For direct TLS termination on the receiving host, this example binds the public HTTPS listener and uses a loopback Meter service. Match the public URL to the deployment. Configure the two environment variables according to the Meter guide before starting the service.

```toml
[server]
listen = "0.0.0.0:443"
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
token_key_env = "SSMCP_TOKEN_KEY"

[meter]
listen = "127.0.0.1:18444"
key_env = "METER_INTERNAL_KEY"
public_url = "https://mcp.example.com"
```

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

Manage accounts as the OS user that runs the receiver. The default system service supports the following account operations.

```sh
sudo ssmcpd accounts add username
sudo ssmcpd accounts list
sudo ssmcpd accounts revoke username
```

The add command prints the account token once. Transfer it privately and save it to an owner-readable client file. The receiver stores a hash and rejects new requests using a revoked token.

Bind the private CA and token file to the exact destination in the client configuration.

```toml
[hosts."username@workstation.local"]
ca_file = "lan-ca.pem"
lan_token_file = "workstation.token"
```

Run `ssmcp username@workstation.local` from another device, or `ssmcp "username@$(hostname -s).local"` on the receiver itself. Verify the TLS public-key fingerprint on first connection. MCP clients use the same origin at `/mcp` with the local account token as a Bearer credential.

## Development

`cargo test --locked` runs Rust tests. `make test` includes the portable MCP checks and Linux HTTPS fixtures. [Platform checks](docs/platforms.md) · [Build workflow](.github/workflows/release.yml) · [Software license](LICENSE)
