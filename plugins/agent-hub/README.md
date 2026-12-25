# `agent-hub` plugin contract (draft)

Standalone server-side `wasmcp` plugin design intended to replace the built-in `src/tunnel/server/agents.rs` mailbox layer so core `ssmcp` stays focused on mounting, routing, and transfer.

## Why move it out of core

- Removes `agent_id` / `agent_host` / `agent help` schema injection from `shell` and `transfer`.
- Replaces unnamed 1-hour-idle `ag-*` hashes with explicit `name` + `role` + `capabilities` and short heartbeat TTLs (default `180s`).
- Replaces passive piggyback-only inbox delivery with structured envelopes (`msg_id`, `reply_to`, `kind`, `payload`, `ttl_seconds`), `agent_wait` blocking receive, and `agent_ack`.
- Supports routing by selector (`role:lead`, `name:builder`, `cap:windows-build`, or raw address) plus optional `default_lead` config.

## Files

- `manifest.template.json`: Template matching `plugins/wasmcp-manifest.schema.json`. Replace `component.sha256` with the real SHA-256 of the compiled `agent_hub.wasm` before enabling via `[[tools.wasm]]`.
- `tools.schema.json`: JSON Schemas for `agent_register`, `agent_list`, `agent_send`, `agent_wait`, and `agent_ack`.

## Migration checklist (before deleting `src/tunnel/server/agents.rs`)

1. Pass authenticated read-only caller account context to `[[tools.wasm]]` invocations (without exposing session secrets).
2. Implement and compile `agent_hub.wasm` against `wasmcp:mcp-v20251125/tools@0.1.1`.
3. Migrate `tests/https-tunnel.py` and `tests/resource-access-e2e.py` assertions from built-in `agent *` shell commands to `agent_hub_*` plugin calls.
4. Remove `src/tunnel/server/agents.rs` and its hooks in `access.rs`, `hosts.rs`, `transfer.rs`, and `server.rs`.
