# SSMCP v0.30.31

- **Transfers**: Support canonical `/_users/<owner>/<device>/<mount>/<file>` paths for `upload`, `download`, `transfer`, and `receive_file` (with strict owner/device/path verification and rejection of legacy `~` device prefixes). Legacy `/_hosts/<device>/...` paths remain accepted during transition.
- **Tool schemas & help**: Update `wait_event`, `agent_host`, `receive_file`, and `hosts` `HELP` examples to prefer `/_users/<owner>/<device>/<mount>` over deprecated `/_hosts/`.
- **Docs**: Update `docs/file-transfer.md` to match canonical `/_users/<owner>/<device>/<mount>/<file>` transfer support.

## Commits since v0.30.30

- `790e0587` feat(transfer): support canonical `/_users/<owner>/<device>/<mount>/<file>` paths
- `4db0c106` chore(schemas): update `wait_event`, `agent_host`, and `hosts` HELP to `/_users/<owner>/<device>`
