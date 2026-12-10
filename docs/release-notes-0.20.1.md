# SSMCP v0.20.1

## English

This release adds Network Fabric and the unified filesystem interface. It also ships the atomic login, logout and configuration commands introduced after v0.19.0.

### Release correction

The v0.20.0 candidate was not published: native macOS tests found that search-only directories incorrectly required read permission. This version uses Darwin search descriptors for traversal and separately opens readable handles for listing. The permission regression also covers directly mounted directories and files inside search-only parents. The original candidate tag remains unchanged.

Linux checks access through `faccessat2` on the selected file descriptor, accounting for POSIX ACLs and the publisher's effective capabilities. Android uses its supported `faccessat` interface through the current thread's descriptor path, after confirming equivalent credentials and capabilities; it never probes the syscall blocked by Android app filters. This corrects shared-storage access without changing exported mode limits. Linux requires kernel 5.8 or newer; macOS search descriptors require macOS 12 or newer.

### Network Fabric

The existing authenticated MCP shell can discover and use explicitly authorized device exits with `net list`, `info`, `dns`, `test`, `open`, `run`, `fetch`, `status`, `close` and `revoke`. TCP streams travel through the existing HTTPS/WSS receiver and publisher channels. SOCKS5 CONNECT is an authenticated, temporary adapter bound to source-device loopback.

Sharing is disabled by default. A publisher must explicitly mount `/network`, authorize source devices, destinations and ports, and enable exit sharing. Requests are bounded by leases, idle timeouts, traffic quotas and connection limits. OAuth, workload grants and resource permissions remain part of every authorization decision. DNS resolves at the exit; validated addresses are pinned for connection, with private and metadata destinations restricted.

TCP forwarding preserves half-close and backpressure. The source, relay and exit report separate application-payload counters, including when one device supplies both ends. Explicit revoke closes active streams and adapters; publisher disconnects invalidate leases. Interrupted TCP connections and child commands are never automatically replayed.

`net fetch` performs verified HTTP/HTTPS GET requests at the exit and can publish large downloads atomically into an authorized mounted file. Existing device-to-device `transfer` moves only the required result. Redirects require a separately authorized fetch. `net run` configures only its child process: curl and HTTPS Git are supported, while another program requires explicit `proxy_aware` acknowledgement. This is a proxy-aware execution interface, not operating-system network isolation for arbitrary programs, hooks or helpers.

No public proxy port, global proxy setting, traffic obfuscation or new third-party dependency is introduced. UDP, P2P, shared caching, delta transfer and automatic exit selection remain unavailable extension capabilities.

Examples in the root MCP shell:

```text
net list
net info --via arch-dmit
net test --host light --via arch-dmit --target example.com:443
net run {"host":"light","via":"arch-dmit","cwd":"/absolute/project","command":["git","pull"],"ttl":300}
net fetch {"via":"arch-dmit","url":"https://example.com/archive.tar.gz","output":"/transfers/archive.tar.gz"}
net status ID
net close ID
```

See [Network Fabric](network-fabric.md) and the disabled-by-default [configuration example](../examples/network.toml) for authorization, quotas, counter definitions and operating limits.

### Files, directories and execution

The resource tree exposes files and directories with Unix-style permission bits. Execute a file using `exec PATH JSON`; inspect it with `stat` or `read`; enumerate directories with `ls`. Skills are ordinary directories containing `SKILL.md`. MCP provider transports remain internal source details.

The same operation layer serves the online shell, local shell and Linux FUSE mounts. Native file execution is available on Linux and Android; the remote CLI and FUSE currently require Linux. See the [filesystem guide](filesystem.md) for local versus remote execution and token requirements. File execution checks `x`; writes check `w`; directory traversal checks `x`. The access service distinguishes legacy directory-search grants from new executable-file permissions so an upgrade cannot silently grant command execution.

### Upgrade requirements

**v0.20 is a breaking filesystem/configuration release.** Network capability discovery is optional on the existing tunnel, but the separate filesystem revision replaces legacy mount forms and catalog version 1. Update the receiver, its access service and publishers as a coordinated rollout.

- Mounts use native paths or `{ source = "...", mode = "0755" }`; removed legacy resource categories are not runtime aliases.
- Mixed filesystem protocol versions are not supported for this rollout. Stage the new configuration and update receivers and publishers together; discovery alone does not demonstrate that file operations are usable.
- The Android installer converts supported legacy configuration in the main file and its fragments, preserving credentials and custom settings. Ambiguous read-only directory policies require explicit permission migration.
- Existing OAuth state is retained. Do not widen permissions or enable network sharing as an implicit part of an upgrade.

### Atomic account and configuration commands

`ssmcp login USER@SERVER` saves authorization and exits; ordinary `ssmcp USER@SERVER` still publishes after authorization. `ssmcp auth list --json` enumerates local saved identities and logout history. `ssmcp logout` clears local credentials; new publishers observe that change and close the affected authorization generation.

Configuration commands provide explicit get/add/set/remove, validation, discovery and candidate generation. Scanning does not execute discovered tools or change configuration. See [CLI management](cli-management.md).

### Build and verification records

The release manifest identifies the immutable source commit, Rust toolchain, six native builds, Android packager/NDK and asset hashes. Published installers are checked against the exact version before promotion to `latest`. Local validation covers real TLS streams, file operations, revocation, quotas, process cleanup and reconnect behavior using isolated receivers and publishers. Live deployment verification is recorded separately.

## 简体中文

本版新增 Network Fabric，并统一文件、目录与执行接口，同时包含 v0.19.0 之后的原子化登录、退出登录和配置管理命令。

### 发布修正

v0.20.0 候选版本未发布：macOS 原生测试发现，仅有搜索权限的目录被错误要求具备读取权限。本版以 Darwin 搜索句柄处理路径遍历，列目录时单独打开可读句柄，并补充直接挂载目录及搜索目录内文件的回归覆盖。原候选标签保持不变。

Linux 和 Android 改为通过固定文件描述符向内核查询实际访问权限，计入 POSIX ACL 和能力，修正 Android 共享存储被错误显示为 `0000` 的问题。Android 先核实身份与能力一致，再使用系统支持的权限接口，避免触发应用环境对新系统调用的拦截。导出 mode 的限制继续生效。Linux 要求 5.8 或更新内核，macOS 目录搜索要求 macOS 12 或更新版本。

### 网络资源

AI 可直接通过已有 MCP shell 调用 `net list/info/dns/test/open/run/fetch/status/close/revoke`，按明确授权选择出口设备。原生 TCP 使用已有 HTTPS/WSS 隧道；SOCKS5 CONNECT 只在需要时创建带临时密码的本地回环适配器。

共享默认关闭。出口策略限定设备、目标地址、端口、期限、流量和并发数，并与 OAuth、WAG、资源权限共同生效。DNS 在出口解析，连接只使用已验证地址，默认限制内网、链路本地地址和云元数据访问。连接支持半关闭、背压、分别统计入口/中继/出口流量；同一节点承担入口和出口时也分别统计。

撤销授权会关闭连接与适配器。断线后需要新租约，不自动重放 TCP 数据或命令。日志记录操作与连接元数据，不记录通信正文或临时代理密码。网络请求不会因出口失败而切换到源设备自身网络。

`net fetch` 在出口完成 HTTP/HTTPS GET 下载，支持流式写入授权的原生文件，再通过已有 `transfer` 直接传到目标设备。`net run` 仅设置子进程代理，支持 curl 和 HTTPS Git；其他程序需要明确声明能正确使用代理。它不为任意程序、Git hook 或辅助进程提供操作系统级网络隔离。

未新增公网代理端口、全局代理配置、协议伪装或第三方依赖。UDP、P2P、共享缓存、增量传输和自动出口调度仅保留能力扩展位置。

### 文件系统与升级

资源统一为文件和目录，使用 `r/w/x` 权限。使用 `exec PATH JSON` 执行文件，使用 `stat/read` 检查文件，使用 `ls` 列目录；Skill 是包含 `SKILL.md` 的普通目录。本地 shell、在线 shell 与 Linux FUSE 使用相同操作语义。

**v0.20 的文件系统与配置格式存在破坏性变更，需要服务端、权限服务和客户端配套升级。** 本次部署不支持混用新旧文件系统协议，应先校验新版配置，再配套更新各端；能发现设备不代表该设备的文件操作已可用。

挂载改为原生路径或 `{ source = "...", mode = "0755" }`。Android 安装器迁移支持的旧配置及 `.d` 片段，保留认证和自定义设置；有歧义的只读目录权限需要明确迁移。升级不会隐式启用网络出口，也不会把旧的目录搜索权限扩大成执行权限。

登录、退出登录、历史枚举、配置检查和扫描均有独立命令。详见[文件系统使用说明](filesystem.zh-CN.md)、[CLI 管理](cli-management.zh-CN.md)、[本地与远端挂载](mcpfs.zh-CN.md)及[网络说明](network-fabric.zh-CN.md)。发行清单记录准确源码、构建平台和 SHA-256；版本提升为 latest 前会核验指定版本的安装器。
