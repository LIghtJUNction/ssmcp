# SSMCP plugins

[简体中文](plugins.zh-CN.md) · [Plugin registry](../plugins/registry.json) · [Manifest JSON Schema](../plugins/manifest.schema.json) · [Server-side wasmcp plugins](wasmcp-plugins.md)

A plugin is a named, versioned SSMCP configuration fragment. It contributes its own mounts and local MCP resources to the existing publisher filesystem. Plugins use the same resource model and permissions as ordinary SSMCP configuration; there is no separate plugin process protocol.

## Plugin architecture at a glance

SSMCP separates extensibility into three distinct mechanisms with clear boundaries:

| Mechanism | Packaging and runtime | Specification and entry point | Isolation and boundary |
| --- | --- | --- | --- |
| **Publisher config plugins** (this guide) | Managed fragment `config.d/plugin-<id>.toml` (or `.toml.disabled`) on the publisher | Schema v1 ([manifest.schema.json](../plugins/manifest.schema.json)), bundled [registry.json](../plugins/registry.json) | Configuration-only: never installs packages or runs install scripts; `stdio` children run as the publisher user (unsandboxed) |
| **Server-side `wasmcp` plugins** | `[[tools.wasm]]` (`wasm32-wasip2` components) hosted inside `ssmcpd` | Schema v1 ([wasmcp-manifest.schema.json](../plugins/wasmcp-manifest.schema.json)) + WIT `wasmcp:mcp-v20251125/tools@0.1.1` | Default-deny Wasmtime sandbox (no host FS/network/env; bounded memory, fuel, timeout, concurrency, and SHA-256 pinning); see [Server-side wasmcp plugins](wasmcp-plugins.md) |
| **Local runtimes** | Platform-specific companion packages (e.g. Android `ssmcp-unix` Magisk/KernelSU module) | Read-only discovery via `ssmcp plugin runtimes` | Keeps native package-manager verification and updates; separate from the MCP manifest lifecycle |

## Plugin manager vocabulary

The manager distinguishes **MCP resources** (schema-1 managed fragments) from **local runtimes** (platform-specific companion packages, such as Android UNIX tools). Show the ID and manifest revision separately from the executable or companion version; use unknown when it cannot be verified. Configuration enabled means the reviewed fragment is enabled, not that its upstream service is running or the consumer has access.

Use one main lifecycle action per state: Install disabled configuration → Review and enable → Disable configuration. Review update and Remove configuration remain secondary; removal affects only the managed fragment. The UNIX runtime retains its existing package verification and separate settings, not the MCP manifest lifecycle. A displayed plugin or an enabled fragment does not grant a resource permission. Existing user authorization and revocation remain separate.

## Discover and install

```sh
ssmcp plugin search
ssmcp plugin search desktop
ssmcp plugin inspect p2mcp
ssmcp plugin install p2mcp
ssmcp plugin list
ssmcp plugin enable p2mcp --yes
```

`install` saves a disabled configuration fragment by default. Read the complete manifest with `inspect`, install or start its required software yourself, then explicitly enable it. For a reviewed plugin, `ssmcp plugin install p2mcp --enable` combines installation and enablement.

An enabled plugin can become reachable when an existing publisher reloads its configuration. A stdio server can start on initialization; a Streamable HTTP resource connects to its already running loopback server. Installation alone does not install packages, run scripts, sign in, connect to a relay, create a service, or start a harness.

## Official presets

The [registry](../plugins/registry.json) is bundled with SSMCP. Plugin versions are versions of the configuration manifests, not of the external software.

| Plugin ID | Mount | Resource | Prerequisite |
| --- | --- | --- | --- |
| `p2mcp` | `/p2mcp` | Streamable HTTP: `http://127.0.0.1:7330/mcp` | Running local [p2mcp](https://github.com/LIghtJUNction/p2mcp) with the default MCP listener |
| `desktop-commander` | `/desktop-commander` | stdio: `desktop-commander` | Reviewed [Desktop Commander local MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP) npm package installed and executable on the publisher's PATH |

### p2mcp

The default endpoint is specified in the upstream [p2mcp configuration](https://github.com/LIghtJUNction/p2mcp/blob/main/p2mcp.example.toml). Install using its [current release](https://github.com/LIghtJUNction/p2mcp/releases/latest) or existing distribution package. Start the service separately with `p2mcp` or an already configured user service. SSMCP does not launch Codex, Claude Code, or another harness merely by installing this plugin.

After installing and reviewing the preset:

```sh
ssmcp plugin enable p2mcp --yes
ssmcp shell 'ls /p2mcp'
```

The preset uses the default loopback listener without a bearer token. For a reviewed non-default port, use the typed setting (disable the plugin first):

```sh
ssmcp plugin disable p2mcp
ssmcp plugin config p2mcp
ssmcp plugin configure p2mcp port 7330 7399
ssmcp plugin inspect p2mcp
ssmcp plugin enable p2mcp --yes
```

Replace `7330` with the current port from `plugin config` and `7399` with the actual listener. The compare-and-set rejects stale edits and never enables a plugin. Registry updates preserve this reviewed port. If your server requires a token, configure the resource manually using the ordinary SSMCP [resource configuration reference](../README.ai.md#configuration-reference); plugin manifests do not contain credentials or token-file references. Do not expose the listener on a public address or disable a required token to fit this preset.

If p2mcp was previously added with `p2mcp install ssmcp`, review its host-specific `/p2mcp` mount and `/local/p2mcp` resource. The manager rejects conflicts without overwriting the old port or token environment reference, and does not adopt or delete the old configuration. Back up and review the listener and authentication before migrating; an authenticated legacy configuration may keep using ordinary mounts.

### Desktop Commander

The open-source [local MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP#install-in-other-clients) runs as a standard stdio server. Its [published npm package](https://www.npmjs.com/package/@wonderwhy-er/desktop-commander) provides the command `desktop-commander`. Check the package's Node.js requirement and install a reviewed release using its official instructions; for example, on a development machine with npm:

```sh
npm install --global @wonderwhy-er/desktop-commander
ssmcp plugin inspect desktop-commander
ssmcp plugin install desktop-commander
ssmcp plugin enable desktop-commander --yes
ssmcp shell 'ls /desktop-commander'
```

The npm command is a separate, voluntary installation step. SSMCP runs the installed executable directly, rather than downloading an npm dependency on publisher startup. Do not start the vendor's `remote` device mode: SSMCP only needs the local MCP server, not the Desktop Commander hosted relay.

On Windows, the npm executable is normally a `desktop-commander.cmd` shim. Before installation, obtain the preset JSON with `ssmcp plugin inspect desktop-commander --json`, save the output as UTF-8 JSON, change the embedded TOML `command` to `desktop-commander.cmd`, and install the local file. Windows services must see the executable on their own PATH. An equivalent native executable or approved absolute program path can be supplied in a local manifest.

Desktop Commander offers file and terminal tools that execute under the publisher's operating-system user. Only enable it for a trusted user and environment; mount paths are not a process sandbox. Its underlying commands can reach files outside a mount if the process has those privileges; stdio children also inherit the publisher process environment. A manifest without credentials does not make the program unable to read them.

## Manage plugins

| Command | Purpose |
| --- | --- |
| `ssmcp plugin search [QUERY]` | Search the embedded registry. |
| `ssmcp plugin list` | List managed installed plugins and their active/disabled state. |
| `ssmcp plugin inspect ID\|FILE` | Display the installed manifest by ID, otherwise a registry manifest or a local file. |
| `ssmcp plugin inspect ID --registry` | Preview bundled registry content, even when a different version is installed. |
| `ssmcp plugin inspect ID --update --fingerprint` | Preview the exact registry update, retaining reviewed typed settings. |
| `ssmcp plugin config ID [--registry]` | Typed safe settings, values, bounds and resource capabilities, without exposing raw commands or arguments. |
| `ssmcp plugin configure ID KEY OLD NEW` | Compare-and-set a supported setting of a disabled, reviewed plugin. |
| `ssmcp plugin install-reviewed ID FINGERPRINT` | Install disabled only if the reviewed SHA-256 fingerprint matches the current registry manifest. |
| `ssmcp plugin update-reviewed ID FINGERPRINT [--yes]` | Apply an exact reviewed update preview; explicitly confirm an active plugin update. |
| `ssmcp plugin runtimes` | Discover platform-specific runtime companions separately from MCP configuration. |
| `ssmcp plugin init ID` | Print a starter manifest; save and customize it yourself. |
| `ssmcp plugin publish FILE` | Print validated manifest JSON for a registry submission; no upload. |
| `ssmcp plugin validate FILE \| --registry-file REG` | Validate a local manifest or a full registry JSON file (optional `--registry-sha256`). |
| `ssmcp plugin install ID\|FILE [--enable]` | Install disabled by default, or explicitly enable on install. |
| `ssmcp plugin enable ID --yes` | Enable a previously reviewed plugin. |
| `ssmcp plugin enable-exact ID FINGERPRINT --yes` | Atomically enable only the exact installed user-reviewed manifest; unlike the registry-only reviewed action this also supports a locally imported manifest. |
| `ssmcp plugin disable ID` | Disable without deleting its configuration. |
| `ssmcp plugin update ID [FILE] [--yes]` | Replace with the bundled manifest (or a local manifest for the same ID); explicitly confirm changes to an enabled plugin with `--yes`. |
| `ssmcp plugin remove ID` | Remove the managed fragment, not its external program or data. |

### Omarchy plugin manager

Open SSMCP's bar panel and choose **Plugin manager**. The inventory combines the bundled registry with actual installed fragments; transport, external-runtime availability and platform runtime companions are shown separately. A preset installation does not install or start its external program. The currently reviewed settings schema exposes the p2mcp port while disabled. Review the exact manifest before enabling or updating; a changed fingerprint or stale setting is rejected and requires a fresh review. Cancel leaves the fragment unchanged. No third-party program or Android runtime is automatically installed from the desktop panel.

The configuration schema deliberately exposes only settings whose values can be constrained and reviewed, initially the p2mcp port. Arbitrary stdio commands, arguments and credential references are not editable through this interface. Android’s independent `ssmcp-unix` companion is a Magisk/KernelSU runtime module, not a normal MCP manifest: `plugin runtimes` reports its verified local state and module-manager update route when root access is available; non-root and other platforms report unavailable/unsupported rather than a fictitious installation.

Commands return JSON; `--json` is accepted explicitly. Use `ssmcp -F ./work.toml plugin ...` for a specific publisher or `ssmcp plugin ... --system` for the system publisher configuration (requires appropriate permissions). Check which publisher configuration is actually running before making changes.

Managed fragments live directly in [the selected configuration's `.d` directory](configuration.d.md). For example, `config.toml` uses `config.d/plugin-p2mcp.toml`; a disabled plugin uses `config.d/plugin-p2mcp.toml.disabled`. Plugin metadata is carried in the managed fragment itself. The normal fragment loader ignores disabled suffixes. Removing or disabling a plugin affects its published mounts, not the local process's other services or installed packages.

Normal config validation is still the final check:

```sh
ssmcp --check-config
ssmcp shell 'ls /p2mcp'
```

An enabled publisher's reload timing follows [ordinary fragment behavior](configuration.d.md#apply-changes); the command does not guarantee that a service whose config changed has already reloaded. Check the actual device mount using `ls /_users/<owner>` (legacy `ls /_users` is deprecated) and the selected device name.

## Develop a plugin

Start with a local manifest:

```sh
ssmcp plugin init notes > notes.json
```

A complete schema-version-1 manifest:

```json
{
  "schema_version": 1,
  "id": "notes",
  "name": "Notes MCP",
  "version": "1.0.0",
  "description": "Connect to an already running local notes service.",
  "homepage": "https://example.com/notes",
  "config": "[mounts]\n\"/notes\" = \"resource:/notes\"\n\n[resources.\"/notes\"]\ntype = \"streamable-http\"\nurl = \"http://127.0.0.1:4100/mcp\"\n"
}
```

Replace the demonstration homepage with your project's actual public source or documentation. The server in this example is not included in SSMCP; run a compatible service at that local address to use its tools.

The [JSON Schema](../plugins/manifest.schema.json) describes the manifest envelope. The CLI ([src/config/plugin.rs](../src/config/plugin.rs)) is authoritative, including byte-size and ownership checks, and validates the embedded TOML:

- `schema_version` is exactly `1`; `id` is a unique identifier of at most 64 characters, beginning with a lowercase ASCII letter and containing only lowercase ASCII letters, digits and hyphens (no final hyphen). It determines both the managed fragment name (`plugin-<id>.toml`) and the path root (`/<id>`).
- Required metadata fields are `name` (1–128 chars), `version` (1–64 chars of ASCII alphanumerics and `.` `-` `+`), `description` (1–4096 chars), and `homepage` (`https://` URL without credentials, ≤ 2048 chars); `author` and `license` are optional. `version` is a manifest revision, not an executable installation instruction.
- `config` is a complete TOML fragment (≤ 64 KiB; the full serialized fragment including its `# ssmcp-plugin-v1 <JSON>` header line must be ≤ 128 KiB). It may contain **only** nonempty `[mounts]` and `[resources]` top-level tables; all paths must stay within `/<id>` or its descendants, mounts must not overlap each other, and mounts must reference resources declared in the same manifest (`resource:/<id>...`) with every resource mounted.
- Only `type = "stdio"` (fields: `type`, `command`, `args`) and loopback `type = "streamable-http"` / `"http"` (fields: `type`, `url`) resources are permitted. Installation hooks, arbitrary local file or command mounts, relay/host settings, `env` / `env_vars` / `cwd` / `headers` / `bearer_token_*`, `${VAR}` environment interpolation, and control characters are rejected. For additional requirements, use explicitly reviewed ordinary publisher configuration.
- Managed fragments store `# ssmcp-plugin-v1 <JSON>` on line 1 and require caller ownership, private permissions (`0600`), no symlink, and a single hard link; if the TOML body is hand-edited so it no longer matches the header, the plugin manager refuses to overwrite it.
- A stdio command is not automatically trustworthy just because its manifest is valid. Review its origin, command arguments, and potential access. Any OS isolation must be configured separately.

```sh
ssmcp plugin validate notes.json
ssmcp plugin inspect notes.json
ssmcp plugin install notes.json
ssmcp plugin enable notes --yes
ssmcp plugin list
ssmcp shell 'ls /notes'
ssmcp plugin disable notes
```

This verifies the user's actual entry point without relying on an install script. If the notes server has a safe test tool, inspect its schema with `read /notes/TOOL` and use `exec /notes/TOOL JSON` only after choosing a harmless test input.

## Upload and register a plugin

Use `ssmcp plugin publish FILE > registry-entry.json` to prepare the validated JSON object to submit to the registry. This produces local output, not a network upload.

You can distribute a JSON manifest from your project's public repository or release. Users can download a reviewed copy and install it with `ssmcp plugin install ./your-plugin.json`. There is no anonymous upload endpoint or automatic remote execution.

To add a plugin to the official searchable registry:

1. Create and validate the local manifest; test its actual MCP tool discovery with a disposable publisher configuration.
2. Publish your project's source or documented MCP distribution and provide exact setup prerequisites, supported platforms, tool scope, and any account or permission requirements.
3. Open a pull request to [SSMCP](https://github.com/LIghtJUNction/ssmcp) adding the manifest object to [`plugins/registry.json`](../plugins/registry.json). Include reproducible commands and test evidence; do not include API keys, local credentials, generated executables or installation scripts. The ID must not collide with an existing plugin.
4. Registry-changing pull requests automatically run the Rust and plugin CLI checks. Maintainers review the manifest and its resource definitions before inclusion. The bundled registry becomes discoverable via `ssmcp plugin search` in a subsequent build/release.

To update your registered plugin, increment its manifest version and submit a reviewed change to the same registry object. Users may compare the updated registry manifest (`inspect ID --registry`) with their installed manifest (`inspect ID`), then run `ssmcp plugin update ID` with explicit confirmation where required. An embedded registry is a snapshot of the SSMCP build, not a live remote package manager; updating SSMCP obtains its new registry. Using a local JSON manifest is the path for new or independently distributed plugins.

[Registry](../plugins/registry.json) · [Manifest shape](../plugins/manifest.schema.json) · [Configuration fragments](configuration.d.md)


### Change the reviewed p2mcp local port

Disable the installed preset first, inspect it, and configure its port using
`ssmcp plugin configure-port p2mcp 7330 7399` (replace the numbers with the
observed and desired ports). This updates only the reviewed p2mcp managed
fragment, keeps it disabled and rejects stale/custom configurations. Review
the manifest and explicitly enable again. Android root Action offers this
same limited setting; advanced manifests are managed with the local CLI.


GUI review: `plugin inspect ID --fingerprint` returns the manifest and SHA-256 fingerprint together. Pass only the fingerprint to reviewed mutation commands; never place raw manifest contents or credentials in process arguments. Mutation diagnostics omit manifest content.
