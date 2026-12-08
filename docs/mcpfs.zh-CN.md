# 本地 MCP 文件系统

Linux 上的 SSMCP 可以一边向 ssmcpd 转发 MCP，一边通过内置的 OpenAI mcpfs 将同一组路由挂载为本地目录。文件系统和工具执行助手都包含在 `ssmcp` 二进制中。

## 配置目录

在发布端 `config.toml` 中添加顶层配置：

```toml
[mcpfs]
directory = "~/MCP"
```

随后使用平常的命令启动发布端，例如 `ssmcp your-name@mcp.example.com`。系统需要可访问的 `/dev/fuse`、FUSE 3 的 `fusermount3` 和 Bash；Arch Linux、Debian、Ubuntu 对应的运行包均为 `fuse3` 与 `bash`。

相对路径以配置文件所在目录为基准，`~/` 使用发布账号的主目录。SSMCP 会创建缺失的目录；挂载点须为空目录，已有挂载或末级符号链接会得到明确错误。

同时发布到多个服务器时，通过 `target` 明确选择本地目录使用哪一组路由：

```toml
[background]
targets = ["standalone", "api"]

[mcpfs]
directory = "~/MCP"
target = "standalone"

[hosts."your-name@mcp.example.com"]
alias = "standalone"

[hosts."your-name@api.example.com"]
alias = "api"
```

`target` 接受别名或 `user@host`。两个远端继续转发，本地目录包含所选目标的公共挂载及主机专属挂载。

## 使用

每个 MCP、CLI 或独立技能挂载对应一个服务器目录。`/notes` 对应 `notes/`，`/team/notes` 对应 `team%3Anotes/`，挂在根路径的 MCP 对应 `root%3A/`。mcpfs 还会按服务公布的内容生成合并的 `tools/`、`resources/` 和 `skills/`。

例如 `/notes` 服务公布了 `search` 工具：

```sh
ls ~/MCP/notes/tools
~/MCP/notes/tools/search --help
~/MCP/notes/tools/search --query "项目笔记"
```

资源文件可以用 `cat`、`head` 等普通命令读取。SSMCP 原有的 `file:`、`dir:` 挂载继续通过原生 MCP 文件接口访问；本地 mcpfs 根据 MCP 服务公布的目录生成文件。

文件系统本身只读，执行 `tools/` 下的文件仍会发起 MCP 工具调用。发布端配置的 `read_only` 限制继续控制这些调用。远端客户端和本地 mcpfs 共用路由定义与权限检查；stdio 会话仍按 MCP 客户端分别建立。

## 生命周期

保存发布端 TOML 后，SSMCP 更新路由并重新挂载文件系统。修改 `directory` 会移动挂载；修改 `target` 时，原目标释放目录后再由新目标接管；删除 `[mcpfs]` 会卸载；发布端正常退出也会卸载。手动运行 `fusermount3 -u -- ~/MCP` 后，日志会记录卸载状态；修改并保存配置或重启发布端即可恢复。

挂载时会发现工具和资源目录，工具名称与参数定义在重新挂载时刷新。发现服务或 FUSE 挂载失败时，错误写入发布端日志，HTTPS 转发继续运行；已有目录内容保持原样。

工具调用和资源读取的期限为 300 秒。stdio 服务因空闲而被回收后，下次文件系统请求会重新初始化会话。本地桥仅监听回环地址，使用每次启动独立生成的内存令牌，并限定到所选 MCP 路由。

实现固定使用 [OpenAI mcpfs](https://github.com/openai/mcpfs) 提交 `48b359f59fb58b7d679594d42dadaa205fd2e62c`，Apache-2.0 许可证、归属及适配记录位于 `vendor/mcpfs/`。`tests/mcpfs.py` 使用临时证书、本地 ssmcpd 与真实 FUSE 挂载，验证双通道调用、长调用、权限、会话恢复、配置重载、多目标双向切换和退出清理；运行方式见 [English guide](mcpfs.md)。

本次[验证记录](validation/mcpfs-2026-12-08.json)列出对应源码提交、命令、环境和二进制摘要。
