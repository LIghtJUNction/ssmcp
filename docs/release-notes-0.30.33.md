# SSMCP v0.30.33

- **Android Unix Runtime**: Deploy core-owned `su` alongside `sudo` in `/data/local/ssmcp/bin`, routed through the same SSMCP privilege channel and `shell.toml` policy (`none` / `device` / `biometric` / `credential` / `deny`).
- **Multicall `su` support**: Support standard Android and POSIX invocations (`su -c ...`, `su -n`, `su -mm`/`-M`, `su -s SHELL`, `su root`/`0`, `su -- CMD`), rejecting non-root target users.
- **Verification & Diagnostics**: Verify `su` integrity in `runtime_plugin` (`core_helpers`), report `su` in `ssmcp-doctor`, and cover `su` deployment and companion isolation in `tests/magisk-startup.py` and unit tests.
