# 文件、目录、权限：SSMCP 使用说明

[English](filesystem.md) · [登录与配置](cli-management.zh-CN.md) · [本地挂载](mcpfs.zh-CN.md)

SSMCP 把本地路径和 MCP 连接放进同一棵文件树。节点只有文件和目录，操作由 `rwx` 权限决定。技能就是包含说明文件的普通目录，MCP 连接就是包含可执行文件和资源文件的普通目录。在线入口只暴露一个 `shell` 工具。

**Shell 解耦规划（尚未实现）：** 当前 Shell 随 SSMCP 发行，复用同一套文件操作。
计划将 Shell 拆为独立构建、版本、测试和发布的软件包；Core 继续负责资源身份、
认证、权限校验和中继行为。优先拆分打包、文档和依赖，验证既有客户端与中继、
命令及错误合同的兼容性。独立发布的前端保留现有授权边界和执行入口。

## 1. 配置路径

```toml
[mounts]
"/docs" = { source = "~/Documents", mode = "0700" }
"/skills" = "~/.agents/skills"
"/bin/bash" = { source = "/usr/bin/bash", mode = "0500" }
"/empty" = { mode = "0555" }
"/notes" = "resource:/local/notes"

[resources."/local/notes"]
url = "http://127.0.0.1:3000/mcp"
```

把示例来源换成实际存在的路径；最后一项要求对应 MCP 服务已启动。只使用本地文件时，删去 `/notes` 与其资源定义。

`source` 是本地路径或 `resource:` 引用。本地路径由系统识别成文件或目录，不填写类型。相对路径以配置文件所在目录为基准，`~/` 指当前运行账号的家目录。省略 `source` 得到空的虚拟目录，上级目录会按路径自动形成。HTTP 与 stdio 的连接参数留在资源定义中，不参与文件分类。

`mode` 使用八进制字符串，为挂载节点设置权限上限，不修改源文件的系统权限。实际可用权限还受源文件和消费者授权限制。目录权限不递归复制给后代；需要收窄整棵树时，应配置来源本身及接收端对该树的授权。

区分路径的作用域：`./notes` 是发布设备上的本地源路径；`/notes` 从该设备自己的 SSMCP 虚拟根目录开始。传统中继路径为 `/_users/<owner>/laptop/notes`，协商启用只读 FHS 视图后，同一已授权资源映射到 `/mnt/laptop/notes`。配置键仅写设备内路径，以实际注册的设备名和挂载名为准。只读投影不会增加写入或执行权限。

## 2. 先在本地检查

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'ls /'
ssmcp -F ./config.toml shell 'stat /docs'
ssmcp -F ./config.toml shell 'ls /skills'
ssmcp -F ./config.toml shell 'exec /bin/bash {"args":["-lc","pwd"]}'
```

本地 `shell` 不要求登录，也不启动发布连接。每次 CLI 调用执行完命令、命令链或脚本后退出。跨调用使用完整路径即可。原生文件执行目前支持 Linux 和 Android；其他受支持平台仍可发布文件与 MCP 连接。

## 3. 登录并发布

```sh
ssmcp login alice@receiver.example
ssmcp auth list --json
ssmcp -F ./config.toml alice@receiver.example
```

`login` 获取或复用授权，保存后退出。直接运行 `ssmcp user@server` 会在需要时登录，然后持续发布。`auth list` 枚举本机保存的身份与退出历史；它不查询其他设备或服务器在线状态。

```sh
ssmcp logout alice@receiver.example
ssmcp auth forget alice@receiver.example
```

退出原子清除相应本地凭据并保留历史；本版本中正在使用同一凭据的发布进程会关闭相应连接。`auth forget` 删除已经退出的历史。退出不撤销其他设备的授权，也不删除挂载配置。目标选择、设备码登录、别名与批量操作见[登录与配置说明](cli-management.zh-CN.md)。

## 4. 用一个 shell 操作在线目录

在 MCP 客户端添加 `https://receiver.example/mcp` 并授权消费者连接。先用 `shell` 的 `command` 参数列出根目录。

```json
{"command":"ls /"}
```

从根目录找到有权访问的设备或共享路径后，继续用完整路径操作。下面以当前树中存在 `/notes`、`/docs` 和 `/bin/bash` 为例；设备位于 `/_users/<owner>/light` 下时，把此前缀加到对应路径前。

| 命令 | 行为 |
| --- | --- |
| `ls /notes` | 列出目录中的文件与子目录。 |
| `stat /notes/search` | 查看类型、权限与可用的属性。 |
| `read /notes/search` | 读取可执行 MCP 文件的说明与参数定义。 |
| `exec /notes/search {"query":"release plan"}` | 执行该文件，参数直接交给对应工具。 |
| `read /docs/plan.txt` | 读取原生文件的内容。 |
| `write {"path":"/docs/plan.txt","text":"Updated plan\n"}` | 原子替换已有文件。 |
| `create {"path":"/docs/new.txt","text":"New plan\n","mode":"0600"}` | 创建新文件；文件已存在则失败。 |
| `append {"path":"/docs/plan.txt","text":"One more line\n"}` | 追加内容。 |
| `exec /bin/bash {"args":["-lc","pwd"]}` | 在发布这份文件的设备上运行程序。 |

路径中有空格时，用结构化执行形式：

```json
{"command":"exec {\"path\":\"/notes service/search\",\"args\":{\"query\":\"release plan\"}}"}
```

读取文件不会执行它。MCP 可执行文件的内容包含其输入定义，原生文件则返回自己的字节。`stat`、`ls` 返回属性，不泄露可执行文件的参数定义或说明正文；读取这些内容需要 `r`。文件树没有额外的 `tools/`、`skills/` 分类层，也不需要选中或进入某个 MCP 才能执行。

### 当前目录与根目录

在同一个在线 shell 会话中，`cd /docs` 修改当前目录，`pwd` 显示位置，后续相对路径从该目录解析。`chroot /docs` 将会话根限制到该目录，之后 `/` 表示原来的 `/docs`。

`cd`、`chroot` 返回的上下文可用于 `resume CONTEXT COMMAND`，让这一次命令使用保存的目录和根；当前连接后续的普通命令仍使用自己的位置。恢复只能保持或收窄当前根，不能借助较早的上下文扩大已经限制的根。需要更大的根时新建会话。没有进入 MCP、退出 MCP 或切换特殊挂载类型的状态。

### 一次调用运行脚本或串联挂载操作

把已挂载的 Bash 或 sh 路径填入 `interpreter`，将完整脚本写进 `command`。目标设备用 `-c` 执行脚本，管道、变量、重定向、循环和退出状态都遵循该解释器的规则。脚本内的路径属于设备操作系统。执行权限与普通 `exec` 一致，授予解释器的执行权限后，调用方可以用发布进程的身份运行命令。

```json
{"interpreter":"/bin/bash","command":"set -o pipefail; for n in 1 2 3; do echo $n; done | grep 2 && echo found"}
```

CLI 和只接受 `command` 的客户端可以使用 `exec PATH -- SCRIPT`。`--` 后的第一个空白分隔脚本，余下内容原样传给解释器。若要在脚本后继续串联挂载操作，请用原有的 `exec PATH {"args":["-c","..."]}` 形式。

```text
exec /bin/bash -- if test -f README.md; then head README.md; fi
read /docs/plan.txt || read /docs/backup.txt
read /docs/plan.txt | exec /bin/bash -- grep -i todo | sort -u
```

挂载命令链支持 `ls`、`stat`、`read`、`pwd`、`cd`、`create`、`write`、`edit`、`append` 和 `exec`。用 `&&` 在成功后继续，`||` 在失败后继续，分号或换行无条件继续。每一步单独检查权限，已完成的操作不会回滚。路径含操作符时用 JSON，如 `read {"path":"/docs/a;b"}`。链内的 `cd` 只影响本次调用。跨设备时用完整路径。单独调用 `chroot`，用 `resume CONTEXT` 作为整条命令链的前缀。

`| exec` 将前一步成功返回的文本送到下一步。原生程序使用标准输入，MCP 工具需接受字符串参数 `stdin`。输入失败时跳过下游，`||` 仍可处理失败。一次最多串联 32 步，管道文本、累计标准输出和累计标准错误各限 256 KiB。命令链返回 `stdout`、`stderr` 和最后执行步骤的 `exitCode`。需要流式处理大量数据时，把管道完整写进设备脚本。

**结构化批处理。** 一次工具调用返回逐项有序回执，而不是拼接标准输出：

```text
batch {"commands":["stat /_users/<owner>/pc/docs/plan.txt","read /_users/<owner>/pc/docs/plan.txt","ls /_users/<owner>/phone/downloads"]}
```

支持 1–16 个绝对路径文件操作（`ls`、`stat`、`read`、`write`、`create`、`edit`、`append`），路径含操作符时使用 JSON 参数。从已认证根 shell 调用（chroot 或 resume 上下文独立使用普通命令）；预先拒绝共享、虚拟账号路径及确定无效的参数（如非法 Base64、路径段、空编辑匹配文本或读取长度越界）；文件是否存在、实时权限、匹配是否唯一等文件系统状态逐项检查。沿用每项既有授权检查与账号、会话路由。输入及逻辑回执预算 256 KiB，整批截止时间 30 秒。返回 `total`、`attempted`、`remaining`、`stop_reason` 和带序号的 `results`；已成功的写入继续保留，错误、需要审批、超时或输出预算用尽即停止后续操作。超时或回执丢失、超量时，相关操作结果需先核实实际状态再重试，尤其是 append。批处理与多文件事务、回滚和跨账号授权独立。可执行文件仍使用原有命令或命令链；`create` 保证不覆盖，`write`/`edit` 沿用单文件原子替换。上例三项只需要一次工具调用，底层文件操作次数及返回数据量仍可能相同。

## 5. 按权限判断能做什么

| 对象与操作 | 要求 |
| --- | --- |
| 读取文件 | 文件有 `r`。 |
| 修改或追加文件 | 文件有 `w`，且后端支持对应操作。 |
| 执行文件 | 文件有 `x`。在线执行本身不要求文件有 `r` 或 `w`。 |
| 穿过目录访问已知路径 | 目录有 `x`。 |
| 列举目录 | 目录有 `r+x`。 |
| 创建或原子替换目录项 | 父目录有 `w+x`，并满足目标文件对应操作的检查。 |

SSMCP 在接收端授权与发布端来源检查两个位置执行这些约束；界面是否展示节点不能替代权限检查。原生操作还受运行发布进程的系统账号权限约束。

旧权限模型没有“执行文件”的含义。旧版显式分享或授权不能因为出现 `x` 就自动获得新执行能力，需要按新版含义重新授权。升级不会把旧的读取授权默认为允许执行。

Linux 和 Android 的原生访问权限由内核针对固定的文件描述符检查，包含 ACL 和能力；配置中的 mode 继续作为额外限制。Linux 要求 5.8 或更新内核。Android 使用系统已支持的权限接口，并先确认真实、有效和文件系统身份一致；无法确认时明确报错。以 root 运行也不能执行没有任何执行位的普通文件。macOS 的目录搜索要求 macOS 12 或更新版本。

## 6. 通过 shell 与挂载使用同一路径

| 使用方式 | 命令 | 执行位置 |
| --- | --- | --- |
| 本地 shell | `ssmcp -F ./config.toml shell 'ls /'` | 当前设备，读取本地配置。 |
| 在线 shell | `ssmcp shell --remote https://receiver.example/mcp --token-env SSMCP_MCP_TOKEN 'ls /'` | 通过接收端访问已发布的树。 |
| 本地树挂载 | `ssmcp -F ./config.toml mount "$HOME/MCP"` | Linux FUSE 展示本地配置的原树。 |
| 远端树挂载 | `ssmcp mount "$HOME/RemoteMCP" --remote https://receiver.example/mcp --token-env SSMCP_MCP_TOKEN` | Linux FUSE 展示远端原树。 |

远端 CLI 与 FUSE 目前要求 Linux。先把 `SSMCP_MCP_TOKEN` 设为允许消费该 MCP 入口的 access token；发布端登录凭据不会被复用为消费者令牌。CLI 不自动办理消费者 OAuth 或刷新该令牌。

每次本地或远端 CLI 调用都建立独立的 shell 会话。一次调用中的 `cd` 不会修改下次调用的当前目录；跨调用使用完整路径，需要持续使用相对路径时则保持同一个 MCP 客户端会话。

挂载保留目录结构：远端 `/notes/search` 对应本地挂载目录下的 `notes/search`。MCP 可执行文件通过集成的 mcpfs 参数解析器与 ioctl 通道调用同一执行后端，可直接运行并使用 `--help`。FUSE 仅在经过授权的 `read` 取得文件描述后生成包装脚本。

原生可执行文件通过 FUSE 暴露原始字节，直接运行时由挂载电脑的内核执行，需要可读取的程序字节及兼容运行环境。纯执行授权可以通过在线 `exec` 运行文件而不暴露字节，但不能使用这条依赖读取的 FUSE 路径。需要在发布设备执行时，用在线 `shell` 的 `exec`。详细示例、平台要求、写入限制见[本地挂载说明](mcpfs.zh-CN.md)。

### Windows 命令行：前台开启，仅账号本人直连

在普通、未提权的 Windows 交互桌面上，为更新后的 **原生 OAuth 中继**显式启用 CMD 或 Windows PowerShell：

```powershell
ssmcp --windows-shells-capabilities
ssmcp --windows-shell cmd --windows-shell powershell --device-code github-123@receiver.example
```

能力探测只检查本机进程和系统程序，不联网。发布端会等待中继在已验证的连接上确认支持。
旧中继、Meter/Worker 模式、LAN token、别名、后台服务或提权进程不支持此功能。

控制端用同一个 OAuth 账号单独登录，指定准确设备名；第一个未命名设备使用 `default`：

```sh
ssmcp route login github-123@receiver.example --device-code
ssmcp route terminal github-123@receiver.example default cmd 'echo ready'
ssmcp route terminal github-123@receiver.example default powershell '$PSVersionTable.PSVersion.ToString()'
```

命令行不属于共享挂载；授权分享、别名、普通 `exec`、其他账号以及工作负载凭证不能调用。命令以发布端
Windows 用户身份运行，限制时长和输出；不提供 Windows 文件或网络沙箱。停止前台发布即可关闭该入口。

## 7. 原子地维护配置

```sh
ssmcp config path
ssmcp config add /mounts/~1docs \
  '{ source = "~/Documents", mode = "0700" }' --fragment 20-docs.toml
ssmcp config set /mounts/~1docs/mode 0500 --string
ssmcp config validate
ssmcp config unset /mounts/~1docs
```

配置键使用 JSON pointer，路径名中的 `/` 写为 `~1`。每次更改在锁内读取最新配置，校验主文件与 `.d` 片段的组合，再原子替换目标文件。失败不会把未通过校验的候选内容写进正式文件。数组与跨文件表的编辑约束见[配置命令说明](cli-management.zh-CN.md)。

扫描已有 MCP 配置与生成候选配置各做一个动作：

```sh
ssmcp config scan
ssmcp config generate --source codex --mount --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp -F ./candidate.toml shell 'ls /'
```

扫描不启动上游程序。生成器写入导入引用，只有后续明确运行或发布才会连接对应来源。原生文件替换与创建提交完整文件；追加、多个文件操作、多个账号退出不构成一个全局事务。执行失败也不会自动重放，因为上游可能已经完成操作。

## 旧配置怎样改

此版本直接采用新模型，普通配置解析器不保留旧类型语法。

| 旧写法或概念 | 新写法 |
| --- | --- |
| `!bash` 或 CLI 挂载 | 本地可执行文件路径，例如 `{ source = "/usr/bin/bash", mode = "0500" }`。 |
| `file:/path`、`dir:/path` | `source = "/path"`，文件类型由系统识别。 |
| 技能、技能文件夹 | 普通文件或目录，例如 `source = "~/.agents/skills"`。 |
| 空 Meta MCP | 不填写 `source` 的普通虚拟目录。 |
| 先选 MCP 再调用工具 | `exec /完整路径/工具名 {参数}`。 |
| `read_only` | 按目标文件和目录分别设置实际需要的权限，不机械替换成递归权限。 |

例如把目录节点设为 `0555` 会限制目录项创建和替换，但不能据此推断其中每个文件都不可追加。迁移时检查来源文件的实际权限与接收端分享范围，再执行 `config validate`。

## Meter 公共资源与管理员入口

支持此功能的已认证 Meter 中继，`ls /_users` 包含系统所属的 `public` 目录。用 `read /_users/public/announcement` 阅读服务器公告，`exec /_users/public/health {}` 仅返回固定服务、版本、可用性摘要。该命名空间拒绝文件和 ACL 修改、任意命令、网络及发布端访问；历史同名账号保留，虚拟公共资源遇同名冲突明确停止。

配置中明确授权的管理员可发现 `/_admin`，使用 `exec /_admin/manage {}` 获取管理入口，也可提交 announcement、ban、quota_adjust 的类型化 JSON 预览，MCP token 不直接变更账号状态。实际修改走原独立账户管理 token 或浏览器管理员会话，Meter 复核角色和策略。额度仅为本地月度字节（Quota/Prepaid 模式），不涉及 LMM 钱包或模型积分。

使用同一已认证的远程 FUSE 挂载即可读取挂载目录中的 `_users/public/announcement`、执行 `_users/public/health {}`。管理员还可发现 `_admin/manage`，它只返回操作预览和独立授权的管理入口。可执行描述符遵守通用分段读取及脚本协议，FUSE 内核和服务端均检查访问权限及只读模式。

系统命名空间默认关闭。独立部署先安装兼容的新 Meter 读取器，离线完成同名冲突与账本格式预检，再由管理员明确启用 Meter 顶层 `system_resources_v1 = true` 和 SSMCP 中继 `[meter].system_resources_v1 = true`。中继通过已认证的 Meter 通道验证版本及启用状态。未协商该功能时保留既有用户目录及挂载 ACL。回退功能时使用兼容读取器并保留当前完整账本，禁止用旧读取器或过期额度快照覆盖已提交记录。
