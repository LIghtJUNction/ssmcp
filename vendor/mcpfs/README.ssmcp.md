# mcpfs for SSMCP

This directory contains the common `mcpfs`, `mcpfs-vfs`, and `mcpfs-ioctl`
crates from [openai/mcpfs](https://github.com/openai/mcpfs), pinned to commit
`48b359f59fb58b7d679594d42dadaa205fd2e62c`.
The Apache-2.0 `LICENSE` and upstream `NOTICE` are included.

SSMCP 0.20.0 uses these libraries as components of its shared file namespace.
Its FUSE adapter presents the same paths as the local and online shell. It does
not rebuild the publisher's mounts into a separate catalog with server-name
directories or merged `tools/`, `resources/`, and `skills/` categories.

## Namespace and execution interfaces

- `mcpfs_vfs::tool_script` exports the existing executable-script generator.
  SSMCP uses the same help rendering, typed options, JSON input, and helper
  invocation as upstream mcpfs.
- `mcpfs_ioctl::ToolFilesystem` expresses the operations needed by the ioctl
  state machine: validating an executable open handle, invoking it, releasing
  handles, and clearing handles. The original `Vfs` implements this interface,
  and SSMCP's live namespace implements it without building another MCP catalog.
- The existing APPEND/RUN/NEXT framing, per-handle state, byte budgets, result
  statuses, and CLI helper are retained. `FsError::PermissionDenied` maps to
  `EACCES` for permission changes detected before execution.
- Native files remain their original bytes. A virtual executable is identified
  by `application/vnd.ssmcp.executable+json` metadata. SSMCP reads its descriptor
  through the normal `r`-checked file operation before producing a wrapper or
  exposing schema extended attributes. Metadata alone never supplies the schema.

The live namespace and FUSE lifecycle are implemented in
[`src/client/mcpfs.rs`](../../src/client/mcpfs.rs) and
[`src/client/mcpfs/fuse.rs`](../../src/client/mcpfs/fuse.rs). Local calls use the
publisher's common filesystem operation layer directly. FUSE supports ordinary
file reads, bounded buffered writes, atomic creation/replacement, append,
truncation, and flush/sync; it does not promise the full POSIX mutation API.
Tool invocation uses the same `exec` operation as the shell.

## Remote filesystem sessions

`mcpfs_vfs::ShellSession` connects to the single SSMCP shell endpoint using the
existing bounded MCP HTTP transport. It exposes `connect`, `command`, and
`shutdown`. A command returns the original CallToolResult, preserving
`structuredContent`, `content`, and `isError`.

Filesystem sessions use the initialize lifecycle with MCP version `2025-11-25`.
Their bearer token is explicitly owned by the caller; the SSMCP CLI reads a named
consumer-token environment variable and does not reuse publisher credentials.
Automatic reinitialization/replay is disabled for these sessions. A failed
execution or write is not silently issued again.

The shared transport's lifecycle selection and expired-session recovery are
separate options. The original `Server::http(name, uri, bearer_token)` constructor
remains available for direct catalog users. Its historical literal-loopback
bridge setting retains initialize and expired-session recovery, while ordinary
catalog connections retain upstream Auto discovery. SSMCP's current filesystem
does not use that catalog bridge or its retry setting.

Resource reads and tool requests in the vendored HTTP client have a 300-second
deadline; discovery and resource-watch deadlines retain upstream values.
The publisher's execution backends may impose their own shorter deadlines.

## Packaging and attribution

The workspace contains the common, VFS, and ioctl crates. The separate upstream
FUSE and virtio-fs executables, examples, and integration fixtures are omitted.
Dependency resolution belongs to the containing project's `Cargo.lock`.

The original upstream README is retained for the direct catalog implementation.
Its namespace layout, standalone commands, and whole-repository build examples
describe that upstream checkout. SSMCP's current user interface is documented in
[`docs/mcpfs.md`](../../docs/mcpfs.md), with process tests in
[`tests/mcpfs.py`](../../tests/mcpfs.py).

The VFS enables rmcp 3.6.0's `reqwest-tls-no-provider` feature, selecting Rustls
instead of native TLS. The enclosing SSMCP package installs its Rustls ring
provider before remote clients are created, retaining an already configured
process provider. The vendored client does not install a second provider.
