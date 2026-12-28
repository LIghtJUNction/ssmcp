# SSMCP 0.30.75

- **插件搜索与外部注册表增强**：`ssmcp plugin search` 支持空格分词多词匹配、相关性排序、`--transport` / `--tag` 过滤，以及显式只读外部源 `--registry-file`、`--registry-url`（仅直连 HTTPS）与 `--registry-sha256` 完整性校验。
- **插件发布与注册表校验工作流**：新增 `ssmcp plugin publish FILE --package`、`--into-registry FILE` 与 `ssmcp plugin validate --registry-file FILE`，支持生成发布审阅包、原子更新本地注册表及整表校验。
- **服务端 `wasmcp` 插件 CLI 管理**：新增 `ssmcp plugin wasm`（`init` / `validate --check-file` / `snippet` / `publish` / `search` / `inspect`）与 `plugins/wasmcp-registry.json`，覆盖清单校验、`.wasm` SHA-256 核对与 `[[tools.wasm]]` 片段生成。
- **官方预设扩充**：为 Manifest Schema v1 新增可选 `tags` 字段，并在 `plugins/registry.json` 与官网目录中新增 `mcp-memory`、`mcp-sequential-thinking`、`mcp-fetch`、`mcp-git` 四个官方 MCP 标准预设。
