# SSMCP 商业部署

`ssmcp` 发布本机的 MCP 服务。`ssmcpd` 验证令牌、维护挂载并转发 MCP 流量。**Meter** 是独立项目，负责 GitHub 登录、账号、OAuth 授权、Waffo 订单和自然月流量额度。两个服务可以通过同一个 HTTPS 域名对外提供服务。

本指南使用支持 OAuth 的 `ssmcp`、`ssmcpd` 和 Meter。三者均需更新到包含本流程的版本。

## 服务配置

在 Linux 主机上构建并安装 SSMCP 与 systemd 单元。

```sh
make build
sudo make install-built install-systemd
```

在 Meter 源码目录构建并安装服务。在 `/etc/meter/meter.toml` 和 `/etc/meter/meter.env` 配置它，环境文件权限设为 `0600`。

```sh
cargo build --locked --release
getent passwd meter >/dev/null || sudo useradd --system --user-group --shell /usr/sbin/nologin meter
sudo install -m 0755 target/release/meter /usr/local/bin/meter
sudo install -Dm644 packaging/systemd/meter.service /etc/systemd/system/meter.service
```

使用下面的 `/etc/ssmcpd/tunnel.toml`。示例在一台机器上运行两个服务，Nginx 负责公网 HTTPS。为反向代理到 `ssmcpd` 的连接准备内部 TLS 证书，证书的 SAN 应包含 `localhost`。Nginx 使用对应的信任链验证它。

```toml
[server]
listen = "127.0.0.1:18443"
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
token_key_env = "SSMCP_TOKEN_KEY"

[meter]
listen = "127.0.0.1:18444"
key_env = "METER_INTERNAL_KEY"
# 和 Meter 的 public_url 完全一致。
public_url = "https://mcp.example.com"
```

从 Meter 提供的 `meter.example.toml` 起步。GitHub OAuth App 的回调地址填写 `https://mcp.example.com/oauth/callback/github`，把示例域名换成真实的公网域名。 [GitHub OAuth App 创建说明](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app)

```toml
listen = "127.0.0.1:18444"
public_url = "https://mcp.example.com"
state_dir = "/var/lib/meter"
session_key_env = "METER_SESSION_KEY"
receiver_key_env = "SSMCP_TOKEN_KEY"
metering_key_env = "METER_INTERNAL_KEY"
# 填写管理员的 GitHub 数字 ID。
admin_github_ids = []

[oauth.github]
client_id = "YOUR_CLIENT_ID"
client_secret_env = "METER_GITHUB_SECRET"
redirect_uri = "https://mcp.example.com/oauth/callback/github"

[commerce]
enabled = false
environment = "test"
```

`SSMCP_TOKEN_KEY` 与 `METER_INTERNAL_KEY` 各自生成独立随机值，并写入两个服务各自的环境文件。`METER_SESSION_KEY` 独立生成，只交给 Meter。接收端共享签名密钥，以校验 Meter 签发的账号令牌。配置权限应允许各自的服务读取其所需文件。

## HTTPS 入口

下列 Nginx 片段放入已配置公网 TLS 的 `server` 中。`map` 放在 `http` 层。只有 MCP 和 WebSocket 发布路径进入接收端，其他公网路径由 Meter 处理，包括 `/.well-known/` 下的 OAuth 发现端点和 `/oauth/` 下的授权端点。内网扣量接口只通过本机监听访问。

```nginx
map $http_upgrade $ssmcp_upgrade {
    default upgrade;
    '' close;
}
```

```nginx
location ^~ /internal/ { return 404; }

location ~ ^/(mcp(?:/|$)|tunnel/) {
    proxy_pass https://127.0.0.1:18443;
    proxy_ssl_server_name on;
    proxy_ssl_name localhost;
    proxy_ssl_verify on;
    proxy_ssl_trusted_certificate /etc/nginx/ssmcp-ca.pem;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $ssmcp_upgrade;
    proxy_buffering off;
    proxy_request_buffering off;
    proxy_read_timeout 1h;
}

location / {
    proxy_pass http://127.0.0.1:18444;
    proxy_set_header Host $http_host;
}
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now meter.service ssmcpd.service
sudo nginx -t
sudo systemctl reload nginx
```

用户在 `/account` 用 GitHub 登录，查看连接名。默认是 `github-<数字 ID>`，可以在「个人设置」改名。用此名称配置 `[hosts."github-123@mcp.example.com"]`。假设别名是 `work`，运行 `ssmcp work`，首次连接时在浏览器授权，随后命令会自动继续发布。改名后原连接名仍归同一账号，额度和订单继续按 GitHub 数字 ID 归属。

免费和付费账号都可以同时发布多台设备。同一账号下的设备共用当月流量额度。

在 Codex 中添加账号的 MCP 根入口，再授权消费者账号。发布端离线时，仍可登录并浏览接收端目录；上线后，用唯一 shell 工具里的 ls /_users/<owner> 找到设备（旧 ls /_hosts 已弃用），再按文件路径读取或执行。客户端统一连接 /mcp，不直接连接子挂载端点。

```sh
codex mcp add hosted --url https://mcp.example.com/mcp
```

如果 Codex 没有自动提示授权，执行 `codex mcp login hosted`。

在 `admin_github_ids` 配置的管理员登录后，可进入 `/account/admin` 查看用户、封禁或解封、调整当月剩余额度以及发布服务器公告。个人欢迎词仅对账号本人展示。

## 工作负载授权

动态 Agent 可通过 WAG -02 的 JWT-Bearer 授予访问已挂载资源。Meter 验证管理员预先登记的发行者、密钥来源和租户条件，再按本地设备、路径与操作权限签发专用 MCP 令牌；`ssmcpd` 在实际访问时检查当前授权。配置、样例与隔离验收命令见[工作负载授权](workload-authorization.md)。

## 开通收费与迁移旧账本

先在 Waffo 测试环境配置商户、店铺、商品、结账域名和签名密钥。将测试与生产环境的订单状态目录及签名密钥分开。Waffo 回调指向 Meter 的 `/payments/waffo/webhook`。验证签名、币种和金额核对、回调重放、月末订单与额度耗尽，再启用生产支付配置。 [Waffo 开发文档](https://docs.waffo.ai/)

迁移旧部署时，将 Meter 的 `state_dir` 指向原账户目录并设置 `existing_ledger = true`。停止旧账本写入进程后，以原账本文件的属主运行 Meter，保留原 `accounts.json`、`traffic.jsonl` 和 `commerce/orders.json`。Meter 以相同 GitHub 数字 ID 读取配额和订单，校验已入账订单，并对已支付但未入账的订单执行幂等补账。旧浏览器会话和旧协议客户端需重新登录或换装。核对月度额度、未完成订单、回调投递与收银台返回地址，再切换公网流量。
