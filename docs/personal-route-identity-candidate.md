# Opt-in personal route identity: publisher candidate

This is an isolated native publisher implementation for future negotiated
personal mounts. It is not activated by configuration or the normal publisher
startup; it provides the private local key and proof operations required by
the later reviewed receiver/Meter integration. No account or route registration,
host permission, canonical mount path, or user configuration is changed.

Only an explicitly selected, existing native directory capability is supported
in the first version. File mounts, temporary mounts, synthetic directories,
imported/HTTP/stdio/network tools, built-in paths, virtual root and actual host
root are excluded. Ordinary directory content edits do not change identity.
A directory source replacement or mode change rotates its random mount key
and forgets any previous route ID. Removing the explicit selection forgets
that local binding; reselecting requires a new approved route. The whole
selection must be reconciled on every successful config reload, before signing.

The Unix-only implementation obtains device, inode and creation timestamp from
the opened directory capability, never from a remote pathname. Creation time
is required to avoid reusing an old directory inode after replacement; a
filesystem without this identity is unsupported for durable routes. A local HMAC
using the installation secret binds the metadata, exact virtual target and
mode. The raw native path and metadata are not persisted or transmitted.
Windows protected key storage requires separate review and is not enabled.

The protected installation file and lock are scoped to the exact authenticated
relay HTTPS origin and canonical account subject. There is one opt-in active
local identity writer per such scope. The installation key remains stable across
normal reconnects and device-name changes. State writes are bounded, private,
single-link, atomic and fsynced. Corrupt state or a failed update disables the
identity instead of silently replacing it. Loss of local state may generate a
new key only on explicit initialization, never revive a prior server route ID.

The proof API validates the bounded challenge against the authenticated scope,
selected device and target, and its expiry. The signed wire manifest matches
Meter's version-1 contract; it conveys only public key, signature, opaque mount
key, exact target, challenge, and optional previously approved route ID.
Private key material stays local. The publisher cannot create an authorization,
and the remembered route ID must come from the exact authenticated, human-
approved receiver commit for that mount key.

Before any runtime integration, the receiver must negotiate the new capability
explicitly and verify owner/session and positive live channel count in one
current trusted lease, bind an exact published manifest, revalidate current
source key on proof/commit/read, and require existing owner human approval.
The Meter and canonical resource ACL remain authoritative; no virtual home
alias or grant is created by this implementation. Old clients and all normal
publishing behavior remain unchanged.

## Isolated receiver / Meter bridge candidate

The optional receiver Meter setting `personal_route_registry_v1` defaults to
false. With it absent, the legacy channel code does not track registration
readiness. The candidate distinguishes a claimed publisher slot from an
actually upgraded WebSocket channel. A receiver-issued random generation is
valid only while the same owner/device/peer/session has positive ready
channels; loss of the last ready channel invalidates it even when an old
pending claim still exists. The active other-device catalog is derived from
the same authenticated owner's receiver map, rather than supplied by callers.

The narrow internal client is available to future negotiated registration code
only. It revalidates exact Publish scope/audience and active peer generation,
uses the existing private Meter key, validates declared target and proof
shape, bounds request/response sizes and never automatically retries an
uncertain proof/commit. A successful reply is discarded if the generation
changed during the call. The actual publisher transport worker, explicit
selection configuration and canonical alias authorization are not yet wired.
No public registration command or endpoint is introduced by this candidate.

The optional cross-repository integration test uses an actual native directory
signer, actual receiver HTTP client with a synthetic ready channel and actual
Meter owner browser-review endpoint. It runs only against isolated fixture
accounts and state, not a production relay. Given the Meter binary and source
from the reviewed owner-review bridge, and the SSMCP library test executable
from this candidate, run:

```
python3 tests/personal-route-native-pair.py METER_BINARY SSMCP_LIB_TEST_EXE METER_SOURCE
```

It verifies initial owner review/commit, explicit read-only recovery after a
lost commit response, source persistence on reconnect and device rename,
physical directory replacement and stale-proof rejection. It does not claim
that real publisher WebSocket negotiation or `~/` access is available yet.
