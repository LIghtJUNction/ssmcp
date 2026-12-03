# SSMCP

Mount local MCP services at HTTP paths and forward them over SSH.

English · [简体中文](README.zh-CN.md)

```sh
cargo install --path crates/ssmcp --locked
```

Create `~/.config/ssmcp/config.toml` or use `ssmcp -F FILE`. If `XDG_CONFIG_HOME` is set, SSMCP looks for `ssmcp/config.toml` there.

```toml
[local]
port = 8080

[local.mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
"/mcp/search" = "http://127.0.0.1:4200/api/mcp"

[hosts."alice@server"]
alias = "dev"
port = 8080

[hosts."alice@server".mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
```

- `ssmcp` serves `[local]` on this machine. An MCP client can connect to `http://127.0.0.1:8080/mcp/notes` or `http://127.0.0.1:8080/mcp/search`.
- `ssmcp alice@server` and `ssmcp dev` forward the configured mounts to the SSH server. An MCP client running **on that server** can connect to `http://127.0.0.1:8080/mcp/notes` while the tunnel is open.

Each mount is an exact path to a loopback Streamable HTTP endpoint. Requests, authorization headers and streaming responses pass through to that endpoint. Configure any upstream OAuth separately with the service.

Remote mode uses OpenSSH and its regular SSH configuration. The server must permit remote port forwarding and use `GatewayPorts no` or `clientspecified` to keep the forwarded listener on loopback. Use a trusted SSH server and enable upstream authentication if other users on the server should have no access. [OpenSSH manual](https://man.openbsd.org/ssh)

## SSHarness

[SSHarness](https://github.com/LIghtJUNction/ssharness) provides terminal and development tools as a separate local MCP service on Linux. Install it from its own repository and start it in your workspace.

```sh
cargo install --git https://github.com/LIghtJUNction/ssharness --locked --bin ssharness
ssharness local --listen 127.0.0.1:8765
```

Connect your MCP client to the address shown by SSHarness and authorize it with the one-time code. [SSHarness local setup](docs/local-mode.md)

[MIT license](LICENSE)
