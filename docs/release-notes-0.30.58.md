# SSMCP 0.30.58

- Preserve `Meta.context` across synthetic mock `context` payloads in `verify_direct_call` (`tests/https-tunnel.py`).
- Set `codegen-units = 16` in `[profile.release]` for parallel LLVM codegen.
- Cache compiled Cargo dependency artifacts (`target/{debug,release}/{deps,build}`) in `.github/workflows/release.yml`.
