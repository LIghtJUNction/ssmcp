# SSMCP v0.30.30

## 中文

- **OAuth 回调 RFC 9207 `iss` 校验**：在 `publisher_oauth` 浏览器授权回调中解析并校验 `iss` 参数（当服务端返回 `iss` 时严格比对，当 discovery 元数据声明 `authorization_response_iss_parameter_supported: true` 时强制要求），并补充单元测试。
- **`/_users/<owner>/<device>/<mount>` 访问路径迁移**：合入无 `~` 前缀的 `/_users/<owner>/<device>/<mount>` 路由、目录列表与文档迁移（`568e5dc7`、`02235747`、`e1e4f346`、`33fe0888`），废弃旧 `/_host`、`/_hosts` 与 `~` 前缀说明。
- **Magisk 看门狗稳定性修复**：合入 `530cd85f`，部分中继断连仅记录 `partial` 状态而不误重启健康中继。
- **构建告警清理**：为 Android 桩构建下未引用的 `wasmcp.rs` 字段/函数补充 `cfg_attr(target_os = "android", allow(dead_code))`，保持宿主与移动端编译一致。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.30（versionCode 3030）。

## English

- **RFC 9207 `iss` validation for OAuth callbacks**: Parse and validate the `iss` query parameter in `publisher_oauth` browser callbacks (strict string match when present; required when metadata sets `authorization_response_iss_parameter_supported: true`), with unit test coverage.
- **`/_users/<owner>/<device>/<mount>` path migration**: Includes the new prefix-free `/_users/<owner>/<device>/<mount>` routing, directory listing, and documentation migration (`568e5dc7`, `02235747`, `e1e4f346`, `33fe0888`), deprecating `/_host`, `/_hosts`, and `~`.
- **Magisk watchdog stability**: Includes `530cd85f` to log `partial` state without restarting healthy relays.
- **Warning cleanup**: Added `cfg_attr(target_os = "android", allow(dead_code))` on `wasmcp.rs` items only used on non-Android targets.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.30 (versionCode 3030).
