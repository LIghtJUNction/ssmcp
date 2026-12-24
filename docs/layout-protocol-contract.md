# Filesystem layout protocol contract (read-only subset and proposal)

The public SSMCP filesystem shell currently uses the legacy namespace.
An explicitly versioned layout capability must precede the use of a different
namespace. Do not infer support from a website option, a client configuration
preference, or a server software version. This document describes the
existing opt-in read-only subset and compatibility requirements for later
migration. The former fixed directory taxonomy is superseded by the
[compatibility and deprecation policy](deprecation-and-compatibility.md).
Check the authenticated receiver capability for actual availability; a
released binary alone is not evidence that a particular relay has enabled it.

## Discovery and compatibility check

On the existing authenticated account-root shell, the read-only
`layout` command returns a structured result:

```json
{"schema":1,"active":"legacy","supported":["legacy"],"preview_only":["fhs"]}
```

Optional JSON `layout {"schema":1,"view":"legacy"}` checks compatibility
without changing the current directory, root, grants or session state.
A request for `fhs` must return an explicit unsupported error until the
receiver really implements all required operations. Unsupported schemas,
unknown fields, duplicate fields and malformed requests also fail closed.
No client should silently present a FHS layout after such an error.

## Default-off read-only projection

A separate receiver setting, `[meter].filesystem_layout_read_v1`, defaults
to false. Actual availability is determined by compatible receiver configuration and the negotiated descriptor.
It does not enable system resources, alter existing private visibility, or
activate an FHS session. The read-only subset is explicitly unavailable when
the receiver's system-resources flag is set, until a future typed public
projector and collision preflight have been independently verified. If both
flags are set, public/system behavior continues as before and the read-only
projection fails closed. On a root account shell with the flag enabled,
`layout` advertises a `read_only_projection` descriptor for schema 2 and
the operations `ls` and `stat`. The supported active session layout
remains legacy.

The explicit envelope is:

```text
layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt/device"}
```

Ordinary own-device and explicit legacy user-device bookmark paths only are accepted. Schema 2 presents an empty authenticated owner personal home until an explicit owner-bound mount registry exists. It never mirrors devices under /home. The separate legacy me context remains available only through the legacy namespace.
The receiver invokes its exact existing canonical authorized dispatcher
with the original account and bearer. A cloned shell location isolates the
read-only operation from the caller's root and cwd; any result must
round-trip to the authorized canonical identity before names/paths change.
No transfer, mutation, execution, synthetic public or admin path,
account alias, or FHS session activation is supported by this subset.
A second receiver setting, `[meter].filesystem_layout_file_read_v1`,
also defaults to false. It requires the first projection flag and the
system-resources flag off. Only when both read flags are enabled does the
`read_only_projection` descriptor include a bounded content `read`
operation. Enabling list/stat alone will not silently opt users into
content reads.

The explicit binary range form is:

```text
layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/device/file","encoding":"base64","offset":0,"limit":262144}
```

The request must specify a concrete ordinary device resource, encoding
`base64`, offset and a limit between 1 and 262144 bytes. The receiver
delegates to the same canonical read authorization/lock check. A
30-second deadline drops the delegated future rather than issuing a
retry or fabricating a receipt; it does not promise remote cancellation
of work already started. A result must match canonical path, requested
offset, bounded decoded bytes and a consistent next offset, size and EOF.
Only the display path changes; validated bytes remain exact.

The MCPFS implementation provides an explicit `--layout fhs --read-only`
remote mount with positive versioned capability negotiation; the receiver
supplies a synthetic root with only `/home` and `/mnt`. It uses the same
stat/list/read envelope, rejects unsupported mutation/execution, and uses
read-only/noexec/nodev/nosuid FUSE options. A disabled or older receiver
cannot cause a fallback to the legacy namespace. The read-only implementation does not
extend the transfer or invocation interface or activate production flags. Disabled or older receivers reject the explicit envelope without
fallback. Keep the flag off on deployed receivers until independently
reviewed and verified with the compatible full stack.

## Compatibility requirements for later migration

The current read-only FHS paths are preserved compatibility behavior, not a
mandated future directory structure. The receiver, not the caller, must
interpret each negotiated display path.
Every operation must still resolve to the existing authorized resource
before dispatch. Transfer/upload/download use the existing absolute
`/_hosts/DEVICE/...` paths until genuine negotiated FHS support exists.
Later acceptance must cover equivalent legacy/FHS transfer operations,
same-display-name devices belonging to different accounts, shell batches
and real MCPFS operations (not merely ls/stat).
A local FUSE mountpoint or native source beginning with `~/` is distinct
from a virtual account home alias: shells expand unquoted tildes locally.
Use literal quoted SSMCP path strings or TOML keys in future examples.
`${HOSTNAME}` is currently only a publisher-name setting; do not
interpolate arbitrary config values or unrelated path segments. Account-directory discovery does not confer traversal or
resource access. A username, display alias or mode displayed by FUSE is
not an identity or a grant. Existing legacy clients retain their current
namespace. No runtime fallback from a virtual FHS namespace to an ordinary
publisher or host filesystem path is allowed.

MCPFS's existing remote ShellSession sends shell commands to the receiver.
It should opt in to FHS only after a successful real capability check and
use the same negotiated names and structured errors as the CLI and web UI.
No separate OS ACL or virtual alias mapping is introduced in the FUSE adapter.
Synthetic public resources must remain explicitly read-only, with only
reviewed tool execution over their existing authorization mechanism.
Account-level home aliases require a separately reviewed owner-bound
resource record, collision checks, atomic updates and revocation semantics.

## Acceptance

The protocol must be verified with real isolated TLS and paired-account
fixtures. Discovery must be identical for authorized root clients;
explicit unsupported queries must leave the legacy session usable and
preserve every existing permission-denial result. Before an FHS value
appears in the supported list, separate tests must verify equivalent
canonical authorization and resource dispatch throughout the new namespace.
