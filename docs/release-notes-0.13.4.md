# SSMCP v0.13.4

本版为原生文件资源加入按字节分页读取和追加写入，适合两个会话各自保存读取进度、轮流向同一日志追加记录。实现沿用现有路径保护和资源权限，不需要为每次文件操作启动设备上的 shell 进程。

## 只读取新增内容

```text
read {"path":"/_hosts/DEVICE/files/conversation.txt","offset":0,"limit":65536}
```

指定 `offset` 或 `limit` 后，返回结果在 `text` 或 `base64` 之外包含 `offset`、`next_offset`、`size` 和 `eof`。每个读取方保存自己的 `next_offset`，下一次从该字节位置继续。单次上限为 256 KiB，完整文件可以更大；不指定这两个参数时，保留原有整文件读取行为和返回格式。

文本分页不会把 UTF-8 字符截断成乱码。遇到页尾跨界字符时，本页停在前一个完整字符之后；页长不足以容纳下一个字符、起点落在字符中间或内容不是有效 UTF-8 时会报错。二进制内容可选择 `"encoding":"base64"`。字节偏移不能按汉字或字符数量计算。

`eof` 只表示读到了本次调用开始时观察到的文件大小，之后仍可能追加内容。起点超过当前文件大小会报错。偏移不代表文件版本，轮换、替换或修改旧内容后，需要检查文件并重新确定起点。

## 向已有文件追加记录

```text
append {"path":"/_hosts/DEVICE/files/conversation.txt","text":"B: PHONE-1208-001 已收到。\n"}
```

`append` 使用操作系统的追加模式，将提供的字节写到已有普通文件末尾。每次可以提供 `text` 或 `base64` 中的一项，负载最多 256 KiB。它不自动创建文件，也不自动补换行。成功结果包含 `status: "appended"`、`bytes_written` 和写入后观察到的 `size`；其他写入方可能已继续追加，因此 `size` 不是本条记录专属的结束位置。

该命令经过现有设备转发与用户资源权限检查，要求写权限；只读挂载、只读包装资源和内置指南仍拒绝写入。文件类型和路径边界检查继续生效，不通过符号链接绕开挂载限制。实现与测试见[原生文件操作](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.4/src/config/native.rs)及[回归用例](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.4/src/config/native/tests.rs)。

追加不提供“恰好一次”投递。超时或部分失败时，文件中可能已经写入字节；建议为消息保留唯一标识，先检查日志再决定是否重试。它也不会阻止编辑器用旧的整文件缓冲区覆盖新内容。多人使用 MT 等编辑器时，应在保存前刷新，并协调整文件修改。

## 手机入口与剪贴板指南

[操作指南](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.4/SKILLS.md)补充了已连接 Android 手机的设备核对、截图或 UI dump、直接调用已发现的手机 shell，以及前台 Termux 剪贴板操作。指南要求按实际挂载和工具结构调用，并检查实际输入结果。此项更新是使用说明，没有新增手机录屏、编辑器同步或后台剪贴板服务。

## 升级与验证范围

使用跨设备文件资源时，相关发布端和接收端都需要支持新增命令。按平台下载本版安装包，并用发布页的 `SHA256SUMS` 校验。`RELEASE-MANIFEST.json` 记录冻结源码与各平台产物的来源。Android 模块版本为 `v0.13.4`，versionCode 为 **1304**。

功能提交 [d6a01ae](https://github.com/LIghtJUNction/ssmcp/commit/d6a01ae14f88bb37328f4d27f8895c01105938c8)的 [Linux CI](https://github.com/LIghtJUNction/ssmcp/actions/runs/47892407173)已通过：常规 Rust 测试 **107 项通过、0 项失败、1 项忽略**，包含本版新增的 9 项原生文件回归；专用多目标 TLS 测试另行通过。新增用例覆盖大文件分页、UTF-8 边界、EOF 与截短、多个挂载同时追加、只读限制、路径及文件类型拒绝等情况。

本版还为可移植协议和 HTTPS 转发夹具加入分页与追加断言。冻结标签的六平台构建会分别运行 Rust 测试和可移植协议检查，Linux 构建另运行 HTTPS 与后台多目标检查；其结果以对应的 [release 工作流](https://github.com/LIghtJUNction/ssmcp/actions/workflows/release.yml)及产物清单为准。需要 Meter 的用户资源访问端到端夹具已补充 append 的只读拒绝断言，本次 Linux CI 未运行该夹具；手机开机、息屏及切换网络的完整生命周期也不属于本次验证结果。
