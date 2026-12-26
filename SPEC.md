# SSMCP contract

[简体中文](SPEC.zh-CN.md) · Reviewed reference: **v0.30.15** (3accf635).

Five invariants govern paths, access, sharing, state and plugins. **Current** means implemented in the reference version; **preview** requires a confirmed versioned capability; **proposed** means a presentation or design, not an active API.

## 1. One resource tree

Users choose their own device-root-relative mount keys; configured sources are explicit local resources, not an implicit host root. A file-first recipe is optional, not a required directory taxonomy. Display paths preserve the authenticated relay, account, device and canonical resource identity. The future model replaces the visible publisher-name configuration with a user-chosen publication prefix; devices remain resource containers with stable internal authenticated identity.

| Path | Meaning |
|---|---|
| `/path` | Current device-relative mount key |
| `/_users/<owner>/<device>/path`, `/_users/<account>/~<device>/path` | Current canonical access paths |
| `/mnt/<device>/path` | Negotiated FHS read-only preview of the same resource |
| `/home/<account>` | Privacy-filtered preview; device-qualified references require existing access |
| User-chosen publication prefix | Proposed primary display route; no fixed category or device-name prefix required |
| Virtual `~/path` | Optional proposed account alias, never a mandatory root |

No predefined content categories or global aliases are required. `/home` and `/mnt` above describe the existing negotiated preview, not the future mandatory directory layout. Preserve only existing reserved security namespaces and reject path traversal, ambiguous routes and collisions; a user-defined label never grants access. Local shell home expansion is distinct from virtual `~/`. Legacy remains until matching clients, relays and permissions have been verified and the owner-approved migration condition is met. Partial/denied/unsupported projection cannot silently fall back. File reads are independently gated; preview does not add mutation, execution or transfer aliases. Worker v0.2.3 remains legacy. See [layout](docs/layout-protocol-contract.md), [prefix migration](docs/path-prefix-migration.md), [MCPFS](docs/mcpfs.md).

## 2. One permission check

Every operation uses the existing canonical dispatcher and satisfies all applicable identity/session, publisher mount, OS, receiver ACL, workload/share and lock restrictions. Names, UI switches and directory discovery are not grants. Local Unix UID/GID govern local OS permissions (including IPC), not cross-relay identity or business roles. An agent never inherits owner authority from its label or role; recipient and operation must be explicitly bound. The default receiver policy is owner-only; mount mode is an upper bound. Read/write/execute and ancestor directory permissions remain distinct. `ro` and `rw` may summarize actual file permissions in presentation; a unified guest/drop-only mode is proposed, not an implicit write-only capability. ETag-aware writeback and trash are not new behavior promised by this contract. Preserve legacy restrictions. Privileged requests and lifecycle actions remain separately reviewed locally; no new root/execution interface. See [access](docs/access.md), [workload authorization](docs/workload-authorization.md).

## 3. One scoped share

Owner, canonical resource, recipient, permissions, expiry and policy revision remain bound in the actual authorization. The proposed recipient-controlled destination alias binds only the already-granted resource and cannot change its scope. Conflicts must be rejected with an explicit alternative; no implicit overwrite or merge. Existing typed review and rechecks are required; pending, approved, denied, expired and revoked remain distinct. Unknown or stale decisions fail closed. Revocation limits subsequent access under existing checks; it does not recover delivered bytes or guarantee immediate interruption of in-flight bytes. Existing separately approved link mechanisms retain their scope; this contract adds no anonymous access, token issuance or execution lease. Temporary file references are read-only, identity- and time-bound. See [sharing and access](docs/access.md), [transfer](docs/file-transfer.md).

## 4. Desired state is not active state

Distinguish saved, validated, applied, connected and completed. Offline preview or validation does not activate configuration. Current variables are field-specific: the exact publisher-name `${HOSTNAME}` placeholder and literal `${NAME}` / `${NAME:-default}` references in supported resource settings (process environment before adjacent `ssmcp.env`). Missing required values and invalid paths are errors. Proposed plugin-local permitted nonsecret environment and date/time values are not arbitrary expressions; no execution, network lookup or secret rendering in public paths or logs. Connection health differs from login and individual authorization/results. Report actual structured outcomes, bounded progress and safe errors, preserving unknown states and protecting secrets. Timeout is not a mutation receipt; no blind replay. New remote configuration, cache/offline write or device control is outside this contract. See [configuration](docs/configuration.d.md), [CLI](docs/cli-management.md).

## 5. One plugin lifecycle

The typed schema-1 manifest and existing config validation are authoritative. Discovery, reviewed installation/update, typed settings, enable/disable and runtime state are distinct. Stale reviews require fresh review; removal preserves unrelated files/services. Runtime companions retain their local manager. No arbitrary health checks, hooks or implicit installation, execution or permission grants. **Proposed directory convention:** one plugin folder with one declarative manifest, optionally README, icon, templates and resources. Proposed sources are Git, a local folder or a standard ZIP archive (suggested extension `.ssmcp-plugin`); each becomes a declaration directory pending review of source, integrity and allowed imported files before explicit local enablement; a declaration may refer only to an existing locally reviewed process and its actual authorized capabilities. Keep each plugin's ordinary environment settings isolated; protect secrets separately and never display or export them. An optional local manager may open the plugin folder only when a supported, already authorized local directory is available; a web UI does not open a remote host directory. Current managed fragments and typed schema remain authoritative. See [plugins](docs/plugins.md).

## Product direction (proposed)

- Separate client/publisher and receiver responsibilities in the spirit of SSH and SSHD, using one consistent existing protocol model. An independent optional `ssmcp-shell` and one main configuration plus one fragment directory per endpoint are design targets; current receiver configuration does not load publisher fragments.
- Keep Android and web information structure consistent: resources, actual connection status, permissions and owner-approved operations.
- Give ordinary file transfers an SCP-style source/destination mental model. Independent relays retain independent connection lifecycles. A future cross-relay file-share or nested presentation must preserve the original resource identity, source-owner authorization, recipient and scope; acceptance precedes the recipient's chosen destination. Reject collisions and cycles, preserve revocation and existing legacy access. No generic transitive grant or remote tool orchestration is implied.

**Acceptance:** matching client/receiver, legacy compatibility, canonical authorization and revocation, isolated regressions, signed reviewed release. 0.30.14 passed six native and six installer platform gates. Prior dual-account hosted 0.30.13/Meter 623ab61 synthetic TLS/OIDC/wallet tests established read-only parity and cross-account denial, not universal live compatibility.
