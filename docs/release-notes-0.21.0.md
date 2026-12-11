# SSMCP v0.21.0

## 账号中继上的协作

- 登录后运行 `ls /_users/@demo` 查看练习文件。申请读取 `hello.txt` 或运行内置的 `bin/echo`，经本人确认后生效。测试用户没有登录凭据。练习权限最长 30 分钟，Meter 重启时清空。
- 用 `request` 申请指定资源，也可以交给所有者选择。用 `invite` 邀请对方访问自己的资源。测试用户只对已确认的路径做检查，默认检查文件信息。可在授权页随时撤销，后续访问会重新检查权限。
- 用 `ls /_teams` 查看已加入的团队。读者可以浏览和读取，写入者可以建目录、写文件、向 `chat.log` 追加消息。团队目录禁止执行程序。
- 可创建可撤销的公开只读链接，或通过 `/_shared` 访问受信中继授予指定账号的只读资源。可按服务器、用户和设备查看各自的 `AGENTS.md`。

这些账号功能需要同时更新 ssmcpd 和配套的 Meter。已有设备无需向测试用户开放权限。

## Collaboration on account relays

- Run `ls /_users/@demo` after sign-in. Approve a practice request to read `hello.txt` or run the built-in echo. The two demo identities have no login credentials. Practice grants expire within 30 minutes and clear on Meter restart.
- Request a path or let the owner select resources. Invite a peer to use your resources and revoke access at any time. A demo invite checks only the approved path and defaults to metadata.
- Browse team folders under `/_teams`. Writers can create folders, write files and append messages to `chat.log`. Team files cannot be executed.
- Share a revocable read-only link or mount an identity-bound share from a trusted relay under `/_shared`. Read server, account and device instructions in their respective `AGENTS.md` files.

Upgrade both ssmcpd and Meter for account features. No existing device grant is needed to browse the demo.

[权限与示例 · Access and examples](https://github.com/LIghtJUNction/ssmcp/blob/v0.21.0/docs/access.md)
