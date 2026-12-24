# SSMCP product and security contract

[简体中文](SPEC.zh-CN.md) · Reference implementation: reviewed **v0.30.14** (98cf67f7).

This is a contract for the observable product, not a new protocol or a declaration that every server runs the same features. **Implemented** means present in the reference release; **preview** means positively negotiated, explicitly enabled, and narrowly scoped; **proposed** means unavailable until implementation and acceptance. Clients must use the actual server capability and authorized resource, rather than infer access from a version, URL, name or UI preference.

## 1. Resource names and ownership

| Name | Contract |
|---|---|
| Publisher mount key `/path` | Device-relative absolute resource name. Source is an explicitly configured local file, directory, virtual directory or resource reference. It is not the host root. |
| `/_hosts/<device>/path` | Implemented legacy own-device route. |
| `/_users/<account>/~<device>/path` | Implemented explicit legacy account/device route. Public name discovery alone grants no traversal or content access. |
| `/mnt/<device>/path` | Negotiated read-only FHS preview of the same canonical own-device resource. |
| `/home/<account>` | Negotiated preview of the privacy-filtered account catalogue/personal directory; explicit device-qualified references are supported only when canonical access permits them. A personal home has no implicit default-device mount. |
| Virtual `~/path` | Proposed distinct owner-bound account mount intent. It requires an explicit resource identity, owner, revision, collision check and revocable authorization before becoming active. A local shell's home expansion is a different concept. |

Identity is the authenticated relay/account, registered device and canonical resource, not a display string. A path's display name may change while its authorization identity remains unchanged. Overlapping or ambiguous aliases must fail closed. Device-relative mount keys remain compatible; an offline layout preview does not write configuration or activate a route.

Names such as `/drive`, `/inbox`, `/shared`, `/_sys`, `/srv`, `/etc` and `/usr` are not guaranteed global FHS aliases. Existing device-local mounts must remain distinct. Native receiver preview exposes only explicitly supported paths. Worker v0.2.3 uses its legacy single-owner namespace. See [layout protocol](docs/layout-protocol-contract.md), [migration design](docs/virtual-layout-migration.md) and [configuration](docs/configuration.d.md).

## 2. Permissions and dispatch

Every operation must resolve the canonical resource and satisfy **all** applicable checks: authenticated identity and current session; publisher mount constraints and actual OS permissions; receiver account/resource ACL; any narrower workload or share grant and resource lock. No implicit cross-account permission. A name, UI switch, file mode display, discovery result or ordinary human confirmation does not grant another operation.

Directory traversal requires search permission at every ancestor, listing additionally requires read permission, creation requires write and search of the parent. Existing-file read, write and execution are distinct permissions; atomic replacement also requires the applicable parent permission. A mount mask limits access and does not create OS permissions. Directory modes do not recursively change the modes of existing children. Current no-policy receiver defaults to owner-only `0700`; a publisher's omitted mode is a permissive upper bound, not an independent grant. Legacy policies must retain their restrictive meaning during migration.

Execution, file access, privileged OS operations and device lifecycle management are separate capabilities. Design defaults must grant only the explicitly intended scope; the current Android ordinary shell runs under a non-root identity, with separate privileged-request policy. A permissive legacy policy is not evidence of safe defaults. Keep sensitive decisions bound to the real owner and exact operation; prefer explicit local review or denial, not blanket execution or elevation. No new root gateway, arbitrary executable delegation, remote restart or persistence interface is established by this contract. See [access](docs/access.md) and [workload authorization](docs/workload-authorization.md).

## 3. Sharing, expiry and review

A share is a scoped authorization, not a copy or a renaming. The owner must review the resource, account/device, intended recipient, allowed operations and explicit expiry/continuation choice. Named grants, resource locks and policy revisions must be rechecked by the actual authorization layer. Sharing and permission changes use their existing typed human-action flow; an ordinary confirmation does not substitute for resource authorization.

Action status distinguishes pending, completed, rejected and expired. Only a genuine matching approval can satisfy its own action; stale, expired, revoked, mismatched or unknown identity must be rejected. Revocation prevents subsequent access subject to existing stream checks; it cannot recover bytes already delivered. Existing legacy link-sharing mechanisms, where supported, remain narrowly owner-reviewed with their own restrictions. This contract introduces no anonymous access, new share-token issuance, implicit public resource or execution lease. Explicit sharing and temporary-mount lifetime are distinct; temporary file references are read-only and bounded by expiry and file identity. See [access](docs/access.md) and [file transfer](docs/file-transfer.md).

## 4. Read-only FHS and client parity

Legacy remains the active session layout. FHS read-only preview requires a positive versioned descriptor; listing/stat and bounded file bytes are separately gated. No mutation, invocation, public/admin expansion, persistent session switch or transfer alias follows from these flags. Every display result must match the original canonical authorized result. Unsupported, partial, denied or malformed operations must not fall back into a broader namespace. Android and MCPFS may display or mount only the negotiated subset; MCPFS read-only projection preserves canonical ACL and explicitly excludes execution and mutation. Ordinary transfers retain existing canonical paths. See [MCPFS](docs/mcpfs.md) and [layout protocol](docs/layout-protocol-contract.md).

## 5. Transparent state and failures

Distinguish configured (desired), locally validated, applied/reloaded, connected and operation-completed states. A saved config or new binary is not proof that the running process has applied it. Offline config validation does not cause publication, login or restart. Per-relay connection health is separate from sign-in, per-request authorization and response success; partial connectivity is not a global failure. Unknown means unknown.

Report existing structured outcome classes, safe next steps and bounded receipt/progress data. Do not echo credentials, raw authorization artifacts, sensitive request contents, or invent a remote error cause from an aggregate flag. A timeout or disconnected response does not confirm that a mutation did or did not occur; no blind replay. Local service actions remain local and explicit. A future owner management screen must expose only existing authorized status and validation, with sensitive changes going through the appropriate local review. No automatic activation or remote configuration write is specified here. See [CLI management](docs/cli-management.md).

## 6. Plugin lifecycle and compatibility

The existing typed schema-version-1 plugin manifest and config validation are authoritative. Discovery, install, configuration, enable, update, disable, removal and running state are distinct; a preset or manifest cannot implicitly install/start arbitrary software. Review exact managed manifests and supported typed settings before enabling; stale fingerprints or changed settings require a fresh review. Disabling/removal affects its managed mounts and does not erase unrelated config or local services. Runtime companions are separate from MCP manifests and use their established local manager/update process. No new executable health checks, hooks or broad permissions are defined. See [plugins](docs/plugins.md).

Changes must include a compatible legacy path or explicit unsupported result, current permission/revocation checks, independent source review, versioned release and relevant synthetic regression evidence before activation. The reviewed 0.30.14 release passed the six native and six installer platform gates; the FHS/ACL fixtures cover legacy and feature-off/limited/full preview semantics, not permission expansion. A separate actual isolated hosted test paired 0.30.13 with Meter 623ab61 and two synthetic OIDC accounts plus mock wallet receipts, confirming same authorized read-only results and cross-account denial. These are scope-specific acceptance results, not guarantees for every device, live service or future release.
