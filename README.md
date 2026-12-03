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
[local]
port = 8080

[local.mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
"/mcp/search" = "http://127.0.0.1:4200/api/mcp"

[hosts."alice@server.example"]
alias = "dev"
server_port = 8443
port = 8080
token_env = "SSMCP_ALICE_TOKEN"

[hosts."alice@server.example".mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
```

- `ssmcp` starts the local daemon, which serves the `[local]` mounts on this machine.
- `ssmcp alice@server.example` and `ssmcp dev` both configure the local daemon to connect to the same remote profile. During the connection an MCP client on the server can use `http://127.0.0.1:8080/mcp/notes`.

Each mount maps one exact path to a loopback Streamable HTTP endpoint. Requests, authorization headers and streaming responses pass through to that service.

## Run the server

The source install above provides both `ssmcp` and `ssmcpd`. On the server, write this config to `/etc/ssmcpd/tunnel.toml` and run `ssmcpd`. Choose another file with `ssmcpd -F FILE`.

```toml
[server]
listen = "0.0.0.0:8443"
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"

[users.alice]
port = 8080
token_env = "SSMCP_ALICE_TOKEN"
```

Set the user's token environment variable to the same random value on the client and server. Use a distinct token of at least 32 characters per user. The server's `listen` is the HTTPS ingress. Each user's `port` listens on server loopback and must match the client config.

The tunnel uses WebSocket over TLS. The client validates the certificate and hostname, and `ssmcpd` validates the token. Use `ca_file` in the client's host profile for a private CA in PEM format. Other server processes can access loopback, so enable upstream authentication if they should have no access.

## Development

Run `cargo test --locked` for the Rust tests. `make test` also exercises both binaries end to end with real TLS using Python and OpenSSL test fixtures.

[SSHarness](https://github.com/LIghtJUNction/ssharness) is the separate project for terminal and development tools. It can be run as an upstream MCP service.

[MIT license](LICENSE)
