# SSMCP 0.26.0

## 中文

**升级前请确认谁可以执行 Shell。** 模块的 `/bash` 和原有的 `/bin/sh` 入口现在以 UID 9999 启动 Bash。默认 `auth = "none"` 允许任何能执行 Shell 的用户通过 `sudo` 免验证运行任意 root 命令。依赖直接 root 身份的脚本需要相应调整。

- 在 Magisk 或 KernelSU 的「操作 → Bash 与 sudo」里编辑 `/data/adb/ssmcp/shell.toml`。可选强生物识别、锁屏凭据、两者任选或禁用 sudo。免验证例外按程序绝对路径和全部参数匹配，`deny` 禁用所有例外。
- 交互验证需要 Android 11 及以上，以及使用 Root 模式的 [SSMCP Android 0.2.9](https://github.com/LIghtJUNction/ssmcp/releases/tag/android-v0.2.9)。在悬浮卡片里核对命令，再交给系统验证。缺少兼容应用时，需验证的请求会被拒绝，可点「安装或检查应用」补装。
- 用 `jq` 处理 JSON，用 `rg` 搜索代码。模块还提供 85 个 BusyBox 工具。个人脚本放在 `~/.local/bin`，该目录位于默认 PATH 末尾。自定义配置会保留。刷入后重启手机，运行 `ssmcp-doctor --json` 检查环境。

**ARM64 下载** · [仅模块，Android 8+](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/ssmcp-magisk-arm64.zip) · [模块和管理应用，Android 9+](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/ssmcp-magisk-arm64-with-app.zip)。两种安装包各有更新通道，选一个即可。

## English

**Review who can execute shell commands before upgrading.** Both `/bash` and the existing `/bin/sh` mount now launch Bash as UID 9999. With the default `auth = "none"`, anyone who can execute shell commands can use `sudo` to run arbitrary commands as root without confirmation. Update scripts that depend on starting as root.

- Open **Action → Bash & sudo** in Magisk or KernelSU to edit `/data/adb/ssmcp/shell.toml`. Require a strong biometric, the screen lock or either method. Passwordless exceptions match an absolute executable path and every argument. Set `deny` to disable sudo, including all exceptions.
- Interactive approvals require Android 11 or later and the manager in Root mode. Review the command on a floating card before system authentication. A missing compatible app blocks requests that need approval. Choose **Install or check app** to install it.
- Use `jq` for JSON, `rg` for search and 85 BusyBox applets for everyday tasks. The default PATH ends in `~/.local/bin`. Existing custom policies are preserved. Reboot after flashing and run `ssmcp-doctor --json` to check the environment.

Choose one ARM64 ZIP. The core supports Android 8 and later. The companion ZIP includes Android manager 0.2.9 and requires Android 9 or later. Each ZIP has its own update feed.

[Module setup](https://github.com/LIghtJUNction/ssmcp/blob/v0.26.0/packaging/magisk/README.md) · [Checksums](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/SHA256SUMS) · [Build manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/RELEASE-MANIFEST.json)
