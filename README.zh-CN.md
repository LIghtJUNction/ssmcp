# SSMCP

SSMCP 用来挂载和转发 MCP 服务，提供两个独立命令。

- `ssmcp` 是命令行客户端，向本机 daemon 请求发布会话。
- `ssmcpd publish` 运行本机发布 daemon。接收端运行 `ssmcpd`，通过 HTTPS 提供账号首页和 MCP。

用自己的账号独立启动本机发布 daemon。Linux 和 macOS 使用当前用户的 Unix socket，Windows 使用本机命名管道。CLI 会话退出后，daemon 继续运行。

[English](README.md) · 简体中文

```sh
cargo install --path . --locked
```

配置文件默认是 `~/.config/ssmcp/config.toml`。设置了 `XDG_CONFIG_HOME` 时，使用该目录下的 `ssmcp/config.toml`。也可以用 `ssmcp -F FILE` 指定文件。

```toml
# 可选：取消注释，登记 Codex 或 Claude Code 配置中的资源。
# [[imports]]
# path = "~/.codex/config.toml"
# prefix = "/codex"
#
# [[imports]]
# path = "~/projects/demo/.mcp.json"
# prefix = "/cc"

# 定义本机的 HTTP MCP 服务，资源名为 /local/notes。
[resources."/local/notes"]
url = "http://127.0.0.1:4100/mcp"

# 也可以定义 stdio 服务，首次 MCP 初始化才会启动进程。
# [resources."/local/tools"]
# command = "python3"
# args = ["notes_server.py"]
# cwd = "./tools"

# 左边是接收端账号 MCP 根下的路径，/notes 的访问地址是 /mcp/notes。
# 右边引用发布机器的资源，格式为 resource:<资源名>。
# 左边写 "/" 可以直接挂到 /mcp。
[mounts]
"/notes" = "resource:/local/notes"
# "/search" = "resource:/cc/search"

[hosts."alice@localhost"]
# 命令别名，ssmcp dev 等同于 ssmcp alice@localhost。
alias = "dev"
# 目标 ssmcpd 的 HTTPS 端口，省略时用 443。
server_port = 8443
# 本机发布 daemon 中存放 Alice 账号令牌的环境变量。
token_env = "SSMCP_ALICE_TOKEN"
# 使用私有 CA 时指定 PEM 文件，相对路径以当前配置文件为基准。
# ca_file = "certs/dev-ca.pem"

# 可选，只对这个主机追加挂载，或用同名路径覆盖全局挂载。
# [hosts."alice@localhost".mounts]
# "/notes" = "resource:/codex/notes"
```

在单独的终端或用户服务中启动本机发布 daemon。把 `SSMCP_ALICE_TOKEN` 和导入资源需要的环境变量设在 daemon 的运行环境里。

```sh
ssmcpd publish
```

在另一个终端，同机访问用 `ssmcp alice@localhost`，也可以用别名 `ssmcp dev`。访问其他机器时，把配置和命令里的 `localhost` 换成目标主机名。两者都连接目标主机上运行的 `ssmcpd`，走同一套 HTTPS 隧道和认证。

发布会话在线时，MCP 客户端连接 `https://localhost:8443/mcp/notes`，并通过 `Authorization: Bearer <token>` 提供 Alice 的账号令牌。其他账号访问相同 URL 时，只会访问自己挂载的服务。登录 `https://localhost:8443/` 可以查看自己的挂载目录。

连接成功后会显示发布机器的 hostname、本机资源和接收地址。

```text
laptop resource /local/notes -> https://localhost:8443/mcp/notes (alice)
```

旧配置里的 `"/local/notes"` 也可以继续使用。

导入和定义只登记资源。比如 Codex 中叫 `notes` 的服务，使用前缀 `/codex` 后，资源名是 `/codex/notes`。在 `[mounts]` 或主机的 `mounts` 里引用它，才会提供相应的 MCP 访问路径。

导入支持 TOML 的 `mcp_servers` 表，以及 JSON 的 `mcpServers` 和 `servers` 对象。相对导入路径以 SSMCP 配置文件为基准。相同资源名按导入顺序取最后一份，手写资源优先。主机自己的挂载覆盖同路径的全局挂载。

回环 Streamable HTTP 服务由上游自行运行。stdio 服务按 MCP 会话启动，客户端结束会话或发布端进程退出时回收。已断开且空闲的会话在五分钟后回收。stdio 的相对工作目录以定义所在的文件为基准，未指定 `cwd` 时使用文件所在目录。

## 运行服务器

上面的命令会从源码安装 `ssmcp` 和 `ssmcpd`。在目标主机上把以下内容写入 `/etc/ssmcpd/tunnel.toml`，然后运行 `ssmcpd`。也可以用 `ssmcpd -F FILE` 指定配置文件。

```toml
[server]
# 账号首页、MCP 请求和发布隧道共用这一个 HTTPS 监听地址。
listen = "0.0.0.0:8443"
# TLS 证书链和私钥的 PEM 文件路径。
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# 服务端签发和验证账号令牌的密钥，存放在这个环境变量中。
token_key_env = "SSMCP_TOKEN_KEY"
```

用 `openssl rand -hex 32` 生成一次服务端密钥。启动服务或签发令牌时，从服务器环境读取这把密钥。

```sh
ssmcpd token alice
```

这条命令签发一个有效期为 30 天的 Alice 账号令牌。Alice 可以用它登录首页、配置 MCP 客户端的 Bearer 凭据，也可以将它放入发布 daemon 的 `SSMCP_ALICE_TOKEN` 环境变量。所有账号共用同一份服务端配置和一个 HTTPS 端口。登录后，`/mcp` 就是各自的 MCP 根。

连接使用 TLS 上的 WebSocket。发布端校验目标主机的证书和主机名，包括 `localhost`。自建 CA 可以在主机配置中用 `ca_file` 指定 PEM 文件。

## 开发验证

`cargo test --locked` 运行 Rust 测试。`make test` 还会使用 Python 和 OpenSSL 测试夹具，启动两个程序验证真实 TLS 转发。

[SSHarness](https://github.com/LIghtJUNction/ssharness) 是独立的终端与开发工具项目，可以作为上游 MCP 服务使用。

[MIT 许可证](LICENSE)
