# Compatibility, Deprecation, and Migration Policy

SSMCP detects version skew and deprecated configuration conventions and emits structured warnings telling operators and AI agents exactly what to migrate and by when.

## Structured Warning Format

Every compatibility warning carries:

- `id`: stable identifier (for example `CFG_PUBLISHER_NAME_DEPRECATED`, `VER_CLIENT_BEHIND`, `VER_SERVER_BEHIND`).
- `severity`: `info`, `warning`, or `error`.
- `target`: affected config file, host entry, or peer version.
- `message`: concise reason and observed mismatch.
- `replacement`: exact replacement configuration or command.
- `sunset_version` / `sunset_date`: compatibility deadline.
- `doc`: canonical reference document (`docs/deprecation-and-compatibility.md`).

Example line emitted by `ssmcp --check-config` (stderr):

```text
[SSMCP COMPAT WARNING] CFG_PUBLISHER_NAME_DEPRECATED (config.toml): The `publisher_name` config key is deprecated; migrate to `prefix` before the sunset deadline. Replacement: prefix = "/<device>" (or prefix = "${HOSTNAME}"). Sunset: v0.32.0 / 2027-03-31. See docs/deprecation-and-compatibility.md.
```

Session-scoped deduplication (`SessionDedup`) emits each `(id, target)` once per session to avoid flooding agent context while keeping migration reminders visible.

## Sunset Lifecycle

| Stage | Minimum Window | Runtime Behavior | Required Agent Action |
| --- | --- | --- | --- |
| **Announced** | 1 minor release or 30 days | Runs normally; noted in release notes & `--check-config` | Use the new convention for all new configs |
| **Deprecated** | 2 minor releases or 60 days | Runs normally; emits `[SSMCP COMPAT WARNING]` with replacement & deadline | Notify the user and assist with migration |
| **Soft-Enforce** | 1 minor release or 14–30 days | Prominent warning on writes or requires explicit opt-in flag | Migrate or upgrade before starting new tasks |
| **Sunset / Removed** | After deadline | Hard `error` with exact migration instruction | Stop calling legacy interface |

## Active Deprecation Registry

The authoritative code registry lives in `src/compat.rs` (`DEPRECATIONS`).

| ID | Subject | Replacement | Sunset Version | Sunset Date | Status |
| --- | --- | --- | --- | --- | --- |
| `CFG_PUBLISHER_NAME_DEPRECATED` | `publisher_name` | `prefix = "/<device>"` or `prefix = "${HOSTNAME}"` | `0.32.0` | `2027-03-31` | Deprecated |
| `VER_CLIENT_BEHIND` | `ssmcp` < peer version | `ssmcp update` | `0.32.0` | `2027-03-31` | Deprecated |
| `VER_SERVER_BEHIND` | `ssmcpd` < publisher version | Upgrade `ssmcpd` to match `ssmcp` | `0.32.0` | `2027-03-31` | Deprecated |

See [configuration.d.md](configuration.d.md).
