# 服务端 `wasmcp` 元工具插件

[English](wasmcp-plugins.md) · [清单 JSON Schema](../plugins/wasmcp-manifest.schema.json) · [WIT 接口定义](../wit/wasmcp/world.wit)

`ssmcpd` 可直接托管运行在沙箱中的服务端 MCP 元工具插件，插件以标准 WebAssembly Component 封装，并实现 [`wasmcp:mcp-v20251125/tools@0.1.1`](../wit/wasmcp/world.wit) WIT 接口。

## 安全与隔离模型

每个 `[[tools.wasm]]` 组件都在默认拒绝（default-deny）的 Wasmtime Component Model 沙箱中运行：

- **未启用零开销**：若未启用任何 `[[tools.wasm]]` 条目，`ssmcpd` 不会初始化 Wasmtime 引擎。
- **无文件系统访问**：不预打开任何宿主目录。
- **无宿主网络套接字**：不提供出站 TCP/UDP/HTTP 能力。
- **无宿主环境与参数**：不会泄漏进程环境变量或敏感信息。
- **单次调用资源上限**：
  - 线性内存上限（`max_memory_mib`，默认 `32`，范围 `1..=256`）。
  - CPU 指令燃料预算（`fuel`，默认 `50_000_000`，范围 `10_000..=1_000_000_000`）。
  - 墙钟超时中断（`timeout_ms`，默认 `5_000`，范围 `50..=60_000`），由每个插件引擎共享的 50 ms ticker 驱动，避免并发调用互相误杀。
  - 并发上限（`max_concurrency`，默认 `4`，范围 `1..=64`），通过每插件信号量限制阻塞线程池饱和。
  - 受限的 stdout/stderr 管道（`4 KiB`）与 MCP 输出大小（`2 MiB`）。
- **完整性钉扎**：支持可选 `sha256` 摘要，在编译前校验。
- **启动即失败与严格 MCP 校验**：无效组件、未授权导入、SHA-256 不匹配、重名工具、非法 `inputSchema` / `outputSchema` JSON 对象或分页游标死循环都会阻止 `ssmcpd` 启动，并可通过 `--check-config` 与 `--inspect-wasm` 提前检出。

## 检查组件

将插件加入 `receiver.toml` 前，可先在默认拒绝沙箱中校验组件、计算 SHA-256、列出导出的 MCP 工具并生成可直接粘贴的配置片段：

```sh
ssmcpd --inspect-wasm examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm
ssmcpd --inspect-wasm path/to/plugin.wasm --json
```

## 接收端配置（`receiver.toml`）

```toml
[[tools.wasm]]
id = "example"
path = "plugins/ssmcp_wasmcp_example.wasm"   # 相对 receiver.toml 或绝对路径
sha256 = "<64位小写十六进制摘要>"             # 建议配置完整性钉扎
enabled = true
root_only = false                            # 设为 true 仅在账号根入口 /mcp 暴露
prefix = "wasm_"                             # 可选的导出工具名前缀
max_memory_mib = 32
timeout_ms = 5000
fuel = 50000000
max_concurrency = 4
```

重载或重启 `ssmcpd` 前先校验配置：

```sh
ssmcpd -F /etc/ssmcpd/receiver.toml --check-config
```

## 构建 `wasmcp` 插件

任何面向 `wasm32-wasip2` 且导出 `wasmcp:mcp-v20251125/tools@0.1.1` 的 WebAssembly Component（Rust、TypeScript、Python、Go 或 `wasmcp` CLI）均可直接加载（支持最多 16 页的 `list-tools` 分页响应）。

参考 Rust 组件示例见 [`examples/wasmcp-plugin`](../examples/wasmcp-plugin)：

```sh
rustup target add wasm32-wasip2
cargo build --manifest-path examples/wasmcp-plugin/Cargo.toml --release --target wasm32-wasip2
ssmcpd --inspect-wasm examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm
```

## 通过 `ssmcp plugin wasm` 管理清单与注册表

```sh
ssmcp plugin wasm init my-tool path/to/my-tool.wasm > my-tool.json
ssmcp plugin wasm validate my-tool.json --check-file
ssmcp plugin wasm snippet my-tool.json --disabled
ssmcp plugin wasm publish my-tool.json --package
ssmcp plugin wasm publish my-tool.json --into-registry plugins/wasmcp-registry.json
ssmcp plugin wasm search --registry-file plugins/wasmcp-registry.json
```

`validate --check-file` 会校验清单 Schema 并核对 `.wasm` 组件文件的真实 SHA-256；`snippet` 可直接生成 `receiver.toml` 的 `[[tools.wasm]]` 片段；`search` / `inspect` / `publish` 均支持 `--registry-file`、`--registry-url`（仅 HTTPS）与 `--registry-sha256` 完整性校验。
