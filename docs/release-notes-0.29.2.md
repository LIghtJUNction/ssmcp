# SSMCP v0.29.2 — verified native updates

- Corrects the Windows PowerShell staging path: normalize Rust verbatim drive and UNC paths for the installer without changing filesystem transaction paths.
- Both `ssmcp update` and `ssmcpd update` now stage and validate official releases before replacing a manually installed native executable.
- Check a candidate with `--check`, pin a version with `--version`, or restore the previous executable without a download with `--rollback`.
- Per-component locking prevents concurrent replacement; unchanged binaries preserve the rollback; implicit downgrades are rejected.
- Running processes keep their loaded image. Updating the executable does not stop services or modify configuration, credentials, or trust. Restart separately to activate a new image; active session migration across a receiver restart is not included.
- The POSIX and PowerShell installers now accept the receiver component, as well as the default client.
- Android continues to use the complete Magisk/KernelSU module. Package-manager installations should continue using the package manager.

[CLI update guide](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/cli-management.md#native-updates) · [中文指南](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/cli-management.zh-CN.md#原生程序更新)
