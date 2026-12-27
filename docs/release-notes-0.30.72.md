# SSMCP 0.30.72

- Include the inline fast-path completion wait on transfer start and resume (`src/tunnel/server/transfer/jobs.rs`, `src/tunnel/server/transfer/jobs/receive.rs`).
- Update `tests/device-transfer.py` interruption-and-resume test to use incompressible payload bytes and launch `transfer` concurrently so mid-transfer progress is observed before `INLINE_WAIT` completes on fast Linux loopback hosts.
