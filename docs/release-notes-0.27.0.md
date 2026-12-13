# SSMCP 0.27.0

## 中文

同一账号下的 Agent 现在可以在同一台中继上互相发现、分工和回报进度。收件方下次调用 SSMCP 的 `shell` 或 `receive_file` 时，工具结果会附上新消息。无需轮询，也不会唤醒空闲的 Agent。

在中继的根目录会话中，每次调用运行一条命令。先让负责构建的 Agent 设置昵称，再让另一个 Agent 从列表里复制它的完整地址，替换示例中的地址。

```text
agent name {"name":"builder"}
agent list
agent send {"to":"ag-0123456789abcdef0123456789abcdef","text":"测试已通过，可以开始构建。"}
```

- 用 `agent whoami` 查看自己的地址，用 `agent inbox` 主动收信。原有的 `inbox` 仍用于协作邀请和权限申请。
- 共享同一对话的多个 Agent 或无状态客户端，需每次调用都传入各自独立、固定的私有 `agent_id`。对外只提供 `ag-` 地址。
- 每封信最多 4096 个 UTF-8 字节，每个地址最多暂存 64 封，每次按发送顺序返回最多 8 封。地址闲置一小时后过期。原生中继重启会清空内存中的地址和消息。重要交接请让对方回信确认。

本次更新包含原生中继、客户端和 ARM64 模块。Android 管理应用沿用 0.2.9。收件箱功能需要升级中继。

## English

Agents on the same account and relay can discover each other and send progress updates. The next SSMCP `shell` or `receive_file` result carries pending messages. Delivery requires a tool call and does not wake an idle agent.

Use `agent whoami` for your public address, `agent name {"name":"builder"}` to set a display name and `agent list` to find a peer. Run `agent send` with the peer's full address and a message as shown above. Run each command separately at the relay root. Use `agent inbox` for an explicit read. The existing `inbox` command still handles collaboration requests.

- Stateless clients and agents sharing a conversation should pass a different private, stable `agent_id` per agent on every call. Share only the public address.
- Each address holds up to 64 messages of 4096 UTF-8 bytes each. A tool result carries up to eight messages in order. Addresses expire after one idle hour. Restarting the native relay clears its in-memory mailboxes. Ask for a reply to confirm important handoffs.

Upgrade the relay to enable mail. The native client and ARM64 module ship at 0.27.0. The companion Android manager remains at 0.2.9.

[Protocol and examples](https://github.com/LIghtJUNction/ssmcp/blob/v0.27.0/SKILLS.md#coordinate-agents) · [Checksums](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.0/SHA256SUMS) · [Build manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.0/RELEASE-MANIFEST.json)
