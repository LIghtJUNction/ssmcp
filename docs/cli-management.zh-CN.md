# 登录、退出与原子化配置命令

每条命令完成一个明确动作：登录保存授权，发布建立连接，退出清除本地凭据，扫描列出来源，生成写出候选配置。配置、服务器信任和登录记录分别管理。

[English](cli-management.md) · [返回 README](../README.zh-CN.md)

## 常用命令索引

每项任务优先使用一种写法。高级选项及平台专属选项见 `ssmcp --help`。

| 任务 | 命令 |
| --- | --- |
| 首次配置 | `ssmcp setup` |
| 本机已保存的账号状态 | `ssmcp auth list` |
| 配置位置 / 校验 | `ssmcp config path` / `ssmcp config validate` |
| 已声明的挂载 / 资源 | `ssmcp mount list` / `ssmcp resource list` |
| 浏览已授权文件系统的实际条目 | `ssmcp resource ls PATH` |
| 普通文件传输 | [`ssmcp transfer`](routing.md) |
| 本机管理的插件 | `ssmcp plugin list` |

登录和退出优先使用 `login`、`logout`，删除配置字段使用
`config unset`；保留原有分组写法及 `remove` 别名兼容。
`config validate` 输出 JSON，`--check-config` 保留可读校验输出。
本机配置声明和已保存账号状态不代表设备在线。

## 最短使用流程

把 `alice@receiver.example` 换成你的连接名与接收端地址。首次登录仍需核对服务器公钥指纹，并在浏览器或另一台已登录设备上完成授权。

```sh
# 只登录，成功后返回终端
ssmcp login alice@receiver.example

# 查看本机保存的登录和退出历史
ssmcp auth list

# 使用已保存的授权发布资源；Ctrl-C 结束本次前台发布
ssmcp alice@receiver.example
```

需要退出这份本地授权时执行：

```sh
ssmcp logout alice@receiver.example
ssmcp auth list
```

直接运行 `ssmcp alice@receiver.example` 保留原有行为：需要时登录，然后持续发布。`ssmcp login` 在授权保存后退出，适合先登录、后启动后台服务。Ctrl-C 结束前台发布会保留登录凭据。

## 登录与记录管理

| 命令 | 动作 |
| --- | --- |
| `ssmcp login alice@receiver.example` | 获取或复用授权，保存后退出。 |
| `ssmcp login alice@receiver.example --device-code` | 需要新授权时，明确使用设备码流程；已有有效凭据仍会复用。 |
| `ssmcp login alice@receiver.example --browser` | 需要新授权时，使用本机浏览器回调。 |
| `ssmcp auth list` | 离线显示本机的登录记录与退出历史。 |
| `ssmcp auth list --json` | 输出同一组记录的 JSON。 |
| `ssmcp logout alice@receiver.example` | 清除匹配记录的本地 OAuth 凭据，保留历史。 |
| `ssmcp logout --id ID` | 按列表中的完整记录 ID 退出。 |
| `ssmcp logout --all` | 逐条退出本机所有 OAuth 记录。 |
| `ssmcp auth forget alice@receiver.example` | 删除已退出的历史；仍有凭据时拒绝删除。 |
| `ssmcp auth forget --id ID` | 按完整 ID 删除已退出的历史。 |
| `ssmcp auth forget --all` | 删除全部已退出历史；仍保存凭据的记录需先执行退出。 |

`auth login` 和 `auth logout` 分别是 `login`、`logout` 的分组形式。登录、退出和删除历史都支持 `--json`；退出和删除历史必须明确指定目标、`--id ID` 或 `--all`。

### 看懂列表

`auth list` 读取本地状态，不连接接收端。一个记录可以列出多个入口；这些入口共用同一份授权。

| 字段或状态 | 含义 |
| --- | --- |
| `saved` | 本地存在凭据，访问令牌尚未到刷新时间。 |
| `refresh_required` | 访问令牌已到或接近刷新时间；后续登录或发布会尝试刷新。 |
| `logged_out` | 本地凭据已清除，只保留历史。 |
| `unreadable` | 此记录无法读取或解析；该项附带错误，其余记录仍会列出，命令返回非零。 |
| `credential_present` | 是否保存着本地凭据。 |
| `legacy: true` | 旧记录尚未补齐可读的目标信息。 |
| `targets` | 已识别的连接入口及各自的 `server_port`。 |
| `id` | 可用于 `--id` 的完整本地记录标识。 |
| `first_seen_at` | 新版首次识别该记录的时间，Unix 秒。 |
| `last_login_at` | 已知的最近一次新授权时间；未知时为 `null`。 |
| `last_used_at` | 建立或更新记录时的使用时间，不统计每次 MCP 请求。 |
| `logged_out_at` | 最近一次本地退出时间，Unix 秒。 |

`refresh_required` 不表示刷新令牌失效；列表也不报告设备是否在线。实际发布会检查服务器状态和授权。

旧版凭据文件只有哈希文件名。使用新版成功登录或连接后，客户端会补上入口信息；此前的登录时间保持未知。尚未识别的记录显示为 `legacy: target unknown`，仍可按完整 ID 或 `--all` 退出。

### 退出的作用范围

退出会在同一个凭据记录中原子移除访问令牌、刷新令牌和客户端凭据字段，保留不含这些秘密的历史。重复退出已退出的记录成功返回，JSON 中的 `changed` 为 `false`。

支持本机制的运行中发布端每 500 ms 检查本地授权状态。发现退出后，它关闭使用这份凭据的连接；多目标发布中的其他凭据继续工作。多个入口共用同一 `resource` 和授权服务器时，它们共用记录，退出会一并影响这些入口。随后重新登录生成新授权代次，旧发布进程不会因此恢复。

升级前已经启动的旧版进程需要升级并重启，才会识别这套退出机制。退出命令管理本机凭据，不调用服务端撤销接口；浏览器账号、其他设备的授权、配置文件和已信任服务器保持原状态。使用 `lan_token_file` 的局域网目标不使用这组 OAuth 命令，退出不会删除该文件。

登录记录属于执行命令的系统账号与状态目录。`-F FILE` 选择配置、别名和端口，不改变凭据目录；系统服务若使用独立的 HOME 或 `XDG_STATE_HOME`，应在相同运行环境下管理它的记录。

## 从命令行维护配置

先查看实际配置路径，再选择默认配置、明确文件或系统配置：

```sh
ssmcp config path
ssmcp config list
ssmcp -F ./work.toml config list
ssmcp config list --system
```

`-F FILE` 放在 `config` 前；`--system` 选择 `/etc/ssmcp/config.toml`，需要当前系统账号有相应文件权限。两者不能同时使用。

| 命令 | 输出和行为 |
| --- | --- |
| `config path` | 输出选中的主配置路径。 |
| `config list` | JSON，包含合并后的显式配置值、来源文件和字段来源。 |
| `config get KEY` | 输出一个 JSON 值；不存在时报错。 |
| `config add KEY VALUE` | 新增字段；已存在时报错。 |
| `config set KEY VALUE` | 新增或替换一个字段。 |
| `config unset KEY` | 删除字段；不存在时成功返回 `changed: false`。 |
| `config remove KEY` | 与 `unset` 相同。 |
| `config validate` | 校验主配置及 `.d` 片段，输出 JSON 校验结果。 |
| `config layout-check TARGET` | 只读预览 Linux 风格虚拟挂载名称，保留现有运行时挂载路径。 |
| `--check-config` | 保留原有校验入口，输出可读的来源文件列表。 |

`list` 展示用户明确配置的值，不补写默认字段。`list` 和 `get` 会返回配置中的实际值，包括用户自行写入的敏感值；不要把完整输出直接粘贴到公开问题中。

### 添加账号别名和修改字段

```sh
ssmcp config add /hosts/alice@receiver.example/alias work --string
ssmcp config set prefix /laptop --string
ssmcp config set /background/target work --string
ssmcp config get /hosts/alice@receiver.example
ssmcp config validate

ssmcp login work
ssmcp work
```

`--string` 把参数当作字符串。省略它时，值按 TOML 字面量解析，例如整数、布尔值、数组或内联表：

```sh
ssmcp config set /hosts/alice@receiver.example/server_port 8443
ssmcp config set /background/target work --string
ssmcp config unset /background/target
ssmcp config set /background/targets '["work", "bob@other.example"]'
```

上例从单目标改成多目标时，先删除 `target`，再设置 `targets`；每一步都满足配置约束。数组整体替换，不支持按数组下标编辑。

`KEY` 可以是顶层字段名，也可以是 JSON pointer。斜杠分隔层级；字段名内部的 `/` 写为 `~1`，`~` 写为 `~0`。例如挂载路径 `/notes` 对应键 `/mounts/~1notes`：

```sh
ssmcp config add /mounts/~1notes /srv/notes --string \
  --fragment 20-notes.toml
ssmcp config set /mounts/~1notes /srv/shared-notes --string
ssmcp config unset /mounts/~1notes
```

`~1` 只属于配置编辑器的 JSON Pointer。TOML `[mounts]` 中的键仍然是 `"/notes"`，专用挂载命令直接使用路径（`ssmcp mount show /notes`）。嵌套挂载键 `/notes/archive` 仅在编辑配置字段时写成 `/mounts/~1notes~1archive`。

路径示例需要换成你的实际目录。新字段默认写入主文件；`--fragment 20-notes.toml` 明确把它放到主文件旁的 `.d` 目录。已有字段会写回其唯一来源文件，保留其他片段和已有注释。字段已在其他文件时，显式选择错误片段会报出来源；删除或替换跨多个文件的整张表时，需要改为逐个叶子字段操作。

配置更改经过组合校验后才落盘。挂载更改遵循现有重载规则；目标、端口、CA 或设备名等连接设置需要重启发布端。参见[模块化配置](configuration.d.md)。

## 管理挂载和资源

自 v0.30.25 起，已移除内置中继云端上下文及虚拟 `/_skills`、`/AGENTS.md`、`/SKILLS.md` 路径。根目录仅展示实际挂载的资源，用户可自由挂载自己的 `/AGENTS.md` 或 `/SKILLS.md`；以 `/_` 开头的顶层路径保留给服务端挂载。

```sh
ssmcp mount list
ssmcp mount add /notes /srv/notes --mode 0500 --fragment 20-notes.toml
ssmcp mount show /notes
ssmcp mount set /notes /srv/new-notes
ssmcp mount set /notes --mode 0700
ssmcp mount remove /notes

ssmcp resource list
ssmcp resource add /local/example '{ command = "/usr/local/bin/example", args = ["--stdio"] }'
ssmcp mount add /example resource:/local/example
ssmcp resource show /local/example
ssmcp mount remove /example
ssmcp resource remove /local/example
```

请将示例路径换成自己的实际路径。命令输出 JSON；add 只新增，set/remove
要求声明已存在。mount set 只修改明确传入的来源或权限，并兼容旧字符串写法。
新挂载默认为仅属主可访问的 `0700`；如 `0500` 没有写入位，但实际访问仍须
符合文件系统与接收端权限。空来源表示虚拟目录。

mount list 默认列出共享与主机专属配置；`--host ALIAS|USER@HOST` 查看共享
和指定主机。show、修改命令默认选择共享范围，传入 --host 时只修改指定
主机声明。导入配置读取名称并标记不可直接编辑，修改导入资源需回到原文件。
resource list/show 仅显示类型、名称、声明来源和挂载引用，不显示命令参数、
URL、环境变量、请求头或凭据；resource set 明确整体替换内联 TOML 声明，
有挂载引用时不允许删除资源。导入字段 `import_source` 指明原配置。导入文件不可用而无法检查名称冲突时，拒绝新增。
敏感值应通过配置文件或环境变量引用设置，不要把密钥直接作为命令行参数。

使用 `ssmcp -F FILE mount ...` 或 `ssmcp resource ... --system` 选择持久
配置；`--fragment NAME.toml` 选择新增字段的片段或原有字段所属片段。编辑
复用 config 的锁、原子写入与一致性校验，保留无关字段及注释。
这些管理命令不登录、不执行资源、不启动发布、不重启服务；运行中的发布端
可以按照原有监听规则重载配置。

```sh
ssmcp resource ls /notes
ssmcp resource ls /notes --target work
ssmcp resource ls /_users/<owner>/device --remote https://receiver.example/mcp --token-env MCP_TOKEN
```

resource ls PATH 通过现有文件系统 shell 枚举一级真实条目，沿用原权限检查。
显式选择 MCP 资源时可能启动该资源已声明的服务，选择远端须具备已有消费端授权。
仅列举配置声明不会额外访问网络；不带路径的 resource ls 等同 resource list。
旧版 `ssmcp mount DIRECTORY` Linux FUSE 功能保留；若目录名为 list，
请使用 `./list`。

## 扫描已有 MCP 配置

扫描只读取已知的本地配置文件，输出来源名、路径、服务数量及错误。它不扫描网络、不启动 MCP 程序，也不写入 SSMCP 配置。

```sh
ssmcp config scan
ssmcp config scan ~/.codex/config.toml /path/to/mcp.json
```

不传路径时，检查当前系统账号的以下位置；不存在的文件跳过：

| 来源名 | 默认路径 |
| --- | --- |
| `codex` | `~/.codex/config.toml` |
| `claude` | `~/.claude.json` |
| `pi` | `~/.pi/agent/mcp.json` |
| `pi-adapter` | `~/.pi/agent/mcp-adapter.json` |
| `gemini` | `~/.gemini/settings.json` |
| `cursor` | `~/.cursor/mcp.json` |
| `shared` | `~/.config/mcp/mcp.json` |

解析沿用现有导入格式：TOML 的 `mcp_servers`，以及 JSON 的 `mcpServers` 或 `servers`。结果只含数量和来源信息，不输出服务配置、令牌或环境变量内容。扫描单个文件失败时，结果中会包含该项的 `error`；脚本应检查这些逐项结果，不能只检查扫描命令的退出码。

## 生成候选配置，再选择它运行

先扫描并选择来源，然后生成独立文件。下面明确选择 Codex，并用 `--mount` 把导入服务按名字挂到 `/codex` 前缀下：

```sh
ssmcp config scan
ssmcp config generate --source codex --mount \
  --target alice@receiver.example --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp -F ./candidate.toml config list

ssmcp -F ./candidate.toml login alice@receiver.example
ssmcp -F ./candidate.toml --background
```

`generate` 生成 `[[imports]]` 文件引用，使用源文件的绝对路径，不复制其中的密钥。省略 `--mount` 时，导入项写为 `mount = false`；这些服务会登记为可引用的资源，需另配挂载或显式启用自动挂载后才会发布。`--target` 只写入后台目标，不执行登录或启动服务。

重复传入 `--source` 可以选择多个来源，也可以指定实际文件路径：

```sh
ssmcp config generate --source codex --source claude
ssmcp config generate --source /path/to/mcp.json --output ./candidate.toml
```

不传 `--source` 时，生成器检查全部已知位置，跳过无效来源并在 stderr 说明。显式指定无效来源时会报错。没有 `--output` 时，TOML 写到 stdout；有 `--output` 时，候选配置校验后原子创建。文件已存在时，需要明确加 `--force` 才会替换：

```sh
ssmcp config generate --source codex --mount \
  --target alice@receiver.example --output ./candidate.toml --force
```

`--force` 替换选定文件的全部内容，适合明确重建候选文件。维护现有配置时使用 `add`、`set`、`unset`，保留模块结构。直接使用 shell 的 `>` 写入正在使用的配置会先截断文件；保存候选配置优先使用 `--output`。

## 脚本输出与原子性

认证命令添加 `--json` 后输出结构化结果。配置查询、增删改、校验和扫描默认输出 JSON，也接受 `--json`；`config path` 输出路径，`config generate` 输出 TOML。诊断写到 stderr。原有 `config read/save/tree/mount/resource` 编辑器接口继续可用，其中 `save` 接收 JSON 请求，成功时没有 stdout 输出。

```sh
ssmcp auth list --json
ssmcp logout work --json
ssmcp config get prefix
ssmcp config set prefix /laptop --string --json
```

| 退出码 | 含义 |
| --- | --- |
| `0` | 操作完成，包括幂等的无变化结果。 |
| `1` | 配置、文件、授权或运行失败。 |
| `2` | 命令用法错误，例如缺参数或未知选项。 |
| `130` | 独立登录等待期间被中断。 |

单次配置修改在锁内读取最新状态、修改一个目标文件并校验完整组合，随后写入同目录临时文件、同步并原子替换。并发 CLI 修改会按锁串行执行；校验失败不会把候选内容写入正式文件。

单个凭据记录也使用稳定锁和原子替换。`logout --all` 逐记录处理并汇总结果，坏记录会单独报错并继续处理其余记录，有失败时返回非零；各记录的成功结果已经生效，命令不提供跨全部记录的整体回滚。退出与删除历史分别执行，避免把“保留已登录过什么”和“清除凭据”混成一个动作。

更多帮助：

```sh
ssmcp --help
ssmcp auth --help
ssmcp config --help
```


## 环境诊断（`doctor`）

不建立网络连接即可检查本地 SSMCP 版本、平台、当前配置有效性、后台目标以及挂载/冲突统计：

```sh
ssmcp doctor
ssmcp [-F FILE] doctor --json
```

## 原生程序更新

手动安装的 Linux、macOS、Windows 原生程序可直接使用内置更新命令：

| 命令 | 行为 |
| --- | --- |
| `ssmcp update --check` | 下载、验证候选版本，但不替换已安装程序。 |
| `ssmcp update` | 更新客户端至官方最新稳定版。 |
| `ssmcpd update` | 更新接收端至官方最新稳定版。 |
| `ssmcpd update --version v0.29.2` | 指定发布版本，允许明确选择降级。 |
| `ssmcp update --rollback` | 无须联网，恢复上一版本；接收端使用 `ssmcpd update --rollback`。 |
| `ssmcpd update --dir /usr/local/bin` | 明确指定现有的手动安装位置。 |

更新器复用内置的官方安装脚本，从 GitHub 获取 SHA256SUMS；镜像仅提供公开二进制下载。先验证程序身份和版本，再在目标文件系统暂存。每个组件独立加锁，防止并发更新；重复更新相同程序不产生新备份，拒绝隐式降级。下载失败保留旧程序。每个组件只保留一个上一版本，回滚不联网、不切换回新版。

Unix 使用原子文件替换，运行中的进程继续使用旧映像；Windows 先重命名旧映像再发布新文件，可能保留一个仍在使用的退休映像，待旧进程退出后清理。若 Windows 在重命名时中断，先从保留的退休映像恢复原路径再启动。检查更新也需要目标目录的暂存权限。

更新不会改动配置、登录授权和服务端信任，也不会自动重启。单个接收端无法把内存中的 MCP 会话与执行中的命令迁移到新进程。多个独立中继应逐个激活，先确认其他路由可用，验证新连接再切换下一个。不要直接重启承载唯一运维连接的发布端或中继。后台进程重启后才启用新映像，需要核对实际运行版本，不能仅凭磁盘上的 CLI 版本判断。

包管理器安装的程序应由包管理器升级（默认拒绝直接覆盖 /usr/bin）。Android 使用 Magisk/KernelSU 模块管理器。首次仅安装接收端时，install.sh 使用 `--component ssmcpd`，install.ps1 使用 `-Component ssmcpd`。

### 重启 systemd 服务前

通过挂载的 Shell 启动的应用，即使 Shell 已断开，也可能随服务重启而关闭。请在设备上查看服务的进程树，按服务类型选择一条命令，并替换为实际的服务名。

```sh
# 系统服务
systemd-cgls --no-pager --unit=ssmcp.service
# 用户服务
systemd-cgls --no-pager --user-unit=ssmcp.service
```

先保存打开的文件，等正在执行的任务完成后再重启。需要跨重启运行的任务，建议单独建服务或从独立的本地会话启动。保留另一种访问设备的方式，确认当前连接恢复后再重启下一个中继。

## 网页账号、邮箱登录与 Passkey 绑定

- 网页端 `/account/admin` 支持邮箱一次性登录链接（无需复制验证码），并可管理已绑定的邮箱、OAuth 登录与 Passkey（至少保留一种登录方式）。
- 邮箱回调采用二次确认消费（`GET /auth/email/callback` -> `POST /auth/email/consume`），避免邮件客户端预取提前失效。

## `wasmcp` 插件检查

- `ssmcpd --inspect-wasm <path.wasm> [--json]`：在默认拒绝沙箱中校验 `wasmcp` WebAssembly Component、计算 SHA-256、列出导出工具并输出 `[[tools.wasm]]` 配置片段（见 [wasmcp 插件指南](wasmcp-plugins.zh-CN.md)）。
