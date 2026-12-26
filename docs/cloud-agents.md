# 云端 AGENTS.md 与按需技能

> **已移除（v0.30.25）**：托管中继云端上下文（虚拟 `/AGENTS.md`、`/SKILLS.md`、`/_skills`、`/_users/me/AGENTS.md`、`/_users/<owner>/DEVICE/AGENTS.md` 以及 MCP `instructions` 注入）已自 v0.30.25 起彻底移除。根目录现仅展示用户实际挂载的资源，用户可自由挂载自己的 `AGENTS.md` 与 `SKILLS.md`。本文仅作为历史设计参考保留。

托管中继把工作规则和技能放在同一棵只读文件树中。登录后先读本站和个人规则，选定设备后再读设备规则。切换设备只需读取新设备的内容。切换账号或中继时从根目录重新开始。

| 范围 | 必读文件 | 按需技能示例 |
| --- | --- | --- |
| 服务器 | `/AGENTS.md` | `/_skills/review/SKILL.md` |
| 当前用户 | `/_users/me/AGENTS.md` | `/_users/me/_skills/review/SKILL.md` |
| 当前用户的设备 | `/_users/<owner>/light/AGENTS.md` | `/_users/<owner>/light/_skills/review/SKILL.md` |

`me` 是保留字，代表当前登录的账号。用 `ls /_users` 选择在线设备，将示例中的 `light` 换成列表里的名称。未填写个人或设备规则时，读取结果为空。Markdown 文件为 `0444`，技能目录为 `0555`。可见性由认证、账号和设备范围决定。

## 一次会话

```text
read /AGENTS.md
read /_users/me/AGENTS.md
ls /_users
read /_users/<owner>/light/AGENTS.md
ls /_users/light/_skills
```

需要某项技能时，先查看所在层的目录，再读对应的 `SKILL.md`。同名技能按完整路径区分，不自动合并，也不执行正文。使用原生 Meter 时，`read /_skills/ssmcp/SKILL.md` 可读取完整 SSMCP 操作手册。Worker 的设备手册位于 `/_users/<owner>/设备名/_skills/ssmcp/SKILL.md`。

把通用约定写在服务器层，个人偏好写在用户层，机器特有的路径和命令写在设备层。下层可以细化工作方式，不能扩大权限。规则存在冲突时保留更严格的约束。项目目录里的 `AGENTS.md` 仍属于项目，不会被云端规则替换。

## 上传云沙箱生成的文件

Agent 在云沙箱生成 PDF、图片等文件后，有两种既有传输路径，由文件来源和客户端能力选择：

- ChatGPT 等支持平台文件参数的宿主：调用 `receive_file`，把已存在的沙箱文件交给宿主文件参数，填写明确授权的 `/_users/<owner>/设备/挂载点/文件名`。宿主生成真实临时 HTTPS 引用；服务端主动拉取文件，返回任务 ID。通过 `transfer status ID` 查看 `complete`。
- 可直接访问中继的普通云沙箱：使用仓库中的 Python 标准库上传助手，直接读取沙箱本地文件、算哈希、申请同源 HTTPS 上传票据并流式传输：

```sh
python3 scripts/ssmcp_upload.py /mnt/data/report.pdf /_users/<owner>/DEVICE/files/report.pdf \
  --remote https://mcp.example.com/mcp --token-env SSMCP_MCP_TOKEN
```

由受授权的凭证管理机制提供消费者 token；默认不覆盖目标文件。助手断线时通过同一票据 HEAD 确认偏移再续传，收到真实完成回执后才报告成功。两条路径都避免把文件内容编码进 MCP JSON；平台文件引用由宿主生成，不能由 Agent 猜测。Python SDK 的 `Uploader.upload_file` 可按本地文件路径或宿主提供的真实展开引用选择对应路径。详见 [文件上传助手](file-transfer.md#agent-cloud-sandbox-upload-helper)。

## 编辑与更新

读取本站的 `GET /oauth/relay/v1`，LMM API 使用 `GET /ssmcp/oauth/relay/v1`。客户端按返回的 `context_path` 和 `admin_path` 打开本站页面。独立站及 Worker 使用 `/account/context`，托管站使用 `/ssmcp/oauth/context`。

- Meter 将用户和设备文档绑定到当前认证账号。用户能编辑自己的资料和设备规则，服务器层由管理员或指定的文档编辑者维护。
- 个人 Worker 由指定的 GitHub 账号管理。该实例的授权客户端共用同一用户层。
- 保存后重新读取文件即可生效。若另一个编辑器先保存，旧版本提交将返回 409 并保留草稿。
- 不要在任何规则或技能中存放密钥。网页端负责编辑，MCP 文件接口只读。

## 兼容性

旧路径 `/SKILLS.md` 继续接受读取，目录只列出 `AGENTS.md`。原生旧客户端从设备路径读 `SKILLS.md` 时，未设置设备规则就返回服务器指南。单独运行的发布端继续提供内置手册。账户隔离和在线编辑需要启用支持云端上下文的接收端和 Meter，或使用新版 Worker。

中继通过 MCP 初始化指引和工具说明提示必读顺序。客户端负责遵循，服务器不会为了确认阅读而阻断旧客户端。缺少权限、无法读取与空文件是不同的结果。遇到读取错误时应报告缺失的范围。
