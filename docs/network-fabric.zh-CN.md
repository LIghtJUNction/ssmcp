# Network Fabric 原生网络资源

[English](network-fabric.md)

Network Fabric 把设备的网络访问能力发布为 `/network` 资源。AI 明确选择执行设备和出口，创建带期限、目标范围与额度的授权，再通过已有连接传输数据。以下命令在**已认证的根 MCP resource shell** 中执行，直接传给现有 `shell` 工具。

## 启用出口

默认关闭共享。在正常配置旁添加 `config.d/network.toml`，明确授权后启用：

```toml
[resources."/network"]
type = "network"
enabled = true
hosts = ["github.com", "*.githubusercontent.com", "example.com"]
ports = [80, 443]
devices = ["example-device"]
max_bytes = 67108864
max_connections = 8
ttl_secs = 300
idle_secs = 60
allow_private = false
allow_run = false

[mounts]
"/network" = "resource:/network"
```

示例设备名请替换为实际授权的设备名，并核对目标域名。`devices` 列表使用明确的设备名，不展开 `${HOSTNAME}`。`hosts = ["*"]` 表示允许范围内的公网目标，端口、来源设备、地址检查和额度仍然生效。`*.example.com` 仅匹配子域名。配置片段会自动加载，挂载策略重新加载时立即取消该发布端现存的网络授权。

若只需要在来源设备执行代理命令，配置 `enabled=false`、`allow_run=true`；来源设备无需开启出口共享。创建本地适配器要求来源设备显式挂载网络资源，并取得接收端授权；执行子进程还需要来源设备明确允许 `allow_run`，子进程继承发布端的操作系统权限，因而只应向可信的命令执行主体开放。通过挂载 `mode = "0644"` 移除所有者执行位，会拒绝网络操作；单独的写入权限不授权执行。

## 原子接口

JSON 输入拒绝未知字段；命令行选项支持引号，`--` 后是子命令参数。结果位于 MCP 的 `structuredContent`，失败设置 `isError`。

| 命令 | 作用 |
| --- | --- |
| `net list` | 枚举设备、网络协议支持情况和已启用出口。 |
| `net info --via arch-dmit` | 查看出口策略与能力。 |
| `net dns --host light --via arch-dmit --target example.com:443` | 在出口解析 DNS，并检查全部地址。 |
| `net test --host light --via arch-dmit --target example.com:443` | 测量出口 DNS 加 TCP 建连延迟。 |
| `net open --host light --via arch-dmit` | 在来源设备创建带凭据的本地 SOCKS5 CONNECT 适配器。 |
| `net forward --host light --via arch-dmit --listen 127.0.0.1:18080 --target 127.0.0.1:8080` | 在任意两台设备间建立固定端口 TCP 映射（别名 `net map`）。 |
| `net run --host light --via arch-dmit -- git pull` | 在 light 执行命令，网络访问使用 arch-dmit。 |
| `net fetch --via arch-dmit --url https://example.com/` | 由出口原生获取 HTTP/HTTPS 资源。 |
| `net status ID` | 查看租约、连接数和入口、出口、中继的流量。 |
| `net close ID` | 关闭临时通道及其监听和连接。 |
| `net revoke ID` | 立即撤销临时授权并关闭相关连接。 |
| `net help` | 获取语法、示例、默认值和执行边界。 |

进一步缩小一次任务的授权：

```text
net open {"host":"light","via":"arch-dmit","hosts":["example.com"],"ports":[443],"ttl":120,"idle":30,"max_bytes":8388608,"connections":2,"session":"research"}
```

`host` 是运行适配器或子进程的来源设备，`via` 是出口。`fetch`、`dns`、`test` 省略 `host` 时，来源身份使用出口自身的设备名，需包含在出口的 `devices` 授权里。第一阶段在当前账号自己的设备之间共享。

返回值包含授权 ID、实际回环端口、期限和带随机口令的 `socks5h://` 地址。`socks5h` 要求应用把域名交给出口解析。保留返回的 ID，避免记录代理口令，任务完成后关闭租约。

固定目标的原生 TCP 适配器：

```text
net open {"host":"light","via":"arch-dmit","mode":"tcp","target":"example.com:443","ttl":120}
net forward --host light --via arch-dmit --listen 127.0.0.1:18080 --target 127.0.0.1:8080 --ttl 600
```

`net forward` / `net map` 仅支持 `mode="tcp"` 和回环监听地址（`127.0.0.1:PORT` 或 `listen_port` 数值，省略时分配临时端口），并在未显式传入 `hosts`/`ports` 时自动把临时租约收窄到目标 `host:port`。反向映射只需对调 `host` 与 `via`。

它只监听 `127.0.0.1` 并连接指定目标。固定 TCP 监听不提供本地应用身份验证；多人共用一台机器时，应选择带凭据的 SOCKS5。

`net close {"session":"research"}` 关闭当前调用者使用该显式标签的租约。`net revoke {"via":"arch-dmit"}` 撤销当前调用者使用该出口的现有临时授权。要撤销长期的设备预授权，将配置中的 `enabled` 改为 `false`。

## 命令级和进程级代理

`net run` 只给子进程设置代理变量，同时清空大小写两种 `NO_PROXY`。系统全局代理和发布进程自己的环境不变。租约结束时终止子进程。

curl 使用明确的代理与 HTTP(S) 参数，拒绝外部配置文件和多个参数分组。Git 在子进程中覆盖普通、特定 URL 和特定 remote 的代理配置，并限制为 HTTPS 传输。拒绝命令参数中的配置和仓库位置覆盖；仓库目录通过 `cwd` 指定：

```text
net run {"host":"light","via":"arch-dmit","cwd":"/home/user/project","command":["git","pull"],"ttl":300}
```

`cwd` 要换成来源设备（`host`）上真实存在的绝对目录，不是 `/_users/<owner>/light/...`（旧 `/_users/<owner>/light/...`）这样的中继路径。

代理变量需要应用主动支持。这个入口不对任意进程提供操作系统级网络隔离；其他程序须在检查代理行为后显式传入 `"proxy_aware":true`。Git hooks、辅助程序或自行实现网络访问的应用也需要检查。需要对资源获取强制执行目标策略时，使用原生 `net fetch`。

出口不可用时，SSMCP 返回失败，不会回落到来源设备的普通网络。TCP 中断后不重放。若 `net run` 的回复丢失，先检查命令是否已经执行，避免重复副作用。

## 下载与设备传输

小响应直接返回文本或 base64，上限为 32 KiB。大文件在出口流式写入原生挂载：

```text
net fetch {"via":"arch-dmit","url":"https://example.com/archive.tar.gz","output":"/transfers/archive.tar.gz","ttl":300,"max_bytes":67108864}
transfer /_users/<owner>/arch-dmit/transfers/archive.tar.gz /_users/<owner>/light/transfers/archive.tar.gz
transfer status JOB_ID
```

`output` 属于出口设备的挂载树。写入继续检查原生文件边界、父目录权限和 WAG 权限，使用已有暂存与原子发布机制，完成后返回大小与 SHA-256。默认拒绝覆盖；明确传入 `overwrite=true` 才可替换。下载失败会清理临时文件。

重定向返回 HTTP 状态错误，由 Agent 检查新地址后重新授权。URL 中的凭据、fragment 和非 HTTP(S) 协议会被拒绝。HTTPS 正常验证目标证书和主机名。

下载、解压和构建优先在资源充裕的出口完成：用 `net fetch` 下载，再调用该设备现有的 MCP 工具进行处理，最后仅传输所需结果。`transfer` 使用设备的既有连接经接收端流式转发，文件正文不经过 AI 会话。UDP、P2P 直连、共享缓存、增量传输和自动出口调度目前在能力表中明确标记为不支持。

## 权限与生命周期

有效授权取三者交集：OAuth/WAG 调用者权限、发布端本地预授权、临时租约范围。发现操作检查读取权限；使用网络检查来源与出口两端 `/network` 的 `exec` 权限。发布端还会独立检查目标、端口、来源设备、期限、额度和并发上限。

租约绑定签发时的 bearer、工作负载身份以及两端发布进程。发布端重连后需要新租约，新的凭据也需要重新签发。显式会话标签用于批量关闭，不改变身份边界。

每次连接前重新检查原始凭据和实时权限；存活租约每五秒检查一次 ACL/WAG。显式撤销立即取消中继流，并关闭两端资源；外部权限撤销在下一次检查加权限服务响应时间内生效。到期、空闲、配置重新加载和发布端结束都会释放资源，逐字节传输不使用忙轮询。

默认仅允许 80、443 端口。检查拒绝私网、回环、链路本地、组播、云元数据、文档与危险地址转换范围。`allow_private=true` 可明确开放普通私网地址，但云元数据和危险转换地址仍被拒绝。DNS 全部结果均通过检查后，直接连接选定 IP，避免再次解析带来的重绑定。

## 传输与计数

源设备和出口都须显式挂载 `/network` 资源。网络操作要求该资源的所有者执行位，查看信息要求读取位；下载落盘还要检查目标挂载和父目录权限。临时通道凭据放在请求头中，避免写入普通 URL 访问日志。控制命令复用既有 HTTP 连接池；数据复用现有 HTTPS/WSS 监听、发布端通道池和 `bridge()`。`/tunnel/_network/` 使用已有 WSS 路由，内部 HTTP 升级协议为 `ssmcp-network-v1`，空二进制帧传递 TCP 半关闭。无需新增公网代理端口或配置流量伪装。

每条 TCP 流在生命周期内保持连接；复用 TLS 配置和会话恢复。双向并行传输支持背压，块大小为 16 KiB。默认单租约八条连接、64 MiB 双向合计额度；硬上限为 64 条连接、一小时、8 GiB，设备总并发限制为 64，租约和适配器注册表也有容量上限。

`sent_bytes` 表示来源发往出口，`received_bytes` 表示反向流量。入口、出口和中继分别计数各边界已经接受的 TCP 载荷，包含应用自身 TLS 字节；外层隧道帧、外层 TLS、DNS 包与网络重传不计入。取消或失败写入时，各边界计数可能不同。

审计包含操作、身份、租约、目标、解析地址、完成状态和流量，不记录 bearer、代理口令、URL 路径、命令输出和通信正文。

## 版本升级边界

Network Fabric 通过现有隧道协商可选能力，旧节点会被明确报告为不支持网络操作。同版 v0.20 包含独立的文件系统改版，挂载语法和目录协议发生变化，需要服务端与客户端配套升级：新旧版本可以发现设备，但新服务端会拒绝旧客户端的文件目录协议；旧服务端配新客户端仍可完成基本文件读写。因此本版**不声明完整兼容 v0.19 文件 API**。升级时应先迁移配置，再同步更新两个服务端、权限服务及设备客户端；中断的操作不会自动重试。

## 验证

```sh
cargo test --locked
cargo build --locked --bins
python3 tests/network-fabric.py --bin-dir /path/to/debug
python3 tests/network-access.py --bin-dir /path/to/debug --meter /path/to/meter
python3 tests/network-compat.py --bin-dir /path/to/debug --old-client /path/to/old/ssmcp --old-daemon /path/to/old/ssmcpd
```

隔离测试使用真实 TLS、多发布端和合成凭据，覆盖原生 TCP、SOCKS5、半关闭、计数、额度、并发、撤销、热加载、断线不重放、下载、WAG/ACL 与新旧版本混用。网络测试同时输出同一份 2 MiB 回显负载在直连、原生隧道、SOCKS5 下的耗时。这是回环环境的性能回归基线；公网性能取决于选定设备和路径。
