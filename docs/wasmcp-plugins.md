# Server-Side `wasmcp` Meta-Tool Plugins

[简体中文](wasmcp-plugins.zh-CN.md) · [Manifest JSON Schema](../plugins/wasmcp-manifest.schema.json) · [WIT interface](../wit/wasmcp/world.wit)

`ssmcpd` can host sandboxed server-side MCP meta-tools packaged as standard WebAssembly Components implementing the [`wasmcp:mcp-v20251125/tools@0.1.1`](../wit/wasmcp/world.wit) WIT interface. See also the [standardized manifest JSON Schema](../plugins/wasmcp-manifest.schema.json).

## Security & Isolation Model

Every `[[tools.wasm]]` component runs inside a default-deny Wasmtime Component Model sandbox:

- **Zero overhead when unused**: if no `[[tools.wasm]]` entry is enabled, `ssmcpd` does not initialize a Wasmtime engine.
- **No filesystem access**: zero preopened host directories.
- **No host network sockets**: no outbound TCP/UDP/HTTP capabilities.
- **No host environment or arguments**: no process secrets or `env` leakage.
- **Bounded resources per call**:
  - Linear memory cap (`max_memory_mib`, default `32`, range `1..=256`).
  - CPU instruction fuel budget (`fuel`, default `50_000_000`, range `10_000..=1_000_000_000`).
  - Wall-clock epoch interruption (`timeout_ms`, default `5_000`, range `50..=60_000`) backed by one shared 50 ms ticker per plugin engine so concurrent calls never cross-terminate each other.
  - Concurrency cap (`max_concurrency`, default `4`, range `1..=64`) enforced with a per-plugin semaphore to protect the blocking pool from saturation.
  - Capped stdout/stderr pipes (`4 KiB`) and MCP output size (`2 MiB`).
- **Integrity pinning**: optional `sha256` digest verified before compilation.
- **Fail-closed startup & strict MCP validation**: invalid components, unpermitted imports, SHA-256 mismatches, duplicate tool names, invalid `inputSchema` / `outputSchema` JSON objects, or pagination cursor loops prevent `ssmcpd` from starting and are caught by `--check-config` and `--inspect-wasm`.

## Inspecting a Component

Before adding a plugin to `receiver.toml`, validate it in the default-deny sandbox, compute its SHA-256 digest, list its exported MCP tools, and generate a ready-to-paste config block:

```sh
ssmcpd --inspect-wasm examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm
ssmcpd --inspect-wasm path/to/plugin.wasm --json
```

## Receiver Configuration (`receiver.toml`)

```toml
[[tools.wasm]]
id = "example"
path = "plugins/ssmcp_wasmcp_example.wasm"   # relative to receiver.toml or absolute
sha256 = "<64-char-lowercase-hex>"           # recommended integrity pin
enabled = true
root_only = false                            # true restricts the tool to account root /mcp
prefix = "wasm_"                             # optional exposed tool name prefix
max_memory_mib = 32
timeout_ms = 5000
fuel = 50000000
max_concurrency = 4
```

Validate before reloading or restarting `ssmcpd`:

```sh
ssmcpd -F /etc/ssmcpd/receiver.toml --check-config
```

## Building a `wasmcp` Plugin

Any WebAssembly Component targeting `wasm32-wasip2` (Rust, TypeScript, Python, Go, or the `wasmcp` CLI) that exports `wasmcp:mcp-v20251125/tools@0.1.1` can be loaded directly (including paginated `list-tools` responses up to 16 pages).

Reference Rust component in [`examples/wasmcp-plugin`](../examples/wasmcp-plugin):

```sh
rustup target add wasm32-wasip2
cargo build --manifest-path examples/wasmcp-plugin/Cargo.toml --release --target wasm32-wasip2
ssmcpd --inspect-wasm examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm
```

## Managing `wasmcp` Manifests and Registries via CLI

```sh
ssmcp plugin wasm init my-tool path/to/my-tool.wasm > my-tool.json
ssmcp plugin wasm validate my-tool.json --check-file
ssmcp plugin wasm snippet my-tool.json --disabled
ssmcp plugin wasm publish my-tool.json --package
ssmcp plugin wasm publish my-tool.json --into-registry plugins/wasmcp-registry.json
ssmcp plugin wasm search --registry-file plugins/wasmcp-registry.json
```

`validate --check-file` verifies the manifest schema and the `.wasm` file's SHA-256 digest; `snippet` renders a ready-to-paste `[[tools.wasm]]` block for `receiver.toml`; `search`, `inspect`, and `publish` support `--registry-file`, explicit HTTPS `--registry-url`, and `--registry-sha256` integrity pinning.
