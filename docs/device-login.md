# 设备码登录

> **网页账号登录与绑定（`/account/admin`）**：独立中继网页端已支持**邮箱一键登录链接（Magic Link）**（点击邮件链接并确认即可登录，无需复制验证码），登录后可在账号管理页绑定/解绑邮箱、OAuth（如 GitHub）以及 Passkey（通行密钥，至少保留一种登录方式）。客户端设备授权仍按本页的设备码/浏览器流程进行。

SSMCP 从 v0.19.0 起支持在已登录的手机或电脑上确认新设备。新设备只需要联网和显示终端文本，不需要安装浏览器或开放本机回调端口。

## 连接新设备

先按原流程核对接收端的服务器公钥指纹，然后运行：

```sh
ssmcp --device-code your-name@mcp.example.com
```

终端显示短码、验证网址和有效期。在已登录该站点的手机或电脑上打开验证网址，如果页面已预填短码，直接与终端核对。手动入口需要输入短码。核对账号、设备名和连接地址后点击「确认登录」。新设备保存自己的凭据并继续发布资源。浏览器尚未登录时，验证页会先进入该站点的登录页，再返回设备确认页。

直接运行 `ssmcp your-name@mcp.example.com` 或已配置的别名也会优先使用设备码。旧版服务端未提供设备授权接口时，普通连接使用原有浏览器流程；显式指定 `--device-code` 会提示更新服务端。需要本机浏览器回调时可以选择：

```sh
ssmcp --browser your-name@mcp.example.com
```

Android 模块的 Action 菜单按中继列出登录状态。先核对域名、短码和有效期，再点该行的登录按钮。需要手动输入时可点「复制设备码」。切回菜单后会刷新连接状态，过期时只需给对应中继换码。

## 三个中继独立运行

在配置中列出三个独立接收端，每台设备使用不同的发布名。以下为示例地址。

```toml
publisher_name = "${HOSTNAME}"
[background]
targets = ["alice@one.example", "alice@two.example", "owner@three.example"]
```

`${HOSTNAME}` 在发布时读取本机 hostname；无效或通用主机名（如 localhost）使用本地持久随机别名。每个账号可通过自己的 host 配置指定设备名，旧版显式名称在升级时保留。

先在各站点核验身份并分别授权。配置变更后重启后台服务。各中继各自连接和退避，第一站不可用时，另两站仍可发布已授权的资源。通过其中一个可用入口发起新请求，先核实上次操作结果再决定是否重试。若三个入口共用同一主机、网络或身份服务，这些依赖仍可能同时中断。

## 只登录，稍后发布

使用独立 `login` 命令可以先完成设备授权并返回终端，再由另一条命令启动发布：

```sh
ssmcp login your-name@mcp.example.com --device-code
ssmcp auth list
ssmcp your-name@mcp.example.com
```

已有有效凭据时，`login` 会复用它；`--device-code` 选择需要新授权时使用的流程。需要本机浏览器回调时，使用 `ssmcp login your-name@mcp.example.com --browser`。原有 `ssmcp --device-code your-name@mcp.example.com` 仍会在授权后直接持续发布。

退出本机保存的授权可以执行 `ssmcp logout your-name@mcp.example.com`。退出保留非敏感历史；`ssmcp auth forget your-name@mcp.example.com` 单独删除已退出的历史。完整的记录状态、运行中连接的退出范围、旧记录处理与配置命令见[登录、退出与原子化配置命令](cli-management.zh-CN.md)。

## 后续连接

授权完成后，前台连接和 `--background` 复用保存的凭据，并按已有流程轮换刷新令牌。每次新设备授权都会签发新的凭据，不复制已登录设备的 cookie 或令牌。已有安装升级时保留配置、服务器信任和授权状态。

独立部署分别保存账号与授权。使用多个接收端时，在对应站点确认各自的设备码；已登录同一站点的浏览器无需重复登录上游账号。

## 有效期与取消

设备码有效期为 10 分钟，只能兑换一次。浏览器可以明确拒绝；终端可以用 Ctrl-C 取消等待。过期、拒绝和无效设备码会结束本次登录，重新执行命令可申请新码。等待中的申请保存在当前 Meter 进程内；服务重启后需要重新申请，已保存的刷新凭据继续有效。

客户端遵守服务器给出的轮询间隔，收到 `slow_down` 后增加等待时间，连接超时后进一步退避。验证页的 GET 请求只显示信息，批准或拒绝必须由同源表单提交，且需要已登录账号和对应的浏览器随机标识。

## 服务端接入

同时更新 SSMCP 客户端和 Meter。接收端的令牌格式及隧道协议沿用现有实现。反向代理需要把对应的完整 OAuth 路径转发给同一个 Meter 实例：

| 功能 | 独立站 | 托管账号入口 |
| --- | --- | --- |
| 申请设备码 | `POST /oauth/device/code` | `POST /ssmcp/oauth/device/code` |
| 输入与确认短码 | `GET/POST /oauth/device` | `GET/POST /ssmcp/oauth/device` |
| 轮询兑换 | `POST /oauth/token` | `POST /ssmcp/oauth/token` |

客户端从授权服务器元数据读取 `device_authorization_endpoint`。设备专用注册使用空 `redirect_uris`、`token_endpoint_auth_method: none` 和 `urn:ietf:params:oauth:grant-type:device_code` 授予。当前设备流程用于 `publish` 权限；远端 MCP 客户端继续使用其原有 OAuth 登录。

短码和秘密设备码分别生成；秘密设备码只在新设备与服务端之间传递。请求固定连接地址与客户端身份，兑换时复核这些绑定。确认页使用现有账号体系，托管入口还核对账号连接名。申请数、查询数和状态占用均有限额；已登录账号的查询额度彼此独立，并与匿名查询额度分开。

协议参考：[RFC 8628 — OAuth 2.0 Device Authorization Grant](https://www.rfc-editor.org/rfc/rfc8628)。

## 开发验证

SSMCP 的 `publisher_oauth` 测试覆盖网址校验、轮询错误与退避。Meter 的 `mcp_oauth` 测试覆盖设备状态、一次性兑换、拒绝、过期和限流。在两个项目完成本机构建后，可从 Meter 仓库运行完整流程：

```sh
python3 tests/device_login.py --meter /path/to/meter --ssmcp /path/to/ssmcp
```

测试使用临时状态、合成账号和本地 TLS，覆盖独立站已有会话、托管 OIDC 登录返回、已有会话免重复 OAuth、跨账号拒绝、并发兑换、刷新轮换和真实 SSMCP 后台重连。
