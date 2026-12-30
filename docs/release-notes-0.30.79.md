# SSMCP 0.30.79

- **修复 Windows 挂载只读控制与可执行文件发布问题**：在 Windows 平台保留文件可执行权限位（不再强制清除 `0o111`），补齐 Windows 本地可执行文件调用路径（`call_path`）与 `powershell`/`cmd` 挂载模式对齐（`0500`）。
- **支持 Windows 后台发布 Shell**：后台发布流程（`publish_background`）现可按配置中的 `[windows_terminal]` 策略自动启用本机 PowerShell / CMD 执行能力。
