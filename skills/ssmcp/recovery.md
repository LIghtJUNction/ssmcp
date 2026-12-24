## Keep state and recover

- cd PATH changes directory; bare cd returns to the current root.
- pwd returns root and cwd.
- chroot PATH narrows the session root; .. cannot escape it.
- exec PATH JSON executes a file. It does not select a provider or change directories.
- JSON path fields preserve whitespace. Use exec {"path":"/path with spaces","args":{...}}.

Retain the full context returned by cd/chroot, including any device prefix. Use resume CONTEXT COMMAND when the client creates a new MCP session. Context stores cwd/root only and is bound to its account and endpoint. Prefer absolute paths when no navigation state is needed. Expired context does not authorize replaying a previous execution.

If a device disconnects, locate that same device and recover the intended harness conversation. After a timed-out mutation, inspect its file, process or request before retrying. A failed provider session is discarded; the next explicit operation can reconnect. Safe discovery may be retried, while exec and append must not be blindly repeated.

Separate deployments retain separate URLs, accounts, consumer tokens, contexts and human-action links.

If the ChatGPT app tool catalog appears older than the live server, verify the server's `help` and compare its capabilities to the exposed tool schema. Use existing supported fields and authorized routes only. Refresh the existing app catalog through its supported workflow if needed; do not fabricate a new tool, file reference, authorization or connection. A plugin package update does not prove that a currently running host has refreshed the server's tools.
