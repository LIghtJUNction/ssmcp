# SSMCP v0.23.1

## 设备互传

- 两端和中继均升级后，源设备边读边算 SHA-256，目标设备校验成功后才发布文件。旧设备自动沿用原流程。
- 传输段随速度在 1–32 MiB 间调整。遇到暂时断线，已开始投递的任务会按目标端确认的位置自动续传，最多重试六次。
- 新协议下，持续传输的设备互传任务最长可运行六小时。端点连续 15 分钟没有数据进展时凭证失效。公开链接和 `receive_file` 仍为 15 分钟。重启进程或授权过期后需新建任务。
- `transfer status ID` 分别显示两段隧道的压缩前字节数、实际载荷、压缩块数和重试进度。计费规则不变。
- Android 管理器和附带管理器的 Magisk 包同步至 0.2.4。

## 传输配置

设备端在 `config.d/30-transfer.toml` 设置压缩和单遍校验。原生中继在自己的 TOML 中设置自动续传、自适应分段、起始大小和单遍校验。默认自动启用。可用 `--check-config` 先检查配置。请先升级程序，再添加配置，重启对应服务后生效。

## Device transfers

Upgraded peers compute SHA-256 in one pass and publish only after verification. Interrupted deliveries retry up to six times from confirmed offsets. Segments adapt between 1 and 32 MiB. Per-leg WebSocket payload counters include HTTP headers and retries, excluding WebSocket framing and TLS.

Streaming copies run for up to six hours with a 15-minute publisher inactivity timeout. Existing authorization limits still apply. Older publishers, public URLs and `receive_file` keep their 15-minute lifetimes. Restarted processes require a fresh job.

Publisher and relay settings are now explicit. Both binaries accept `-F FILE --check-config`. Upgrade before adding the new settings and restart the service after validation.

[Transfer guide](https://github.com/LIghtJUNction/ssmcp/blob/v0.23.1/docs/file-transfer.md)
