# SSMCP

SSMCP mounts and forwards MCP services. It ships two independent commands.

- `ssmcp` is a CLI that requests a publish session from the local daemon.
- `ssmcpd publish` runs the local publishing daemon. `ssmcpd` on the receiving host serves the account homepage and MCP over HTTPS.

Start the publishing daemon separately under your account. It uses a per-user Unix socket on Linux and macOS or a local named pipe on Windows. It stays running after a CLI session ends.

English · [简体中文](README.zh-CN.md)

```sh
cargo install --path . --locked
```

Create `~/.config/ssmcp/config.toml` or use `ssmcp -F FILE`. If `XDG_CONFIG_HOME` is set, SSMCP looks for `ssmcp/config.toml` there.

```toml
# Optional: uncomment to register resources from Codex and Claude Code.
# [[imports]]
# path = "~/.codex/config.toml"
# prefix = "/codex"
#
# [[imports]]
# path = "~/projects/demo/.mcp.json"
# prefix = "/cc"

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
# "/search" = "resource:/cc/search"

[hosts."alice@localhost"]
# Command alias: ssmcp dev selects this profile.
alias = "dev"
# Optional. Defaults to 443. Set this only if the receiving daemon uses another HTTPS port.
# server_port = 8443
# Environment variable in the local publishing daemon with Alice’s account token.
token_env = "SSMCP_ALICE_TOKEN"
# For a private CA, use a PEM file relative to this config file.
# ca_file = "certs/dev-ca.pem"

# Optional host routes. Matching paths override shared routes for this host.
# [hosts."alice@localhost".mounts]
# "/notes" = "resource:/codex/notes"
```

Start the local publishing daemon in its own terminal or user service. Set `SSMCP_ALICE_TOKEN` and any imported resource environment variables in the daemon’s environment.

```sh
ssmcpd publish
```

In another terminal, connect to the same receiving host with `ssmcp alice@localhost` or its alias `ssmcp dev`. To connect to another machine, change `localhost` in both the profile and the command. Every destination uses HTTPS and authenticates against the receiving `ssmcpd`.

While the publish session is active, use `https://localhost/mcp/notes` in your MCP client and provide Alice’s token as `Authorization: Bearer <token>`. The same URL resolves to a different mount when authenticated as another account. Sign in at `https://localhost/` to see your own mount directory.

On connection, the publisher shows its hostname, the local resource and the receiving endpoint.

```text
laptop resource /local/notes -> https://localhost/mcp/notes (alice)
```

Existing mount values such as `"/local/notes"` also work.

Imports and definitions register resources. For example, a server called `notes` imported with the `/codex` prefix becomes `/codex/notes`. Reference a resource from `[mounts]` or a host's `mounts` to expose it.

Imports read the TOML `mcp_servers` table or the JSON `mcpServers` and `servers` objects. Relative import paths resolve from the SSMCP config. Later imports replace resources with the same name, and explicitly defined resources take precedence. A host's mounts take precedence over shared mounts at the same path.

Loopback Streamable HTTP services run independently. Stdio subprocesses start per MCP session and are cleaned up when the session ends or the publishing daemon stops. Disconnected idle sessions expire after five minutes. Relative working directories resolve from the resource's source file, and the default is that file's directory.

## Run the server

The source install above provides both `ssmcp` and `ssmcpd`. On the destination host, write this config to `/etc/ssmcpd/tunnel.toml` and run `ssmcpd`. Choose another file with `ssmcpd -F FILE`.

```toml
[server]
# One HTTPS listener for the homepage, MCP requests, and tunnels.
listen = "0.0.0.0:443"
# PEM files for the TLS certificate chain and private key.
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# Server-only key used to sign and verify account tokens.
token_key_env = "SSMCP_TOKEN_KEY"
```

Generate the server key once with `openssl rand -hex 32`. Keep it in the server environment when running the daemon or issuing a token.

```sh
ssmcpd token alice
```

This issues a token for Alice valid for 30 days. Give it to Alice for the homepage login, the MCP client’s Bearer credential, and the publishing daemon’s `SSMCP_ALICE_TOKEN` environment variable. Issue tokens on demand using the same server configuration. Each account gets its own view of `/mcp` on that one HTTPS port.

The tunnel uses WebSocket over TLS. The publisher validates the certificate and hostname, including `localhost`. Use `ca_file` in the host profile for a private CA in PEM format.

## Development

Run `cargo test --locked` for the Rust tests. `make test` also exercises both binaries end to end with real TLS using Python and OpenSSL test fixtures.

[SSHarness](https://github.com/LIghtJUNction/ssharness) is the separate project for terminal and development tools. It can be run as an upstream MCP service.

[MIT license](LICENSE)
