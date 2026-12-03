# SSMCP

SSMCP 用来挂载和转发 MCP 服务，提供两个独立命令。

- `ssmcp` 读取本机资源，并直接通过 HTTPS 发布到目标机器。
- `ssmcpd` 在接收端独立运行，提供账号首页和 MCP 挂载入口。

[English](README.md) · 简体中文

```sh
cargo install --path . --locked
```

[GitHub Releases](https://github.com/LIghtJUNction/ssmcp/releases/latest) 提供 Linux、macOS 和 Windows 二进制、客户端安装脚本、Arch 打包文件和 arm64 Android 的纯配置 Magisk 模块。Arch 用户可以从 AUR 安装源码包 `ssmcp`，或选择预编译包 `ssmcp-bin`。 [Magisk 使用说明](packaging/magisk/README.md)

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
# 默认 443。接收端使用其他 HTTPS 端口时才需要设置。
# server_port = 8443
# 运行 ssmcp 的终端中存放 Alice 账号令牌的环境变量。
token_env = "SSMCP_ALICE_TOKEN"
# 使用私有 CA 时指定 PEM 文件，相对路径以当前配置文件为基准。
# ca_file = "certs/dev-ca.pem"

# 可选，只对这个主机追加挂载，或用同名路径覆盖全局挂载。
# [hosts."alice@localhost".mounts]
# "/notes" = "resource:/codex/notes"
```

在运行 `ssmcp` 的终端设置 `SSMCP_ALICE_TOKEN` 和导入资源需要的环境变量。同机发布用 `ssmcp alice@localhost`，也可以用别名 `ssmcp dev`。要发布到另一台机器，把配置和命令里的 `localhost` 换成目标主机名。资源始终从运行 `ssmcp` 的机器读取。

发布会话在线时，MCP 客户端连接 `https://localhost/mcp/notes`，并通过 `Authorization: Bearer <token>` 提供 Alice 的账号令牌。其他账号访问相同 URL 时，只会访问自己挂载的服务。登录 `https://localhost/` 可以查看自己的挂载目录。

连接成功后会显示发布机器的 hostname、本机资源和接收地址。

```text
laptop resource /local/notes -> https://localhost/mcp/notes (alice)
```

旧配置里的 `"/local/notes"` 也可以继续使用。

导入和定义只登记资源。比如 Codex 中叫 `notes` 的服务，使用前缀 `/codex` 后，资源名是 `/codex/notes`。在 `[mounts]` 或主机的 `mounts` 里引用它，才会提供相应的 MCP 访问路径。

导入支持 TOML 的 `mcp_servers` 表，以及 JSON 的 `mcpServers` 和 `servers` 对象。相对导入路径以 SSMCP 配置文件为基准。相同资源名按导入顺序取最后一份，手写资源优先。主机自己的挂载覆盖同路径的全局挂载。

回环 Streamable HTTP 服务由上游自行运行。stdio 服务按 MCP 会话启动，客户端结束会话或 `ssmcp` 退出时回收。已断开且空闲的会话在五分钟后回收。stdio 的相对工作目录以定义所在的文件为基准，未指定 `cwd` 时使用文件所在目录。

## 运行服务器

在接收端用 systemd 管理 `ssmcpd`。从源码安装时，先用普通用户构建，再安装二进制和服务单元。

```sh
make build
sudo make install-built install-systemd
```

若已通过软件包把二进制装到 `/usr/bin`，而软件包还未附带服务单元，可在源码目录运行 `sudo make install-systemd PREFIX=/usr`。

把以下配置写入 `/etc/ssmcpd/tunnel.toml`，并把证书链和私钥放到配置指定的位置。

```sh
sudo mkdir -p /etc/ssmcpd
sudoedit /etc/ssmcpd/tunnel.toml
```

```toml
[server]
# 账号首页、MCP 请求和发布隧道共用这一个 HTTPS 监听地址。
listen = "0.0.0.0:443"
# TLS 证书链和私钥的 PEM 文件路径。
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# 服务端签发和验证账号令牌的密钥，存放在这个环境变量中。
token_key_env = "SSMCP_TOKEN_KEY"
```

第一次配置时生成签名密钥。systemd 从仅 root 可读的 `/etc/ssmcpd/ssmcpd.env` 加载它。下面的命令会保留已有文件。

```sh
sudo sh -c 'umask 077; set -C; key=$(openssl rand -hex 32) && printf "SSMCP_TOKEN_KEY=%s\n" "$key" > /etc/ssmcpd/ssmcpd.env'
```

启用并立即启动服务。

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now ssmcpd.service
systemctl status ssmcpd.service
```

用 `journalctl -u ssmcpd.service -f` 查看日志。修改服务配置或环境文件后，运行 `sudo systemctl restart ssmcpd.service` 使其生效。

### 用 GitHub 登录

在 GitHub 创建 OAuth App。以 `ssmcp.lmm.best` 为例，填写以下地址。 [GitHub 创建 OAuth App 文档](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app)

| GitHub OAuth App 字段 | 值 |
| --- | --- |
| Homepage URL | `https://ssmcp.lmm.best/` |
| Authorization callback URL | `https://ssmcp.lmm.best/oauth/github/callback` |

然后把下面这段追加到接收端的配置文件。

```toml
[oauth.github]
# 填 GitHub OAuth App 的 Client ID。
client_id = "YOUR_GITHUB_CLIENT_ID"
# GitHub Client Secret 存在服务器的这个环境变量里。
client_secret_env = "SSMCP_GITHUB_CLIENT_SECRET"
# 与 GitHub OAuth App 中登记的回调地址一致。
redirect_uri = "https://ssmcp.lmm.best/oauth/github/callback"
# 可选。限制允许登录的 GitHub 数字 ID。省略则允许任意 GitHub 账号。
# allowed_user_ids = [12345678]
```

把 `SSMCP_GITHUB_CLIENT_SECRET` 写入 `/etc/ssmcpd/ssmcpd.env`，重启 `ssmcpd.service`。打开首页，点击 **Sign in with GitHub**，登录后点 **Get SSMCP token**。首页会显示用于连接的账号，形如 `github-12345678`。发布配置和连接命令使用这个账号，例如 `ssmcp github-12345678@ssmcp.lmm.best`。把领取的 SSMCP 令牌放进运行 `ssmcp` 的终端里 `token_env` 对应的环境变量，MCP 客户端也使用同一个令牌作为 Bearer 凭据。令牌有效期为 30 天。

SSMCP 按 GitHub 的数字用户 ID 识别账号，GitHub 用户名改了仍可访问原有挂载。[GitHub OAuth 最佳实践](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/best-practices-for-creating-an-oauth-app#use-the-durable-unique-id-to-store-the-user)

### 手动签发令牌

管理员可在接收端使用服务的签名密钥，为手动管理的 Alice 账号签发 30 天有效的 SSMCP 令牌。

```sh
sudo sh -c 'set -a; . /etc/ssmcpd/ssmcpd.env; set +a; exec ssmcpd token alice'
```

Alice 用它登录首页、连接发布端，也可以用它让 MCP 客户端访问自己的挂载。

连接使用 TLS 上的 WebSocket。发布端校验目标主机的证书和主机名，包括 `localhost`。自建 CA 可以在主机配置中用 `ca_file` 指定 PEM 文件。

## 开发验证

`cargo test --locked` 运行 Rust 测试。`make test` 还会使用 Python 和 OpenSSL 测试夹具，启动两个程序验证真实 TLS 转发。

[SSHarness](https://github.com/LIghtJUNction/ssharness) 是独立的终端与开发工具项目，可以作为上游 MCP 服务使用。

[MIT 许可证](LICENSE)
