# SSMCP v0.22.0

## 文件传输自动压缩

升级中继和设备端后，上传、下载、设备互传和 `receive_file` 的设备传输段会自动协商 LZ4。小于 1 KiB 的块直接发送。试压缩至少节省 5% 时才发送压缩块。遇到视频和压缩包等难以继续压缩的内容，发送端会减少尝试次数。旧版端点继续使用原协议。

命令和配置保持不变。续传偏移、进度、计量和 SHA-256 仍按原始文件计算。Android 发布端在成功保存支持的媒体文件后会请求系统刷新媒体库。本版还修复了账户根目录下 `receive_file` 的发现和调用。

## Automatic transfer compression

Updated native relays and publishers negotiate LZ4 on file channels. Blocks smaller than 1 KiB stay literal. Larger blocks use compression when it saves at least 5%, with less frequent sampling for low-yield data. Existing clients keep working without configuration changes. HTTP ranges, resume offsets, progress, metering and SHA-256 refer to the original bytes.

Android publishers request a media scan after a supported media file is committed. The account root again advertises and dispatches `receive_file`.

[Transfer guide](https://github.com/LIghtJUNction/ssmcp/blob/v0.22.0/docs/file-transfer.md)
