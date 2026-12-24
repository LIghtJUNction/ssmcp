# SSMCP v0.30.18

## 中文

- 发布前缀新增**本机预演**：`ssmcp config layout-migrate TARGET --dry-run --prefix /work`，只针对直接本机路径声明给出候选显示名称。拒绝重复、重叠、歧义或保留前缀，修订号绑定所选前缀与原配置快照。它不读取资源文件、不验证注册身份、不检查服务器占用、不写配置、不发布别名；实际迁移和旧路径停用仍未启用。旧配置、路径和授权保持原样。
- CLI 帮助保留原有 `Usage: ssmcp` 首行合同，随后展示日常命令；中英文 README 说明主配置文件及片段目录，SPEC 明确插件来源、变量、Shell 职责分离与跨中继文件分享均按当前功能或未来规划分别描述。未新增远程操作接口或权限。
- Android Manager 使用已有协议协商快照提示旧版或未知版本；协议不兼容时停止该操作。Omarchy 插件详情复用统一的次要文字样式，保留既有操作。
- 正式发布流程仅缓存公开 Cargo 下载，保留完整测试、重新编译、制品与安装验收；命中与否不影响发布门禁。既有跨平台原生 smoke 同时加入日常 Linux CI；未削弱任何断言。0.30.17 候选未发布，保留原签名标签。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.18；Manager 0.2.29（41）；配套 Publisher 0.30.18.1（23）。

## English

- **Local-only prefix rehearsal:** `ssmcp config layout-migrate TARGET --dry-run --prefix /work` proposes display names for direct native path declarations. It rejects duplicate, overlapping, ambiguous or reserved paths and binds the selected prefix to the snapshot revision. It neither opens resource files, verifies registered identities, checks server occupancy, writes configuration, nor publishes aliases. Actual migration and retirement of legacy paths are not enabled. Existing configuration, paths and authorization stay unchanged.
- CLI help preserves its existing `Usage: ssmcp` first-line contract, followed by everyday commands; bilingual README explains configuration locations. SPEC distinguishes current behavior from proposed plugin sources, variables, shell separation and cross-relay file sharing. No new remote operation interface or grant is added.
- Android Manager explains old or unknown peer versions using existing handshake state and stops incompatible operations. Omarchy plugin details share consistent secondary text formatting; existing controls remain intact.
- Release workflow caches public Cargo downloads only; complete tests, rebuilds, artifact verification and installer gates remain required whether or not a cache is hit. The existing portable native smoke now runs in ordinary Linux CI as well, with every assertion retained. The unpublished 0.30.17 candidate retains its immutable signed tag.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.18; Manager 0.2.29 (41); Publisher 0.30.18.1 (23).

Source provenance: stable v0.30.16 `c27248635c45ceebab14606de5a7c35f5395c0e1`; reviewed next candidate `ed2dc7b605f096e11fa2c7bd1af11b4334e536da`, plus the usage-first help correction `596494ce586ad5e476a63b851225b34794b85d40`.
