# SSMCP v0.28.1

本次修复了启用 Meter 权限检查的中继未返回本机提示的问题。解析设备别名与当前目录后按实际目标匹配，其他账号的同名设备不会触发提示。

This patch enables local device notices on Meter-backed relays after device and working directory resolution. Devices belonging to other accounts are excluded.
本地 Agent 首次通过中继操作自己声明的设备时，会在命令结果后收到「你当前所处环境就是这台主机。」同一活跃身份只提示一次，并发请求也不会重复。命令执行和权限保持不变。

首次调用 shell 时，用 `agent_host` 或 `params._meta["ssmcp/agentHost"]` 提供本机在 `/_hosts` 下的准确名称。来源未知时请省略。无状态客户端需提供稳定的私有 `agent_id` 或会话标识。升级中继即可启用。

The relay now appends a one-time notice when a shell request targets the agent’s own declared device. Execution, structured results and permissions stay unchanged. Concurrent calls share the notice for the active agent identity.

Pass the exact local device name once via `agent_host` or `params._meta["ssmcp/agentHost"]`. Omit it if unknown. Stateless clients need a stable private agent or conversation ID.
