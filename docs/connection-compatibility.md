# Connection diagnosis and compatibility / 连接诊断与兼容性

A local process running, a relay responding, an account signed in, a publisher
connected, and a particular mount authorized are five different observations.
Check them in that order; a running service or a green update status does not
prove that a remote file is available. Never share a token, cookie, full config,
private file path or a screenshot of a login code in a public support report.

本机进程运行、中继响应、账号已登录、设备在线、资源已授权是不同的状态。
按顺序核对；服务显示运行或更新成功不代表远端文件可读。公开报错中只提供
必要的版本、状态和时间，勿粘贴令牌、Cookie、完整配置、私有路径或登录码。

## User-visible next steps / 排查步骤

| Actual observation / 观测 | Action / 下一步 |
| --- | --- |
| Local unit stopped / 本机服务停止 | Check the selected service scope, then inspect its existing local status and log. / 核对用户或系统服务范围，查看已有状态及日志。 |
| Network timeout or DNS / 超时或 DNS | Check the configured HTTPS relay address and normal connectivity; retry a read manually. / 核对已配置 HTTPS 地址与常规网络，手动重试读取。 |
| TLS verification failure / TLS 验证失败 | Verify the actual relay identity with its operator; retain certificate verification. / 向运营者核对中继身份，保留证书验证。 |
| HTTP 401 / 认证失效 | Sign in again through the same relay's official login flow; no implicit login or approval. / 使用当前中继正常入口重新登录。 |
| HTTP 403 / 无权访问 | Request access through the resource owner's existing approval flow; a correct login still needs its ACL. / 按现有授权流程向资源所有者申请。 |
| Human approval requested / 需要审批 | Open the existing verified approval page and review the request. / 打开已验证的审批页，人工核对请求。 |
| No shared MCP protocol / 协议不兼容 | Compare installed client and relay capabilities; update a supported version or contact the operator. / 核对客户端与中继的版本和能力。 |
| HTTP 503 / 暂不可用 | Check relay/publisher status, then retry a read when available. / 检查中继和设备状态后手动重试读取。 |
| Cached browser copy / 缓存内容 | It is not proof of current connectivity; use Refresh. / 缓存不代表当前在线，使用刷新。 |

For Android Manager's resource page, the reported MCP protocol is the negotiated
protocol, and serverInfo is the relay's advertised product version — not the
installed local publisher binary. For Linux/macOS/Windows, use `ssmcp --version`
for the invoked CLI, not as proof of an already running process's version.
`ssmcp config validate` checks the selected local config without modifying it.
Omarchy's Service view reports local systemd unit state and its existing log;
it does not report an independently verified remote connection. Android standard
publisher and rooted Magisk service are separate, as is the optional UNIX
companion runtime. A release's presence is not proof of installation.

## Release compatibility review / 衍生项目版本核对

Snapshot reviewed 2026-12-24, before core 0.30.13 promotion. Follow the linked
release pages for updates. This matrix records distinct published artifacts and
next compatibility gates, not a claim that every combination is tested or deployed.

| Component / 组件 | Verified published baseline / 已发布基线 | Next compatibility gate / 后续验证 |
| --- | --- | --- |
| [Native core and integrated MCPFS](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.30.12) | 0.30.12; Linux/macOS/Windows x64/ARM64 native builds; MCPFS uses Linux FUSE3 | Same-source installer and local/authorized remote read tests; experimental FHS remains explicitly negotiated, read-only and disabled by default. |
| Android Manager / Magisk / standard publisher (same core release) | 0.2.23 (35) / 0.30.12 (3012) / 0.30.12.1 (17) | Verify Manager signer, both module feeds, extension signature and version, build ABI, local status/relay readback separately. |
| Omarchy (core package) | Manifest 0.30.12 in stable core | Check plugin against installed CLI and local service status; preserve existing config and permissions. |
| [Windows desktop](https://github.com/LIghtJUNction/ssmcp-win/releases/tag/v0.2.12) | 0.2.12, bundled core 0.30.12, x64 full/light MSI and portable ZIP | Update pinned native artifact, compare its SHA, verify all installer modes and standard-account connectivity; desktop ARM64 not asserted. |
| [Worker](https://github.com/LIghtJUNction/ssmcp-worker/releases/tag/v0.2.3) | 0.2.3, WASM core 0.27.0; release records native 0.30.11 compatibility | Test newer native publisher/client over isolated HTTPS/WSS; preserve Worker-specific capabilities and no assumption of Meter/native feature parity. |
| [Standalone Meter](https://github.com/LIghtJUNction/meter) | Separately versioned/deployed source, not the core version | Pin exact deployed source and matching receiver; verify 401/403/read-only capability negotiation. Tool-call statistics require both sides to explicitly enable them. |
| [Android UNIX companion](https://github.com/LIghtJUNction/ssmcp-android-unix/releases/tag/v1.0.0) | 1.0.0; independent ARM64 environment | 1.1.0 curl/aria2c candidate must have compatible core, signed asset and device TLS acceptance before stable update; direct network downloads may consume phone data. |
| [p2mcp](https://github.com/LIghtJUNction/p2mcp/releases/tag/v0.1.16) | 0.1.16 independent MCP server | Verify actual discovery and reviewed plugin configuration/lifecycle, not only core CLI version. |
| [Orca plugin](https://github.com/LIghtJUNction/ssmcp-orca/releases/tag/v0.1.0) | 0.1.0 requires Orca ≥1.4.276; declarative hosted relay contribution | Upstream manifest validation and ordinary OAuth/authorized mount read; interactive Orca sign-in was not tested by that release. |
| [ssmcp-tools](https://github.com/LIghtJUNction/ssmcp-tools) | Source-only helper tools; no stable release visible | Verify explicit source revision and advertised schema in the target client before enabling reviewed helpers. |

Android JVM loopback fixture (no phone, account or production network):
`apps/ssmcp-android/tests/run-mcp-negotiation-fixture.sh /path/to/org.json.jar`.
It exercises actual modern/legacy discovery and distinct authentication,
permission, availability and version outcomes, and asserts the failed
negotiation sends no additional RPC. The application does not perform new probes
to display these diagnostics.
