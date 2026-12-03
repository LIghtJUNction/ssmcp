# SSMCP

把本机的 MCP 服务挂载到指定 HTTP 路径，也可以通过 HTTPS 转发到服务器。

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

[hosts."alice@server.example"]
alias = "dev"
server_port = 8443
port = 8080
token_env = "SSMCP_ALICE_TOKEN"

[hosts."alice@server.example".mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
```

- `ssmcp` 在本机提供 `[local]` 的挂载。
- `ssmcp alice@server.example` 和 `ssmcp dev` 使用同一组远端挂载。连接期间，服务器上的 MCP 客户端访问 `http://127.0.0.1:8080/mcp/notes`。

每条挂载把一个精确路径映射到本地 Streamable HTTP 端点。请求、鉴权头和流式响应会传给对应的服务。

## 运行服务器

上面的命令会从源码安装 `ssmcp` 和 `ssmcpd`。在服务器上把以下内容写入 `/etc/ssmcpd/tunnel.toml`，然后运行 `ssmcpd`。也可以用 `ssmcpd -F FILE` 指定配置文件。

```toml
[server]
listen = "0.0.0.0:8443"
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"

[users.alice]
port = 8080
token_env = "SSMCP_ALICE_TOKEN"
```

在客户端和服务器上，为同一用户的令牌环境变量设置同一个随机值。每个用户使用独立的令牌，至少 32 个字符。服务器的 `listen` 是 HTTPS 连接入口，用户的 `port` 只监听服务器回环地址，且必须与客户端配置一致。

连接使用 TLS 上的 WebSocket。客户端校验服务器证书和域名，`ssmcpd` 验证令牌。自建 CA 可以在主机配置中用 `ca_file` 指定 PEM 文件。服务器上的其他进程仍可访问回环端口，需要限制其访问时，在上游 MCP 服务启用鉴权。

## SSHarness

[SSHarness](https://github.com/LIghtJUNction/ssharness) 在 Linux 上独立提供终端与开发工具的本地 MCP 服务。从它自己的仓库安装，再在工作目录启动。

```sh
cargo install --git https://github.com/LIghtJUNction/ssharness --locked --bin ssharness
ssharness local --listen 127.0.0.1:8765
```

MCP 客户端连接 SSHarness 显示的地址，再用一次性连接码授权。[SSHarness 本地使用指南](docs/local-mode.md)

[MIT 许可证](LICENSE)
