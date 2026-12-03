# SSMCP

SSMCP is a command-line-only MCP mount and forwarding tool. It ships two standalone foreground processes.

- `ssmcp` is the CLI. It starts the adjacent `ssmcpd` executable and connects to it through a private pipe.
- `ssmcpd` owns all listeners, mounts, and HTTPS tunnels. It can also run independently on the receiving server.

You need both executables on the machine that runs `ssmcp`. Keep them in the same directory. The local daemon serves for the lifetime of the CLI invocation. The project ships no GUI, browser portal, or desktop or mobile app.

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

# Shared mounts map an exposed path to a resource name.
[mounts]
"/mcp/notes" = "/local/notes"
# "/mcp/search" = "/cc/search"

[hosts."alice@localhost"]
# Command alias: ssmcp dev selects this profile.
alias = "dev"
# HTTPS tunnel port on the receiving ssmcpd.
server_port = 8443
# MCP mount port on the destination; match the server's [users.alice].port.
port = 8080
# Environment variable with the token shared by the two ends.
token_env = "SSMCP_ALICE_TOKEN"
# For a private CA, use a PEM file relative to this config file.
# ca_file = "certs/dev-ca.pem"

# Optional host routes. Matching paths override shared routes for this host.
# [hosts."alice@localhost".mounts]
# "/mcp/notes" = "/codex/notes"
```

Connect to the same machine with `ssmcp alice@localhost` or its alias `ssmcp dev`. To connect to another machine, change `localhost` in both the profile and the command. Every destination uses HTTPS and authenticates against the receiving `ssmcpd`.

During the connection an MCP client on the destination can use `http://127.0.0.1:8080/mcp/notes`.

Imports and definitions register resources. For example, a server called `notes` imported with the `/codex` prefix becomes `/codex/notes`. Reference a resource from `[mounts]` or a host's `mounts` to expose it.

Imports read the TOML `mcp_servers` table or the JSON `mcpServers` and `servers` objects. Relative import paths resolve from the SSMCP config. Later imports replace resources with the same name, and explicitly defined resources take precedence. A host's mounts take precedence over shared mounts at the same path.

Loopback Streamable HTTP services run independently. Stdio subprocesses start per MCP session and are cleaned up when the session ends or the publishing daemon stops. Disconnected idle sessions expire after five minutes. Relative working directories resolve from the resource's source file, and the default is that file's directory.

## Run the server

The source install above provides both `ssmcp` and `ssmcpd`. On the destination host, write this config to `/etc/ssmcpd/tunnel.toml` and run `ssmcpd`. Choose another file with `ssmcpd -F FILE`.

```toml
[server]
# Listen for HTTPS tunnels on this address and port.
listen = "0.0.0.0:8443"
# PEM files for the TLS certificate chain and private key.
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"

[users.alice]
# Serve this user's mounts on 127.0.0.1:8080.
port = 8080
# Read the same token value as the client from this environment variable.
token_env = "SSMCP_ALICE_TOKEN"
```

Set the user's token environment variable to the same random value on the client and server. Use a distinct token of at least 32 characters per user. The server's `listen` is the HTTPS ingress. Each user's `port` listens on server loopback and must match the client config.

The tunnel uses WebSocket over TLS. The client validates the certificate and hostname, including `localhost`. `ssmcpd` validates the token. Use `ca_file` in the client's host profile for a private CA in PEM format. Other server processes can access loopback, so enable upstream authentication if they should have no access.

## Development

Run `cargo test --locked` for the Rust tests. `make test` also exercises both binaries end to end with real TLS using Python and OpenSSL test fixtures.

[SSHarness](https://github.com/LIghtJUNction/ssharness) is the separate project for terminal and development tools. It can be run as an upstream MCP service.

[MIT license](LICENSE)
