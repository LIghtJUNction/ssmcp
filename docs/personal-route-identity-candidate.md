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
