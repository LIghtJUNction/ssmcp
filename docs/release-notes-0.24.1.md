## SSMCP 0.24.1

- 隧道复用 WebSocket 读取缓冲区，减少传输时的内存分配。
- Magisk 面板按需读取日志，页面进入后台时暂停轮询，空闲时保留当前视图。
- Android 管理器 0.2.5 每页显示 24 项，目录、资源和工具均可翻页，工具超过 150 项后仍能查看。安装结果跟随界面语言。
- 文件系统子命令可直接查看帮助。安装脚本遇到缺失的参数值时会标明对应选项。

## Changes

- Reuse the read buffer for raw and literal WebSocket frames.
- Load Magisk logs on demand, pause polling in the background and skip unchanged menu updates.
- Browse Android directories, resources and tools in pages of 24, including tools beyond the previous 150-item limit. Manager 0.2.5 displays installation results in the current language.
- Show filesystem help before setup and report missing installer option values without consuming the next flag.
