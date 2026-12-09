# SSMCP v0.17.0 发布、升级与文件接收验证

记录日期：2026-12-09（Asia/Taipei）。正式版本为 [v0.17.0](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.17.0)，冻结源码为 `742bd574e823cc1d6f63357dabd9b656d8c66ee9`。后续文档与 AUR 配方提交保持该标签不变。

## 发布验证

| 验证项 | 结果 | 证据 |
| --- | --- | --- |
| Rust 全目标回归与 Linux HTTPS 接收集成 | 通过；本地 Rust 回归 141 项通过、0 项失败、1 项原有忽略 | [Rust CI](https://github.com/LIghtJUNction/ssmcp/actions/runs/48200847623) |
| Clippy | `cargo clippy --locked --all-targets -- -D warnings` 通过 | 对同一冻结实现执行 |
| 六个原生平台 | Linux、macOS、Windows 的 x64 / ARM64 构建与原生测试全部通过 | [正式构建](https://github.com/LIghtJUNction/ssmcp/actions/runs/48201304295) |
| 六个平台的公开安装器 | 下载并安装明确的 v0.17.0，通过版本检查 | [安装验证](https://github.com/LIghtJUNction/ssmcp/actions/runs/48203146865) |
| Android 模块 | 使用同一冻结源码构建，正式 ZIP 和运行程序摘要一致 | RELEASE-MANIFEST.json 的 android_build |
| 发布文件 | 18 份文件完成本地与 GitHub 资产大小、SHA-256 核验 | [正式清单](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.17.0/RELEASE-MANIFEST.json) |

Linux 原生构建同时运行原有 HTTPS 隧道、文件上传下载、设备间复制和多目标后台连接测试。新增 `tests/receive-file.py` 使用真实隔离的接收器、发布端和公网 HTTPS 文件，检查独立 `receive_file` 工具、OpenAI 文件参数元数据、根 shell 入口、中文路径、覆盖规则、大小与摘要不符、只读及路径保护、跨账号任务隔离。

## 在线升级

两个独立接收端和六个在线发布客户端均已切换到 0.17.0。对实际运行中的可执行文件核对版本及 SHA-256，并通过升级后的 MCP 连接重新调用。两接收端沿用各自的部署锁、配置和身份；[独立更新工作流](https://github.com/LIghtJUNction/meter/actions/runs/48203457957) 全部通过。

桌面的 `ssmcp-bin` 包为 0.17.0-1，Omarchy 插件为 0.17.0。Android 模块为 v0.17.0 / versionCode 1700，两个运行进程均使用正式程序，状态 connected，无待激活模块。Android 通过模块进程切换完成升级，整机保持运行。配置、登录凭据及已有挂载保留；回退程序保留到验收完成。

AUR 的源码包和二进制包均已发布为 0.17.0-1，并核对公开 `.SRCINFO` 内容与 HTTPS Git head：

- [ssmcp：18fee3eab4cb2d0458506747e7e719beb5fba536](https://aur.archlinux.org/cgit/aur.git/commit/?h=ssmcp&id=18fee3eab4cb2d0458506747e7e719beb5fba536)
- [ssmcp-bin：131bcd1cac90aaba034621e043cb758f2e4a9d1d](https://aur.archlinux.org/cgit/aur.git/commit/?h=ssmcp-bin&id=131bcd1cac90aaba034621e043cb758f2e4a9d1d)

## 在线文件接收

通过现有 ChatGPT MCP 连接器调用根 shell 的 `receive_file` 入口，使用固定 Git 提交中的公开 LICENSE 文件。以下三条路径均达到 `complete`，`received_bytes`、`size`、`offset` 均为 1070，且 `source_verified=true`。随后在目标设备直接读取落盘文件，再次核对大小和 SHA-256。

| 路径 | 落盘检查 | 清理 |
| --- | --- | --- |
| Standalone 接收端 → Linux 桌面原生目录 | 通过 | 本次测试文件已删除 |
| LMM API 接收端 → Linux 桌面原生目录 | 通过 | 本次测试文件已删除 |
| Standalone 接收端 → Android 下载目录原生挂载 | 通过 | 本次测试文件已删除 |

测试源：[固定提交中的 LICENSE](https://raw.githubusercontent.com/LIghtJUNction/ssmcp/92feaac1d6c53c714080495a12e5b738bc38d3d0/LICENSE)。SHA-256：`97016fcf641f0ebb5c3fb6a0eda2e2bec82aecd443f3acd24a536499d5fa28a4`。

## ChatGPT 文件参数入口的验收状态

独立工具的 `openai/fileParams` 和四个文件属性已通过协议与真实 MCP 集成测试；在线 HTTPS 拉取、隧道投递和原子落盘已通过上述三条路径验证。本次聊天会话的工具目录仍保留原有 `shell`，平台提供的已选文件引用解析为工作区路径。ChatGPT 自动注入临时下载地址的文件调用，需要刷新连接器工具目录后，在新会话继续验收。

当前浏览器控制入口返回缺少原始浏览器上下文，未执行界面刷新。按 [OpenAI 的刷新说明](https://developers.openai.com/plugins/deploy/connect-chatgpt#refresh-metadata)，在 ChatGPT Plugins 打开相应 MCP 连接，选择 Refresh，然后开始新会话。已上线的根 shell 接收入口可继续使用真实 HTTPS 文件引用。

机器可读的结果见 [0.17.0-receive-file-verification.json](releases/0.17.0-receive-file-verification.json)。
