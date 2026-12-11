# SSMCP v0.24.0 — authenticated relay selection

## What changes

- New local CLI: `ssmcp route SOURCE DEST` reports eligible receiver choices, and `ssmcp transfer SOURCE DEST` starts a file copy on the selected receiver. Both source and destination must be visible on that receiver.
- The chooser prefers an *already configured and trusted* native LAN receiver (`.local` with an actual private/local remote address and private LAN credential) when `[routing].prefer_lan` is enabled. Otherwise it chooses by measured authenticated request latency, breaking ties deterministically.
- Unavailable, unauthorized and incompatible receivers cannot be selected. The receiving MCP principal must have a **separate consumer grant**; a publisher's credential cannot issue file operations.
- `ssmcp route login TARGET` supports a dedicated MCP consumer authorization, with `--browser` and `--device-code` options.
- Existing transfers retain SHA-256 verification, staging, atomic publication, explicit overwrite protection, and recovery behavior. After uncertain submission the CLI will not replay a transfer on another server.
- Up to 12 candidates can be configured in `[background].targets`. Optional `[routing]` configuration supports `.d` fragments and detects duplicate or unknown keys. `ssmcp --check-config` validates the setting.
- Updated reference documentation, CLI help, offline tests and platform packaging defaults.

## Practical limits

The feature uses **local receiver preference**, not a direct publisher-to-publisher P2P data socket or NAT traversal. Both devices still send their file bytes through the chosen receiver. It does not modify an existing root MCP tool connection or grant new permissions. Separate OAuth MCP authorization or an explicitly provisioned LAN account is required before the new CLI can operate.

## Validation

The isolated three-receiver TLS test completes real file copies with identical SHA-256, exercises a two-receiver LAN preference and failover, verifies a public fallback after LAN receiver failures, and confirms publisher-only authorization cannot be used as an MCP consumer credential. It also checks an absent device fails without writing any file. The test is **not** a real-world LAN or P2P bandwidth benchmark.

See [routing guide](https://github.com/LIghtJUNction/ssmcp/blob/v0.24.0/docs/routing.md) and [file transfer guide](https://github.com/LIghtJUNction/ssmcp/blob/v0.24.0/docs/file-transfer.md).
