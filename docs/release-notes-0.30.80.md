# ssmcp v0.30.80

## Fixes

- **Windows HTTP file export**: Keep non-hidden regular files exportable on Windows after enabling executable permission bits on native Windows file mounts (`export_segment` continues to block executable file extensions).
- **Tunnel chaos test stability**: Allow clean peer close-handshake reset during teardown after bidirectional SHA-256 verification completes and extend the weak-network test timeout for slower CI runners.
