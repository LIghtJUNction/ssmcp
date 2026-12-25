# Login, logout, and atomic configuration commands

Each command has one job: login saves authorization, publishing opens a connection, logout clears local credentials, scan lists sources, and generate produces candidate configuration. Configuration, server trust, and login history have separate commands.

[简体中文](cli-management.zh-CN.md) · [Back to the README](../README.md)

## Everyday command index

Prefer one spelling per task. Run `ssmcp --help` to discover advanced or platform-specific options.

| Task | Command |
| --- | --- |
| First-time setup | `ssmcp setup` |
| Saved local account state | `ssmcp auth list` |
| Configuration location / validation | `ssmcp config path` / `ssmcp config validate` |
| Declared mounts / resources | `ssmcp mount list` / `ssmcp resource list` |
| Browse entries in an authorized filesystem | `ssmcp resource ls PATH` |
| Ordinary file transfer | [`ssmcp transfer`](routing.md) |
| Managed local plugins | `ssmcp plugin list` |

Use `login` and `logout` instead of repeating their grouped aliases. Prefer
`config unset` over its `remove` alias. `config validate` provides JSON;
`--check-config` remains available for readable validation. These existing
interfaces stay compatible. Local declarations and saved account state do
not prove that a device is online.

## A short working sequence

Replace `alice@receiver.example` with your connection name and receiver address. The first login still requires checking the server's public-key fingerprint and authorizing in a browser or on another signed-in device.

```sh
# Save authorization and return to the terminal.
ssmcp login alice@receiver.example

# Inspect saved identities and logout history on this machine.
ssmcp auth list

# Publish with the saved authorization. Ctrl-C ends this foreground publisher.
ssmcp alice@receiver.example
```

To remove this local authorization:

```sh
ssmcp logout alice@receiver.example
ssmcp auth list
```

The existing `ssmcp alice@receiver.example` command keeps its behavior: authorize when needed, then continue publishing. `ssmcp login` exits after saving authorization, so it can precede a separately started background service. Ending foreground publishing with Ctrl-C keeps the saved credentials.

## Authentication commands

| Command | Action |
| --- | --- |
| `ssmcp login alice@receiver.example` | Obtain or reuse authorization, save it, and exit. |
| `ssmcp login alice@receiver.example --device-code` | Select the device-code flow when new authorization is needed; existing valid credentials are reused. |
| `ssmcp login alice@receiver.example --browser` | Select a local browser callback when new authorization is needed. |
| `ssmcp auth list` | Read local saved identities and logout history without contacting a receiver. |
| `ssmcp auth list --json` | Return the same records as JSON. |
| `ssmcp logout alice@receiver.example` | Remove matching local OAuth credentials and retain history. |
| `ssmcp logout --id ID` | Select the complete record ID shown in the list. |
| `ssmcp logout --all` | Log out every local OAuth record, processing records individually. |
| `ssmcp auth forget alice@receiver.example` | Delete logged-out history; refuse a record that still contains credentials. |
| `ssmcp auth forget --id ID` | Delete logged-out history selected by its complete ID. |
| `ssmcp auth forget --all` | Delete all logged-out history; log out any records still containing credentials first. |

`auth login` and `auth logout` are the grouped forms of `login` and `logout`. Login, logout, and forget accept `--json`. Logout and forget require an explicit target, `--id ID`, or `--all`.

### Reading the list

The list describes local saved state. It does not check whether a device is online. A record can list several entry points that share one authorization.

| Field or status | Meaning |
| --- | --- |
| `saved` | Credentials exist locally and the access token has not reached its refresh window. |
| `refresh_required` | The access token has reached or is close to its refresh time; a subsequent login or publisher will attempt a refresh. |
| `logged_out` | Credentials were cleared; only history remains. |
| `unreadable` | This record could not be read or parsed. Its error is reported, other records are still listed, and the command returns nonzero. |
| `credential_present` | Whether the local record contains credentials. |
| `legacy: true` | An older record does not yet have readable target metadata. |
| `targets` | Recognized entry points and their `server_port` values. |
| `id` | The complete local record identifier accepted by `--id`. |
| `first_seen_at` | When this client first identified the record, in Unix seconds. |
| `last_login_at` | The last known new authorization time, or `null` when unknown. |
| `last_used_at` | Use recorded when the identity was established or updated; it is not a timestamp for every MCP request. |
| `logged_out_at` | The most recent local logout time, in Unix seconds. |

`refresh_required` does not report that the refresh token has failed. Publishing checks the actual server and authorization state.

Older credential files have hashed filenames without target metadata. A successful login or connection with the new client adds the entry-point information. Earlier login times stay unknown. Records awaiting identification appear as `legacy: target unknown` and can still be selected by complete ID or `--all`.

### What logout changes

Logout atomically removes the record's access token, refresh token, and client credential fields while retaining non-secret history. Repeating logout for an already logged-out record succeeds with `changed: false` in JSON.

Publishers supporting this mechanism check local authorization every 500 ms. After detecting logout, they close connections using that credential record. Other records in a publisher with multiple targets continue running. Entry points sharing the same resource and authorization server share a record, so logout affects those entry points together. A later login creates a new authorization generation; it does not revive the previous publisher process.

Processes started with an older client must be upgraded and restarted to recognize this logout mechanism. Logout manages credentials on this machine and does not call a server-side revocation endpoint. Browser accounts, other devices, configuration, and trusted server identities retain their state. LAN targets using `lan_token_file` do not use these OAuth commands, and logout does not remove that file.

Login records belong to the operating-system user and state directory running the command. `-F FILE` selects configuration, aliases, and ports; it does not select a different credential directory. Manage a system service's records in its corresponding environment when it uses a separate HOME or `XDG_STATE_HOME`.

## Maintain configuration from the command line

Inspect the selected path, then use the default configuration, a named file, or system configuration:

```sh
ssmcp config path
ssmcp config list
ssmcp -F ./work.toml config list
ssmcp config list --system
```

Place `-F FILE` before `config`. `--system` selects `/etc/ssmcp/config.toml` and requires the current user to have the necessary file permissions. Choose one of these selectors.

For `config list`, `get`, and `validate`, `-F FILE` requires that file to exist and be readable. `--system` accepts a main file (including an empty file), or a fragment-only configuration with at least one enabled regular `*.toml` file directly in `/etc/ssmcp/config.d`. If neither exists, these commands report that no system configuration was found. Hidden, disabled, and nested files do not count; malformed enabled fragments produce the usual parse error. Without either selector, an absent default configuration remains a valid empty configuration. `config path` only prints the selected path, and editing commands can still create new configuration files.

| Command | Output and behavior |
| --- | --- |
| `config path` | Print the selected main configuration path. |
| `config list` | JSON containing effective declared values, source files, and field origins. |
| `config get KEY` | Print one JSON value; fail if the key is absent. |
| `config add KEY VALUE` | Add a field; fail if it already exists. |
| `config set KEY VALUE` | Add or replace a field. |
| `config unset KEY` | Remove a field; an absent field succeeds with `changed: false`. |
| `config remove KEY` | The same operation as `unset`. |
| `config validate` | Validate the main file with its `.d` fragments and return JSON. |
| `--check-config` | Keep the existing validation entry point and readable source-file output. |

`list` includes explicitly configured values without filling in defaults. `list` and `get` return actual configuration values, including secrets a user placed in configuration; avoid posting complete output in a public issue.

### Add a target alias and change individual fields

```sh
ssmcp config add /hosts/alice@receiver.example/alias work --string
ssmcp config set prefix /laptop --string
ssmcp config set /background/target work --string
ssmcp config get /hosts/alice@receiver.example
ssmcp config validate

ssmcp login work
ssmcp work
```

`--string` treats the argument as a string. Without it, the value is a TOML literal, such as an integer, boolean, array, or inline table:

```sh
ssmcp config set /hosts/alice@receiver.example/server_port 8443
ssmcp config set /background/target work --string
ssmcp config unset /background/target
ssmcp config set /background/targets '["work", "bob@other.example"]'
```

When switching from one background target to several, remove `target` before setting `targets`. Each operation satisfies the configuration constraints. Arrays are replaced as a whole; array-index edits are not supported.

A `KEY` is a top-level name or a JSON pointer. Slashes separate levels; escape a slash within a key as `~1` and a tilde as `~0`. The mount path `/notes`, for example, has the key `/mounts/~1notes`:

```sh
ssmcp config add /mounts/~1notes /srv/notes --string \
  --fragment 20-notes.toml
ssmcp config set /mounts/~1notes /srv/shared-notes --string
ssmcp config unset /mounts/~1notes
```

The `~1` spelling belongs only to the configuration editor’s JSON Pointer. The TOML key is still `"/notes"` under `[mounts]`, and the mount-specific command uses the literal path (`ssmcp mount show /notes`). A nested mount key such as `/notes/archive` uses `/mounts/~1notes~1archive` only when addressing the configuration field.

Replace example paths with your actual directories. New fields go into the main file by default; `--fragment 20-notes.toml` selects a file in the main file's `.d` directory. Existing fields are edited in their unique source file, preserving other fragments and existing comments. An explicit fragment that differs from the field's source produces an error naming the owner. Edit individual leaf fields when a table spans multiple files.

Changes are validated as a combined configuration before being saved. Mount edits follow the existing reload rules. Connection settings such as target, port, CA, or publisher name require a publisher restart. See [modular configuration](configuration.d.md).

## Manage mounts and resources

Since v0.30.25, the built-in relay cloud context and virtual `/_skills`, `/AGENTS.md`, and `/SKILLS.md` paths have been removed. Roots expose only mounted resources, and users may freely mount their own `/AGENTS.md` or `/SKILLS.md` files. Top-level paths beginning with `/_` remain reserved for server-side mounts.

```sh
ssmcp mount list
ssmcp mount add /notes /srv/notes --mode 0500 --fragment 20-notes.toml
ssmcp mount show /notes
ssmcp mount set /notes /srv/new-notes
ssmcp mount set /notes --mode 0700
ssmcp mount remove /notes

ssmcp resource list
ssmcp resource add /local/example '{ command = "/usr/local/bin/example", args = ["--stdio"] }'
ssmcp mount add /example resource:/local/example
ssmcp resource show /local/example
ssmcp mount remove /example
ssmcp resource remove /local/example
```

Replace the example paths with your own. Output is JSON. Add is create-only;
set and remove require an existing declaration. Mount set changes only the
supplied source and/or mode, including for legacy string declarations; new
mounts default to owner-only `0700`. A read-only declaration such as `0500`
has no write bits; actual access is still subject to filesystem and receiver
permissions. Empty source declares a virtual directory.

Mount list includes shared and host-scoped declarations; use
`--host ALIAS|USER@HOST` to list shared and one host. Show and mutations address
the shared scope by default or exactly the selected host with `--host`.
Imports are read locally for names and marked non-editable; modify the
original imported file to change them. Source files and editable/temporary
flags help locate declarations. Resource list/show omit command arguments,
environment, headers, URLs and credentials. Resource set replaces the complete
inline TOML declaration, and removal fails while a configured mount refers to
it. The imported entry's `import_source` identifies the configuration to edit.
Add fails if unavailable imports prevent checking name collisions. Keep secrets
in config files or environment references rather than passing them as CLI arguments.

Use `ssmcp -F FILE mount ...` or `ssmcp resource ... --system` to select a
persistent config; `--fragment NAME.toml` explicitly chooses a drop-in for a
new entry or its existing source. The same atomic, locked, validated editing
used by `config` preserves unrelated fields, comments and fragments.
Management never signs in, starts a provider, publishes or restarts the
service. A running publisher can reload via its existing configuration watcher.

```sh
ssmcp resource ls /notes
ssmcp resource ls /notes --target work
ssmcp resource ls /_users/<owner>/device --remote https://receiver.example/mcp --token-env MCP_TOKEN
```

Unlike declaration enumeration, `resource ls PATH` lists one level of actual
entries through the existing filesystem shell, with the same access checks.
Selecting an MCP resource may start its already-configured provider; selecting
a remote endpoint requires existing consumer authorization. No additional
network access is inferred from configuration listing. `resource ls` without
a path is an alias of `resource list`. Existing `ssmcp mount DIRECTORY` still
exposes the FUSE filesystem on Linux; use `./list` for a directory named list.

## Scan existing MCP configuration

Scanning reads known local files and reports their names, paths, server counts, and errors. It does not probe the network, run MCP programs, or write SSMCP configuration.

```sh
ssmcp config scan
ssmcp config scan ~/.codex/config.toml /path/to/mcp.json
```

Without path arguments, the command checks these locations for the current operating-system user and skips missing files:

| Source name | Default path |
| --- | --- |
| `codex` | `~/.codex/config.toml` |
| `claude` | `~/.claude.json` |
| `pi` | `~/.pi/agent/mcp.json` |
| `pi-adapter` | `~/.pi/agent/mcp-adapter.json` |
| `gemini` | `~/.gemini/settings.json` |
| `cursor` | `~/.cursor/mcp.json` |
| `shared` | `~/.config/mcp/mcp.json` |

The parser uses the existing import formats: TOML `mcp_servers`, and JSON `mcpServers` or `servers`. Results include counts and source information without returning server configuration, tokens, or environment-variable contents. A failed file scan is reported in that item's `error` field; scripts should inspect individual results as well as the command exit code.

## Generate a candidate, then run with it

Scan and choose a source before generating a separate file. This example explicitly selects Codex and uses `--mount` to publish its imported servers under the `/codex` prefix:

```sh
ssmcp config scan
ssmcp config generate --source codex --mount \
  --target alice@receiver.example --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp -F ./candidate.toml config list

ssmcp -F ./candidate.toml login alice@receiver.example
ssmcp -F ./candidate.toml --background
```

`generate` writes `[[imports]]` references using absolute source paths. It does not copy source credentials. Omitting `--mount` writes `mount = false`: imported services are registered as resources and need an explicit mount or enabled automatic mounting before publication. `--target` only writes the background target; it does not log in or start a service.

Repeat `--source` to choose several sources, or provide a file path:

```sh
ssmcp config generate --source codex --source claude
ssmcp config generate --source /path/to/mcp.json --output ./candidate.toml
```

Without `--source`, the generator checks all known locations, skips invalid sources, and reports those skips on stderr. An invalid explicitly selected source causes an error. Without `--output`, TOML is written to stdout. With `--output`, the candidate is validated and atomically created. Replacing an existing file requires `--force`:

```sh
ssmcp config generate --source codex --mount \
  --target alice@receiver.example --output ./candidate.toml --force
```

`--force` replaces the selected file's complete contents, which is useful for deliberately regenerating a candidate. Use `add`, `set`, and `unset` to maintain an existing configuration and preserve its modules. Shell redirection with `>` truncates its destination first; prefer `--output` when saving a candidate instead of redirecting into an active configuration.

## Script output and atomicity

Authentication commands return structured results with `--json`. Configuration queries, edits, validation, and scanning emit JSON by default and accept `--json`; `config path` prints a path and `config generate` prints TOML. Diagnostics go to stderr. The existing `config read/save/tree/mount/resource` editor interfaces remain available; `save` accepts a JSON request and has no stdout output on success.

```sh
ssmcp auth list --json
ssmcp logout work --json
ssmcp config get prefix
ssmcp config set prefix /laptop --string --json
```

| Exit code | Meaning |
| --- | --- |
| `0` | The operation completed, including an idempotent no-change result. |
| `1` | A configuration, file, authorization, or runtime failure. |
| `2` | Invalid command usage, such as missing arguments or an unknown option. |
| `130` | Standalone login was interrupted while waiting for authorization. |

A configuration edit locks and reads the current state, changes one target file, validates the combined configuration, and writes a temporary file in the same directory before syncing and atomically replacing it. Concurrent CLI edits serialize through the lock. Validation failure leaves the candidate out of the live file.

Each credential record also uses a stable lock and atomic replacement. `logout --all` processes records individually and reports their results, reporting bad records individually and continuing with the others. It returns nonzero if any operation fails. Successful records have already changed; there is no transaction that rolls back all records together. Logout and history deletion remain separate commands.

Additional help:

```sh
ssmcp --help
ssmcp auth --help
ssmcp config --help
```


## Diagnostics (`doctor`)

Check local SSMCP version, platform, active configuration validity, background targets, and mount/conflict counts without connecting:

```sh
ssmcp doctor
ssmcp [-F FILE] doctor --json
```

## Native updates

Use the executable's own `update` command on manually installed Linux, macOS and Windows binaries. Both components have the same interface:

| Command | Action |
| --- | --- |
| `ssmcp update --check` | Download and validate the latest candidate without replacing the installed executable. |
| `ssmcp update` | Install the latest verified stable client. |
| `ssmcpd update` | Install the latest verified stable receiver. |
| `ssmcpd update --version v0.29.2` | Choose an exact release, allowing an intentional downgrade. |
| `ssmcp update --rollback` | Restore the saved previous client offline; for the receiver use `ssmcpd update --rollback`. |
| `ssmcpd update --dir /usr/local/bin` | Explicitly select an existing manual installation directory rather than the running CLI's location. |

The updater uses the embedded official installer and the release's SHA256SUMS (fetched from GitHub, never from a mirror), validates the executable identity/version, and stages on the target filesystem. A per-component lock rejects competing updaters. An unchanged binary is a no-op; implicit downgrades are refused. Failed downloads never replace the installed binary. One previous executable is retained, not an accumulating per-release history. A successful rollback restores the saved image without downloading anything; it does not toggle versions.

On Unix the public executable path is atomically replaced; a process that already loaded it remains running with its old image. On Windows the updater renames the previous executable before publishing the replacement; it may keep one retired executable until the old process exits. If Windows interrupts the rename sequence, restore the retained retired executable before relaunching. Check requires permission to stage in the destination directory.

Updates do not modify configuration, authorization or server trust, and do not restart services automatically. A single receiver cannot transfer its in-memory MCP sessions or running commands to a new process; activate one relay at a time with another route available, verify new connections and only then move to the next relay. A running publisher needs a restart to use the new binary; new requests on another independent route may continue, but outstanding commands on the stopped process cannot be assumed to resume. Do not restart the only relay or publisher that carries the maintenance session. Check the real process version after restarting, not just the on-disk CLI version.

Use the package manager for installations that it owns (the implicit /usr/bin update is refused). Use Magisk/KernelSU for Android modules. For first-time receiver installation from the public installer, select `--component ssmcpd` in install.sh or `-Component ssmcpd` in install.ps1.

### Before restarting a systemd service

A restart can close applications launched through a mounted shell, even after the shell disconnects. Check the service's process tree on the device. Choose the command for the service you use and substitute its actual unit name.

```sh
# System service
systemd-cgls --no-pager --unit=ssmcp.service
# User service
systemd-cgls --no-pager --user-unit=ssmcp.service
```

Save open work and let active jobs finish before restarting. For a job that must survive a publisher restart, launch it under its own service or from a separate local session. Keep a second way to reach the device and confirm the first connection works again before restarting another relay.

## `wasmcp` 插件检查

- `ssmcpd --inspect-wasm <path.wasm> [--json]`: Validate a `wasmcp` WebAssembly Component in the default-deny sandbox, compute its SHA-256 digest, list exported MCP tools, and emit a `[[tools.wasm]]` snippet ([wasmcp guide](wasmcp-plugins.md)).
