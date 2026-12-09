# SSMCP v0.18.0

> 此版本用于发布候选验证，未发布 GitHub Release。正式版本见 [v0.18.2](release-notes-0.18.2.md)。

## 按模块拆分配置

本版支持与主配置相邻的 `.d` 目录：`config.toml` 对应 `config.d/`，`-F work.toml` 对应 `work.d/`。主文件先加载，再按文件名读取目录内非隐藏的普通 `*.toml` 文件。子目录、符号链接和其他后缀不参与加载；将片段改名为 `.toml.disabled` 即可停用。

模块通过现有 `resources`、`mounts` 和 `imports` 声明接入。所有相对路径仍以主配置所在目录为基准。重复显式配置报出冲突文件；同一 host 的不同字段可以分散在不同片段，单个命名 resource 保持完整定义，imports 按顺序追加。

普通发布端和 Magisk 发布端会检测片段的增删改名与内容变化，每 500 ms 采样一次，连续两次一致后更新挂载。无效配置保留最后有效挂载；连接参数和设备名变更需要重启。系统级 systemd 服务使用私有运行时快照，重启时读取最新配置。

[目录规则、冲突处理和示例](configuration.d.md)

## 配置检查与 Magisk 同步

跨平台命令 `ssmcp -F FILE --check-config` 校验配置结构并列出来源文件，检查过程不执行资源，也不发起登录。主配置编辑器按组合结果校验，保存时保留片段文件。

Magisk 模块在 `/data/adb/ssmcp/config.d/` 创建权限为 `0700` 的目录，升级保留现有片段。Action 菜单识别片段内的连接与设备名称；服务器身份确认绑定当时的主文件和片段快照，配置变化后需重新确认当前身份。

## 设备间文件传输

本版沿用 v0.16.0 提供的设备间复制：在根 MCP shell 中调用 `transfer 源路径 目标路径`。数据由源设备经接收端流式转发到目标设备，文件内容无需进入模型沙箱或 MCP JSON。

用 `transfer status ID` 查询进度，状态为 `complete` 时目标已完成长度、SHA-256 校验和发布。暂停任务可在原传输状态有效时通过 `transfer resume ID` 继续；服务重启后重新创建任务。默认不覆盖已有文件。

[设备互传、恢复条件和权限](file-transfer.md#copy-between-connected-devices)

## 验证记录

正式构建、发布和设备安装结果随对应发布验证记录提供。本说明描述功能和使用规则。
