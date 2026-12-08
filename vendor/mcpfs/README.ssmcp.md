# mcpfs for SSMCP

This directory contains the common `mcpfs`, `mcpfs-vfs`, and `mcpfs-ioctl`
crates from [openai/mcpfs](https://github.com/openai/mcpfs), pinned to commit
`48b359f59fb58b7d679594d42dadaa205fd2e62c`.
The Apache-2.0 `LICENSE` and upstream `NOTICE` are included.

SSMCP uses these libraries to expose its existing MCP connections through a
local FUSE mount and to execute mounted tools through the SSMCP binary.

## Adaptations

- The workspace contains only the common, VFS, and ioctl crates.
- `Server::http(name, uri, bearer_token) -> anyhow::Result<Server>` creates a
  named HTTP server with an instance-owned token. It validates the name, HTTP
  URI, and token without reading or changing process environment variables.
  Existing CLI environment-based authentication remains available.
- HTTP servers created through `Server::http` with a literal loopback IP
  use the legacy initialize handshake with MCP version `2025-11-25` for
  SSMCP's private local bridge. Each session owns its client configuration;
  other connections retain the upstream Auto discovery lifecycle.
  The local bridge also enables session-expired recovery. An HTTP 404 for an
  expired session triggers a fresh initialize handshake and one retry of the
  rejected request. Other upstream connections and CLI-created servers retain
  the upstream disabled setting; other request failures are not retried.
- Resource reads and tool calls have a 300-second request deadline. Discovery
  and resource-watch deadlines retain their upstream values.
- The VFS enables rmcp 3.6.0's `reqwest-tls-no-provider` feature, which selects Rustls, instead
  of `reqwest-native-tls`. The exact feature mapping is documented in the
  [rmcp 3.6.0 feature list](https://docs.rs/crate/rmcp/3.6.0/features).

All other crate source files are unchanged. The separate FUSE and virtio-fs
executables, examples, and upstream integration fixtures are omitted. The
SSMCP adapter owns the FUSE mount lifecycle and helper command dispatch.
Dependency resolution belongs to the containing project's Cargo.lock.

The original upstream README is retained for protocol and filesystem details;
its whole-repository build and demo commands refer to the complete upstream
checkout. Upstream MCP integration tests require the omitted Python fixtures.

The enclosing SSMCP package installs its existing Rustls ring provider before
creating the local HTTP clients, while retaining an already configured process
provider. The vendored HTTP client does not add a second cryptographic provider.
