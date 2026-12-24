# Historical virtual layout design and compatibility notes

The fixed directory taxonomy below is a **superseded design record**, retained
for understanding previous previews and migration checks. It is not the
mandatory layout or a current implementation plan. The current direction is
[user-chosen publication prefixes](path-prefix-migration.md); those proposed
prefixes are not an enabled interface.

The receiver can negotiate an explicit schema-2 read-only subset for `/home`
and `/mnt`; it is disabled by default. Keep existing publisher mount keys.
See [the current layout protocol contract](layout-protocol-contract.md) for
actual supported runtime behavior, including legacy compatibility. The
historical table does not advertise availability or confer access.

| Historical proposed view | Existing resource identity |
| --- | --- |
| `/mnt/device/resource` | Existing authorized device mount |
| `/home/user` | Personal mount namespace (currently empty; explicit owner-bound aliases remain pending) |
| `/home/user/device/resource` | Explicit compatibility route to an existing authorized device; not an automatically enumerated duplicate |
| `/srv/groups/group` | Existing team catalogue and ACL |
| `/srv/shared` | Existing shared catalogue and ACL |
| `/etc`, `/usr/bin` | Reviewed public server resources only |
| `/_admin` | Explicit administrative namespace only |

These are virtual resource paths, never native operating-system paths.
No aliases bypass authorization. User discovery remains separate from
directory traversal: a visible username alone grants no access.
Existing private visibility choices stay intact.

## Configuration compatibility

The existing publisher TOML uses keys starting at the device’s own virtual root, such as `/documents`, and separate local resource sources as values. The leading slash is relative to this publisher’s root, not the host filesystem or the consumer namespace. For a registered device `phk110`, `/documents` is addressed as `/_hosts/phk110/documents` in legacy and `/mnt/phk110/documents` when read-only FHS is negotiated. Do not prefix mount keys with `/mnt/<device>`: this is accepted as a literal nested device-local key, not as a consumer-global target, and would add the device prefix twice in the projected view. A single trailing slash is canonically removed, so `/documents` and `/documents/` refer to the same target. The legacy publisher preserves the first claim in configuration order and reports conflicts; `config layout-check` rejects duplicate canonical declarations instead of choosing an alias. Configuration syntax validation alone is not a collision preflight. For example, a published
`/home` remains a real device resource even when the new consumer view has
a virtual `/home`. Native source `~/Documents` still means the publishing
device's local home, not the authenticated account's virtual directory.
The existing parser rejects unknown keys, so keep layout preference in
a versioned separate client sidecar:

```toml
# client-layout.toml preview preference, not part of config.toml
schema = 1
layout = "fhs"
```

Use the offline command `ssmcp config layout-check TARGET` (optionally
`-F FILE` or `--system`) to inspect the declared mounts and sidecar
preference. TARGET is a configured alias or a literal user@server using
the existing default-host settings. The optional sidecar must be a regular
file no larger than 16 KiB. It reads the selected config and fragments, but does not load
imported resources, resolve a symbolic device name or contact a relay.
The JSON result states `runtime_layout_enabled: false`. Configured
publisher names are declarations, not proof of registration or access.
Missing sidecar means legacy. Unknown schema versions fail closed, and
duplicate canonical targets require manual review.

The layout preview shows new names without rewriting existing resource identities:

```text
existing device target /documents   => /mnt/my-device/documents
existing device target /home        => /mnt/my-device/home
existing device target /            => /mnt/my-device/
```

Where the user intentionally writes a virtual target,
`/mnt/${HOSTNAME}/documents` uses the existing device registration
identity mechanism. The editor must consume the verified resolved device
identity; it must not blindly interpolate a process environment variable,
read device serials, or rewrite existing explicit aliases.
A virtual `~/documents` declaration in the schema-2 sidecar is an intent to create a distinct account-level mount alias at `/home/<authenticated-handle>/documents`, not an implicit primary-device route. It is not a supported publisher `[mounts]` key today. Keep the working `/documents` key for the device mount; use the sidecar only to preview the personal alias.
That declaration must remain unresolved until its server-side owner,
resource identity, revision, permission checks and a collision-free route
are established. No pathname inference grants write permission.

The migration preview rejects ambiguous canonical keys. Creation of new
owner-bound aliases must additionally check overlapping device names,
existing aliases, registered mount route revisions, and reserved
synthetic nodes. Failed validation leaves the old configuration intact.
Future file-writing support must reuse current locking, candidate
validation, compare-and-swap revision checking and private atomic file
replacement; it is outside these preview tests.

Do not insert new syntax into shipped defaults, comments or quick-start
examples before the actual parser, server and consumers support it. Keep
historical release examples and canonical SDK paths compatible.

## Compatibility requirements retained from the historical design

The existing authenticated read-only subset opts in explicitly. The former
fixed-layout proposal is superseded; the following authorization and
compatibility requirements remain relevant to any separately reviewed
migration, including user-chosen publication prefixes.
The server maps each display path to the existing typed resource before
performing the same authorized operation. Meter and CLI must use this
authority rather than independently defining access rules.

MCPFS should use the same negotiated remote namespace, display directory
entries consistently, and translate structured authorization/not-found
responses into EACCES/ENOENT. Do not infer user/group rights from generated
FUSE UID/GID or chmod bits. Missing permission stays missing even when a
user directory name is enumerable. Existing explicit access-request
interaction remains separate from directory scanning. Host filesystem
paths and Linux account permissions are untouched.

A release requires paired-account and legacy/new-view regression testing,
including equivalent authorized and denied operations, path collisions,
public read semantics, ordinary native mount names and all supported
publisher platforms. This historical document and its tests alone do not enable
any additional protocol or change any deployed configuration.

### Shared projection and transfer boundaries

The offline preview formats declared device targets without changing their
canonical identities. Historical test-only projection mappings deliberately
distinguish ordinary canonical paths, synthetic catalogues, public resources
and administrative resources. They confer no access. Current runtime support
is the separately documented, authenticated schema-2 read-only subset.

In any separately approved migration, distinct accounts with the same registered
device display name must resolve to distinct existing account/device routes.
A user-level alias first component must be allocated against the same
authorized account namespace as device names: do not shadow a device and
do not fall back to an implicit primary device if an alias is missing.
The current candidate has no account-level alias registry and maps only
explicit device-directory projections.

Only `/mnt/DEVICE/file` is a candidate for existing own-device file transfer
operations. Cross-account `/home/OTHER/DEVICE/file`, shared resources,
synthetic public resources and administrative paths cannot silently enter
that transfer parser. The existing canonical `/_hosts/DEVICE/file` parser,
native path validation, authorization, quotas and cancellation behavior
remain in force. Relative shell paths, FHS chroot behavior, transfer request
fields, and canonical results all require a single negotiated server view
before runtime support is advertised. Do not use a client-side rewrite as a
substitute for that negotiated receiver authority.

### Optional metered tool-call admission count

The standalone Meter can retain accepted external MCP tool-call counts.
The receiver feature is disabled unless `tool_call_statistics = true` is
explicitly set in `[meter]` and the compatible standalone Meter has its
top-level `tool_call_statistics = true`. Deploy Meter first, then receiver;
disable receiver counting before rolling back Meter. Remove the new config
key before rolling back to an older binary. The Worker and unmetered/embedded
receiver paths are unaffected.

The receiver explicitly negotiates the internal v1 capability with its local
Meter before recording the first call; an unavailable or old Meter is rejected
when the feature is enabled.

One recognized, authenticated, session-valid `tools/call` after normal input
admission counts once, including later tool errors and resource denials.
Internal subcalls, discovery, notifications, invalid sessions and unknown tools
do not count; one shell batch is one external call. A receiver-generated random
admission event is reused across an uncertain local transport retry; another
client submission is a new admission. The separate durable Meter ledger
provides own-account, administrator and public aggregate queries, not successful
execution metrics. If enabled statistics storage is unavailable, the receiver
returns 503 before dispatch without changing the existing byte accounting.

### Historical schema-1 rejection fixture

Do not select a new view merely by appending an extra JSON tool argument:
older shell receivers may ignore unknown fields. The earlier test proposal
used the following schema-1 envelope; it is retained only to explain the
old-server rejection fixture, not as a supported command. See the current
[layout protocol contract](layout-protocol-contract.md) for schema 2:

```text
layout read {"schema":1,"view":"fhs","op":"ls","path":"/mnt/device"}
```

The schema-1 example is test-only and is not an available user command.
Its original proposed scope was absolute, canonical-mappable own-device/
user-projection paths and list/stat only. The supported schema-2 subset and
its exclusions are documented separately; the old fixed hierarchy must not
be inferred from either the schema-1 fixture or a schema-2 descriptor.

After the existing backend authorizes a canonical resource, a result
projector may change its display path and projected directory child names.
The projected path must round-trip to the original canonical identity;
child entries must be exact immediate children of the authorized parent.
Ambiguous, unexpected, duplicated and cross-owner result paths fail closed.
Effective permissions and other metadata are not fabricated or broadened.
A legacy primary publisher must never act as a fallback for an unrecognized
new envelope or virtual directory. Legacy clients and name visibility remain
unchanged. Public system-resource negotiation and persistent account aliases
require separate authorization and rollout review.

The isolated old-server compatibility regression
`tests/layout-old-compatibility.py` verifies the envelope returns an error
even when its JSON includes the path of an actually authorized legacy
resource; the same legacy resource remains usable through its original
command and the session's root and cwd remain unchanged.
