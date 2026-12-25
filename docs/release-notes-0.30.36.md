# SSMCP v0.30.36

- **Cross-Platform Test Stability**: Ensure local TCP MCP listener tests cleanly await and release all spawned connection tasks and `PublisherProxy` handles before deleting temporary mount directories on Windows, and use short `/tmp` Unix domain socket paths to stay within macOS `SUN_LEN` limits.
- **Security & Stability (carried from v0.30.35)**: Constant-time secret comparisons across LAN/OAuth/owner-terminal/Android/local-MCP auth, fail-closed single-header checks and 30s header read timeout on `ssmcp serve`, 128-connection concurrency cap with accept-error backoff, 5s per-address TCP connect timeout in `receive_file`, bounded `wait_event` probe timeout, and canonical `/_users/<owner>/<device>/<path>` support in collaboration `probe`.
