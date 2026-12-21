# Guided setup for your first relay

Open a terminal and run `ssmcp setup`. Press Enter for English or select 简体中文. You can also use `ssmcp --interactive` or `ssmcp setup --lang zh-CN`.

- Enter your relay and device name, confirm the TLS fingerprint and sign in with a device code or browser. Review the plan before continuing. Save only or publish in the foreground.
- Optionally mount a shell on Linux or Android. Shells allow arbitrary commands as the publishing account. The default skips this step. New mounts apply only to the selected relay and use execute-only mode. Windows supports an explicit owner-only terminal on compatible relays. macOS supports file and MCP service publishing.
- Copy the discovered HTTPS MCP URL and follow the ChatGPT plugin or Codex CLI instructions. Agent authorization is separate from publisher login.
- Repeat setup to reuse existing permissions and valid credentials. The editor preserves other targets and configuration fragments and skips unchanged writes. Concurrent edits abort the save.

This release also includes the Android manager 0.2.12 and its time-limited, read-only file sharing support from the previous source tag. Upgrading the CLI does not enable a shell or sign you into another relay.

[English setup guide](https://github.com/LIghtJUNction/ssmcp/blob/v0.30.0/README.md#set-up-your-first-relay) · [中文交互配置指南](https://github.com/LIghtJUNction/ssmcp/blob/v0.30.0/README.zh-CN.md#首次登录与配置)

## 中文

推荐在终端运行 `ssmcp setup --lang zh-CN`，按提示登录中继、设置设备名、按需挂载 Shell。确认后可以直接在前台发布，也可以只保存配置。向导会显示实际 MCP 地址、ChatGPT 插件与 Codex CLI 接入步骤，以及验证设备是否在线的命令。重复运行会复用有效授权，配置不变时不重写文件。升级本身不会开启 Shell 权限。
