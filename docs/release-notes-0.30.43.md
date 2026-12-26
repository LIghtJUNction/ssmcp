# ssmcp v0.30.43

## Breaking / Cleanup
- Completely removed legacy `/_hosts` virtual directory and `/_hosts/<device>` path routing across `ssmcpd`, `ssmcp` CLI, access/Meter mode, standalone relay mode, transfer/receive endpoints, tool schemas, skills, documentation, and tests.
- Unified all device paths under `/_users/<owner>/<device>/<mount>` (using `/_users/me/<device>/<mount>` for standalone single-account relays).

## CI / CD
- Fixed `scripts/deploy-relay.sh` stdin redirection when verifying JSON rollout output from relay updaters.
- Updated `tests/auth-cli.py` guided setup assertion to match `/_users/<owner>/<device>` output.
