# Filesystem layout protocol contract (proposal; not enabled)

The public SSMCP filesystem shell currently uses the legacy namespace.
An explicitly versioned layout capability must precede the use of a different
namespace. Do not infer support from a website option, a client configuration
preference, or a server software version. This document describes the
candidate contract. It is available only in this source candidate, not the deployed receiver.

## Discovery and compatibility check

On the existing authenticated account-root shell, the candidate read-only
`layout` command will return a structured result:

```json
{"schema":1,"active":"legacy","supported":["legacy"],"preview_only":["fhs"]}
```

Optional JSON `layout {"schema":1,"view":"legacy"}` checks compatibility
without changing the current directory, root, grants or session state.
A request for `fhs` must return an explicit unsupported error until the
receiver really implements all required operations. Unsupported schemas,
unknown fields, duplicate fields and malformed requests also fail closed.
No client should silently present a FHS layout after such an error.

## Future negotiated FHS

The receiver, not the caller, must interpret each negotiated display path.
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
