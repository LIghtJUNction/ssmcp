# SSMCP

把本机的 MCP 服务挂载到指定 HTTP 路径，也可以通过 SSH 转发到服务器。

[English](README.md) · 简体中文

```sh
cargo install --path crates/ssmcp --locked
```

配置文件默认是 `~/.config/ssmcp/config.toml`。设置了 `XDG_CONFIG_HOME` 时，使用该目录下的 `ssmcp/config.toml`。也可以用 `ssmcp -F FILE` 指定文件。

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

- `ssmcp` 在本机开放 `[local]` 的挂载。本机 MCP 客户端可以访问 `http://127.0.0.1:8080/mcp/notes` 或 `http://127.0.0.1:8080/mcp/search`。
- `ssmcp alice@server` 和 `ssmcp dev` 使用同一组远端挂载。SSH 连接期间，**服务器上的 MCP 客户端**可以访问 `http://127.0.0.1:8080/mcp/notes`。

每条挂载将一个精确路径映射到本机回环上的 Streamable HTTP 服务，直接转发请求、鉴权头和流式响应。上游 OAuth 由服务单独配置。

远端模式沿用 OpenSSH 的配置与认证。服务器需要允许反向端口转发，并使用 `GatewayPorts no` 或 `clientspecified`，让转发端口只绑定回环地址。请使用信任的 SSH 服务器。如果需要限制服务器上的其他用户访问，请在上游 MCP 服务启用鉴权。[OpenSSH 手册](https://man.openbsd.org/ssh)

## SSHarness

[SSHarness](https://github.com/LIghtJUNction/ssharness) 在 Linux 上独立提供终端与开发工具的本地 MCP 服务。从它自己的仓库安装，再在工作目录启动。

```sh
cargo install --git https://github.com/LIghtJUNction/ssharness --locked --bin ssharness
ssharness local --listen 127.0.0.1:8765
```

MCP 客户端连接 SSHarness 显示的地址，再用一次性连接码授权。[SSHarness 本地使用指南](docs/local-mode.md)

[MIT 许可证](LICENSE)
