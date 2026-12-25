# SSMCP v0.30.32

- **Transfers**: Support canonical `/_users/<owner>/<device>/<mount>/<file>` paths for `upload`, `download`, `transfer`, and `receive_file` (with strict owner/device/path verification and rejection of legacy `~` device prefixes). Legacy `/_hosts/<device>/...` paths remain accepted during transition.
- **Tool schemas & help**: Update `wait_event`, `agent_host`, `receive_file`, and `hosts` `HELP` examples to prefer `/_users/<owner>/<device>/<mount>` over deprecated `/_hosts/`.
- **Docs**: Update `docs/file-transfer.md` to match canonical `/_users/<owner>/<device>/<mount>/<file>` transfer support.
- **Formatting**: Fix `cargo fmt --all -- --check` diffs in `access.rs` and `transfer.rs` (`0e901997`).
