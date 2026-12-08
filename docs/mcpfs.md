# Local MCP filesystem

On Linux, SSMCP can expose the selected publisher's MCP routes as an OpenAI mcpfs filesystem while continuing to forward them to ssmcpd. The filesystem implementation and tool helper are built into `ssmcp`.

## Enable a directory

Add this top-level table to the publisher's `config.toml`:

```toml
[mcpfs]
directory = "~/MCP"
```

Start the publisher with its usual destination:

```sh
ssmcp your-name@mcp.example.com
```

The host needs `/dev/fuse`, FUSE 3's `fusermount3`, and Bash. On Arch Linux the runtime packages are `fuse3` and `bash`; on Debian/Ubuntu they are `fuse3` and `bash`. SSMCP creates a missing mount directory. Relative paths resolve beside the TOML file, and `~/` resolves under the publishing account's home. The mount directory must be empty and cannot already be a mount or a final-component symlink.

When `[background]` has multiple destinations, select the route set explicitly:

```toml
[background]
targets = ["standalone", "api"]

[mcpfs]
directory = "~/MCP"
target = "standalone"

[hosts."your-name@mcp.example.com"]
alias = "standalone"

[hosts."your-name@api.example.com"]
alias = "api"
```

`target` accepts the same alias or `user@host` as the publisher. This creates one local filesystem for the selected destination, including its host-specific mounts, while both destinations continue publishing.

## Use mounted tools and resources

Each MCP, CLI, or individual skill mount becomes a named server directory. `/notes` becomes `notes/`; nested `/team/notes` becomes `team%3Anotes/`; an MCP mounted at `/` becomes `root%3A/`. mcpfs also provides merged `tools/`, `resources/`, and `skills/` directories when those entries are advertised.

For a server mounted as `/notes` that advertises a tool called `search`:

```sh
ls ~/MCP/notes/tools
~/MCP/notes/tools/search --help
~/MCP/notes/tools/search --query "project notes"
```

Resource files can be read with `cat`, `head`, or other ordinary filesystem tools. SSMCP's native `file:` and `dir:` mounts retain their existing MCP access; mcpfs projects MCP catalogs, rather than duplicating those native directories.

The filesystem is read-only. Executing a tool sends an MCP request, and the publisher's existing `read_only` restriction still controls whether that tool may run. Local mcpfs and remote clients share route definitions and permission checks; stdio sessions remain isolated per MCP client.

## Lifecycle

Saving the publisher TOML refreshes the routes and remounts the filesystem. Changing `directory` moves the mount. Changing `target` transfers the local mount after the previous target has released it. Removing `[mcpfs]` unmounts it. Normal publisher shutdown also unmounts it. A manual `fusermount3 -u -- ~/MCP` is detected and logged; change and save the configuration or restart the publisher to remount.

Discovery runs when the filesystem mounts. Tool names and schemas refresh on remount. A discovery or FUSE error is reported in the publisher log while HTTPS forwarding continues. Directory contents are preserved when a requested mount cannot be created.

Tool calls and resource reads have a 300-second deadline. A stdio session reclaimed after inactivity can be initialized again on its next filesystem request. The private local bridge listens on loopback, requires a fresh in-memory bearer token, and exposes only the chosen MCP routes.

## Implementation and verification

The vendored implementation comes from [OpenAI mcpfs](https://github.com/openai/mcpfs), commit `48b359f59fb58b7d679594d42dadaa205fd2e62c`. Its Apache-2.0 license, notice, and integration changes are recorded in `vendor/mcpfs/`. The Linux FUSE adapter is in `src/client/mcpfs/fuse.rs`.

The end-to-end test uses a temporary certificate, a local ssmcpd, a fixture MCP server, and real FUSE mounts:

```sh
cargo test --locked --lib
cargo build --locked --bins
python3 tests/mcpfs.py --bin-dir /path/to/cargo/debug
```

It covers resources, executable tools and their help, calls longer than five seconds, error propagation, read-only mounts, simultaneous TLS forwarding, expired sessions, directory changes, disable/re-enable, nonempty-directory preservation, two-way background target handoff, and shutdown cleanup.

The dated [validation record](validation/mcpfs-2026-12-08.json) includes the source commit, commands, environment and binary hashes.
