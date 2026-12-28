# SSMCP 0.30.73

- **Android WebUI**：将 `src/client/android-menu.html` 切换为极客克制暗色单色风格，去除渐变投影、装饰性图标与胶囊标签，改用 1px 细分割线、小圆角、等宽延迟与顶部细激活线。
- **配置默认项与文档迁移**：将 `src/client/android.rs` 默认写入的配置键、全部文档/示例、`packaging/magisk/src/ssmcp/defaults/config.toml`、`packaging/omarchy/ConfigSyntax.js` 中的已弃用 `publisher_name` 统一迁移为 `prefix`（`prefix = "${HOSTNAME}"` 或 `prefix = "/<device>"`）。
- **Magisk 模块文档**：新增 `packaging/magisk/README.zh-CN.md` 并更新模块元数据与徽章。
