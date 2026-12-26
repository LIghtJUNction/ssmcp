# 同一棵文件树：shell 与 FUSE

[English](mcpfs.md) · [入门指南](getting-started.zh-CN.md)

SSMCP 0.20.0 对外只有文件、目录和权限位。在线 MCP 入口只提供一个 `shell` 工具，Linux 则可通过集成的 OpenAI mcpfs 执行助手和 FUSE 适配器挂载相同路径。`/team/notes/search` 在本地仍是这个路径，不增加分类目录，也不把斜线替换成冒号。

## 架构关系：一源双出口

`mcpfs` 既**不是**“把本地 FUSE 目录发布到中继”，也**不是**“先挂载成 `mcpfs` 再发布”。发布端启动时，由配置（`config.toml` + `config.d/*.toml`）构造唯一的内存核心 `PublisherProxy`，两个出口并行消费同一个核心：

```text
config.toml + config.d/*.toml（含插件片段）
                 │
                 ▼
          PublisherProxy（虚拟文件树 + 统一文件/MCP 操作层）
            ├── tunnel::Client ──▶ HTTPS 隧道 ──▶ ssmcpd ──▶ 远端 MCP `shell`
            └── mcpfs::Service ──▶ Linux FUSE ──▶ 本机目录（如 ~/MCP，可选）
```

- **发布链路不依赖 FUSE**：中继和远端智能体直接访问 `PublisherProxy`；即使关闭 `[mcpfs]`、挂载目录冲突或手动卸载，远端发布仍正常运行。
- **本机挂载是同源视图**：在 Linux 读写或执行本机挂载目录时，FUSE 适配器直接调用 `PublisherProxy` 的共享操作层（[src/client/mcpfs.rs](../src/client/mcpfs.rs)）；热重载配置或启用插件后，远端 `shell` 与本机目录同步看到同一棵树。
- **两个挂载方向的区别**：
  - **发布端本地挂载**（`[mcpfs]` 或 `ssmcp mount ~/MCP`）：把本机发布树同时投影为本机 Linux 目录。
  - **消费端远端挂载**（`ssmcp mount ~/RemoteMCP --remote https://.../mcp --token-env ...`）：把远端中继上已发布的 `shell` 树反向投影到另一台 Linux 机器的本地目录。
- **标准路径约定**：SSMCP **没有硬编码默认挂载目录**——未配置 `[mcpfs]` 时默认关闭，启用时 `directory` 必填。文档约定本机发布树挂到 `~/MCP`，远端消费树挂到 `~/RemoteMCP`；配置可放在主文件 `~/.config/ssmcp/config.toml` 或同级片段（如 `~/.config/ssmcp/config.d/50-mcpfs.toml`）。
- **磁盘占用与清理边界**：本地挂载目录本身不复制一份额外数据，它直接映射背后的真实目录（例如 `"/transfers"` 映射本地传输目录）。SSMCP 只清理过期或未完成的传输暂存票据，**不会自动删除已完成落盘的普通文件**；若传输目录长期高频接收大文件，建议配合宿主机定时保留/配额清理机制（优先移入回收站、保留活跃与标记文件）。

## 配置文件树

本地来源会自动识别为文件或目录。省略来源就建立虚拟目录。包含 `SKILL.md` 的目录按普通目录使用。

```toml
[mounts]
"/notes" = { source = "./notes", mode = "0755" }
"/guide.txt" = { source = "./guide.txt", mode = "0444" }
"/skills" = "./skills"
"/empty" = { mode = "0555" }
```

挂载前，在 `config.toml` 同目录创建这些来源：

```sh
mkdir -p notes skills
printf 'A note\n' > notes/today.txt
printf 'Shared guide\n' > guide.txt
```

`source` 的相对路径以配置文件所在目录为基准。`mode` 限制当前挂载节点的权限，不修改源文件的系统权限。目录的权限不会递归套用到子文件：目录没有 `w` 时不能创建或原子替换目录项，已有子文件能否追加仍取决于该文件的 `w`。

MCP 连接也是目录。先声明连接，再用显式的 `resource:` 来源引用挂到路径：

```toml
[resources."/services/notes"]
url = "http://127.0.0.1:3000/mcp"

[mounts]
"/notes-service" = "resource:/services/notes"
```

已有 `[mounts]` 表时，把条目合并进去。`resource:` 标明已配置的连接，绝对本地路径仍表示本地路径。HTTP 服务需要已经运行；stdio 连接使用其原有的 `command`、`args` 定义。服务的 `search` 工具成为可执行文件 `/notes-service/search`，公布的资源文件与它并列。本地可执行程序直接填写普通文件路径。

## 不登录，直接操作本地树

```sh
ssmcp -F ./config.toml shell 'ls /'
ssmcp -F ./config.toml shell 'stat /notes/today.txt'
ssmcp -F ./config.toml shell 'read /notes/today.txt'
ssmcp -F ./config.toml shell 'write {"path":"/notes/today.txt","text":"Updated note\n"}'
```

每条命令读取本地配置，完成一次操作后退出，不启动发布连接，也不需要接收端。在 `shell` 后加 `--target ALIAS`，可选择该目标的专属挂载。用引号包住整条命令，避免操作系统 shell 解释其中的 JSON。

## 在 Linux 本地挂载

运行环境需要 `/dev/fuse`、FUSE 3 的 `fusermount3` 和 Bash。Arch Linux、Debian、Ubuntu 对应的包均为 `fuse3` 与 `bash`。文件系统适配器和 mcpfs 执行助手包含在 `ssmcp` 程序内。

```sh
ssmcp -F ./config.toml mount "$HOME/MCP"
```

保持这个前台进程运行，在另一终端使用：

```sh
ls "$HOME/MCP/notes"
cat "$HOME/MCP/notes/today.txt"
printf 'Edited through FUSE\n' > "$HOME/MCP/notes/today.txt"
cat "$HOME/MCP/skills/SKILL.md"
```

最后一条命令适用于你已创建该文件的情况。本地文件来源不要求登录或联网；MCP 来源仍需建立自身连接。`ssmcp -F ./config.toml mount "$HOME/MCP" --target work` 会选择目标专属挂载，不会因此连接发布接收端。

挂载点不存在时会创建；它必须为空目录，不能已经被挂载，也不能是末级符号链接。命令行中的相对挂载点以当前终端目录为基准。按 Ctrl-C 停止进程并卸载，或运行 `fusermount3 -u -- "$HOME/MCP"`。

## 使用在线 shell

用 `ssmcp -F ./config.toml your-name@mcp.example.com` 发布配置的文件树。在 MCP 客户端添加 `https://mcp.example.com/mcp`，授权消费者连接，然后调用唯一的 `shell` 工具：

```json
{"command":"ls /notes-service"}
```

```json
{"command":"read /notes-service/search"}
```

```json
{"command":"exec /notes-service/search {\"query\":\"project notes\"}"}
```

`cd`、`pwd`、`chroot` 操作当前 shell 会话的目录。执行直接指定文件路径，不需要先选中 MCP。路径包含空格时使用 `exec {"path":"/a directory/search","args":{"query":"notes"}}`。子 MCP 的原始端点不属于公开接口。

Linux 命令行也能使用同一个远端 shell，凭据由独立的消费者环境变量明确传入：

```sh
read -rs -p 'MCP access token: ' SSMCP_MCP_TOKEN
printf '\n'
export SSMCP_MCP_TOKEN
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'ls /'
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'exec /notes-service/search {"query":"project notes"}'
```

该令牌必须允许消费这个 MCP 入口。发布端的登录记录不会被拿来充当消费者凭据。CLI 读取指定的进程环境变量，不启动消费者 OAuth 登录流程，也不自动刷新该令牌。

## 把远端原树挂到本地

沿用上面的消费者令牌：

```sh
ssmcp mount "$HOME/RemoteMCP" \
  --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN
```

在另一终端中，远端 `/notes-service/search` 对应本地文件 `$HOME/RemoteMCP/notes-service/search`：

```sh
ls "$HOME/RemoteMCP/notes-service"
"$HOME/RemoteMCP/notes-service/search" --help
"$HOME/RemoteMCP/notes-service/search" --query 'project notes'
cat "$HOME/RemoteMCP/notes/today.txt"
```

远端适配器通过原有 `shell` 入口完成列目录、查属性、读写与执行，不会再把 shell 本身变成另一棵 `tools/shell` 树。发布机器和接收端需要保持可用。消费者会话关闭或过期时，操作返回错误；使用有效令牌重新挂载，不要据此假定上一次写入或执行没有发生。

当前版本的远端 CLI shell 和 FUSE 挂载要求 Linux。其他受支持平台仍可发布本地树，并通过 MCP 客户端使用在线 `shell`。

## 读取、执行与权限位

| 文件 | 在线或本地 `ssmcp shell` | Linux FUSE |
| --- | --- | --- |
| 本地数据文件 | `read` 返回文件字节，`write`、`create`、`append` 修改源文件 | 普通读取与已支持的写入操作访问同一源文件 |
| 本地可执行文件 | `exec` 在提供该文件树的电脑上运行程序 | 暴露原始字节，`./program` 由挂载电脑的内核运行 |
| MCP 可执行文件 | `read` 返回 JSON 描述与参数定义，`exec` 调用工具 | 读取获得 mcpfs 执行脚本，运行脚本向同一后端发送 `exec` |
| MCP 资源文件 | `read` 获取服务公布的资源 | 普通流式读取取得相同字节；上游未公布大小时，`stat` 的大小可能为零 |
| 目录 | 用 `ls`、`cd`、`stat` 操作 | 普通目录查找与枚举 |

需要在远端发布机器运行本地程序时，用 `ssmcp shell --remote … 'exec /path {"args":["argument"]}'`。从远端 FUSE 挂载直接执行程序字节，会在挂载电脑上运行，因此该电脑需要兼容的程序格式、解释器与动态库。

在线执行检查 `x`，不要求同时具备 `w` 或 `r`。FUSE 的本地执行先要读取原生程序字节，所以只有 `x`、没有 `r` 的来源不能走这条本地执行路径。原生文件的在线执行后端目前实现于 Linux 和 Android。

MCP 执行脚本复用 mcpfs 的 `--help`、带类型的 `--name VALUE` 参数、JSON 对象参数和标准输入。参数定义位于扩展属性 `user.mcp.input_schema`，输出定义存在时位于 `user.mcp.output_schema`。脚本与 JSON 描述是同一个可执行文件的两种呈现，最终使用同一执行后端。集成的 ioctl 协议把每次调用绑定到打开的文件；读取文件本身不会触发工具执行。

`stat`、`ls` 只提供属性与可执行内容的 MIME 标记，不提供参数定义或说明正文。FUSE 通过另一次必须经过 `r` 检查的 `read` 获取描述。只有查看属性或执行的授权，不会因此获得参数定义。适配器读取的单个描述上限为 1 MiB。

文件读取需要 `r`，写入需要 `w`，执行需要 `x`。穿过目录需要 `x`，列举目录需要 `r+x`，创建或原子替换目录项需要父目录的 `w+x`。本地内核检查展示的 mode，共享操作层继续检查来源限制与远端授权。

## 写入与原子性

替换、创建复用共享原生文件实现的原子操作。FUSE 先缓存可写文件，在 `flush` 或 `fsync` 时提交替换。`O_APPEND` 的追加缓冲只提交一次；重复刷新不会重复追加同一批字节。后端在报告成功前完成文件同步。

替换缓冲上限为 256 KiB，与 `write`、`create` 一致；每批追加缓冲也限制为 256 KiB。更大的更新返回 `EFBIG`。读取采用有界分段，可以读取更大的文件。应用通过 `fsync` 获知当前缓冲更新是否成功提交。

一串文件操作不是一个事务。以截断方式打开文件，可能在后续缓冲写入前就把文件清空。追加或同步失败时，部分字节可能已经到达来源。错误会保留在当前打开句柄上，后续 `flush`、`fsync` 或关闭不会重放这次结果不确定的操作；决定重试前先检查源文件。

适配器实现了路径查找、列目录、读取、可执行文件调用、文件创建、缓冲替换、追加、截断和刷新/同步。它尚未提供完整 POSIX 修改接口：创建/删除目录、重命名、硬链接、任意时间戳或所有者修改不在已实现范围内。对未截断的文件做局部更新时，需要先能读取原内容，以便在替换时保留未修改的字节。修改权限取决于 shell 后端支持的操作；有 `w` 位不代表每个 POSIX 系统调用都已实现。

## 发布时自动挂载

在主配置 `~/.config/ssmcp/config.toml` 或同级片段目录（例如 `~/.config/ssmcp/config.d/50-mcpfs.toml`）增加顶层 `[mcpfs]` 表。该功能默认关闭，没有硬编码默认目录；文档推荐使用 `~/MCP`：

```toml
[mcpfs]
directory = "~/MCP"
```

发布进程启动时会挂载自己的文件树。这个表中的相对路径以主配置文件目录为基准，`~/` 使用发布账号的家目录。同时向多个 `[background].targets` 目标发布时，**必须**用 `target` 明确选择本地使用的树（否则配置校验会拒绝）：

```toml
[background]
targets = ["work", "personal"]

[mcpfs]
directory = "~/MCP"
target = "work"

[hosts."your-name@mcp.example.com"]
alias = "work"

[hosts."your-name@other.example.com"]
alias = "personal"
```

保存发布端配置或 `.d` 片段后，运行中的发布端会自动热重载并刷新挂载（无需重启服务）。修改 `directory` 会移动自动挂载点；修改 `target` 会等前一个目标卸载后交接；删除 `[mcpfs]` 会卸载。挂载失败会记录错误，发布连接继续工作。目标目录不为空时保留其中的内容。发布进程正常退出时会卸载文件系统。

独立的本地 `mount` 命令也通过同一发布代理监视配置变化，其挂载点始终是命令行指定的目录。手动卸载发布进程的自动挂载后，日志会记录状态；重载配置或重启发布进程即可再次挂载。

目录发现可以为后续操作重新连接已退出的后端。执行失败不会自动重放工具调用。远端认证仍受所提供的消费者令牌与会话约束。

## 实现与验证

共同语义由[文件操作层](../src/proxy/filesystem.rs)、[shell 解析器](../src/proxy/shell.rs)与[原生文件操作](../src/config/native.rs)定义。[FUSE 适配器](../src/client/mcpfs/fuse.rs)经[本地/远端适配层](../src/client/mcpfs.rs)调用这些操作。

仓库固定引入 [OpenAI mcpfs](https://github.com/openai/mcpfs) 提交 `48b359f59fb58b7d679594d42dadaa205fd2e62c`，复用其执行脚本生成器、参数解析器、ioctl 状态机和 MCP HTTP 传输。Apache-2.0 许可证、归属与适配记录见 [vendor/mcpfs](../vendor/mcpfs/README.ssmcp.md)。

[集成测试](../tests/mcpfs.py)使用真实 FUSE 挂载、离线客户端、隔离的 TLS 接收端和远端原树挂载，覆盖消费者与发布者凭据区分、原生字节与 ELF 执行、MCP 参数定义与错误、写入上限、fsync、后端退出、配置变更、目标交接与退出清理：

```sh
cargo test --locked --lib
cargo build --locked --bins
python3 tests/mcpfs.py --bin-dir /path/to/cargo/debug
```


## 选择 Linux 风格只读目录

以下命令仅适用于兼容客户端与实际宣布所需只读能力的中继；各中继的
启用状态不同：

```sh
ssmcp mount "$HOME/RemoteMCP" --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN --layout fhs --read-only
```

客户端先确认中继明确启用版本化的只读挂载能力；不支持或关闭时直接
拒绝挂载，不自动切回旧布局。当前只提供虚拟 `/home`、`/mnt` 及其
已授权设备资源，使用原有规范权限校验和有界读取。FUSE 挂载只读、禁止
执行，FHS 文件句柄通过直接 I/O 向服务端重新核对读取权限，元数据 TTL
保持为零。已交付给应用的数据无法收回，执行中的读取仍可能在撤销生效前
结束。此布局保留旧的本地配置和挂载路径，不启用工具调用脚本。公共目录、管理
目录、用户级 home 别名、写入和执行均另行处理。实际可用性以认证后的能力
声明为准，不根据版本号或网页布局推断。
