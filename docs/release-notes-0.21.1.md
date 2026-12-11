# SSMCP v0.21.1

Android 0.2.1 的 MCP 终端现在可以直接从 ssmcpd 获取精简文本。输入 `ls` 时每行显示一个名称，目录以 `/` 结尾。用 `stat 路径` 查看权限和大小。命令成功时省去退出码，出错时保留错误输出和非零退出码。文件内容与程序输出中的 JSON 保持原样。

文件浏览、管道和旧客户端继续使用结构化结果。中继在完成权限检查、路径处理和虚拟目录合并后再生成终端文本。按量中继根据发给客户端的响应计量。

本版还包含自 v0.21.0 以来的 MCP 协议协商更新与资源共享改动。Android 用户可选择普通模块、附带管理应用的模块，或单独安装 [管理应用 0.2.1](https://github.com/LIghtJUNction/ssmcp/releases/download/android-v0.2.1/ssmcp-android.apk)。

## Compact terminal output

Interactive clients can request plain lines by setting `"ssmcp.dev/terminal": "text"` in `params._meta` on a `shell` tool call. Listings show one name per line. The relay keeps the original file contents and process streams, including JSON printed by programs. Calls without this preference retain their structured results.
