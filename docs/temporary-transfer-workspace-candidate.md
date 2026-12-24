# Candidate: explicit temporary transfer workspace

This document is a proposal, not a runtime feature. Existing native mounted
paths, transfer capabilities, expiry and owner ACL remain authoritative.

## Scope and lifecycle

- Create a local private workspace only after the owner selects an existing
  directory that is already writable by that process and permitted for the
  intended files. Do not implicitly select a mount, provision a new share or
  grant file, tool or network permissions. The user chooses a destination for
  each transfer as today.
- Allocate one unique, owner-private child directory; keep a small local state
  manifest with opaque ID, time of creation, configured byte budget and expiry,
  and owned file receipts. Suggested defaults for review: 256 MiB reserved and
  24 hours. Enforce the actual capacity before admission, while streaming, and
  on concurrent write reservations; reject a request if free capacity cannot
  be established. No quota may be inferred from a directory listing alone.
- Bind the directory handle and the ownership record to the exact selected
  root, refuse links and external paths, and use native file-capability checks
  for creation and publication. Reserve a fresh destination and verify length
  and digest before publishing; never replace another file by default.
- On expiry, reject new writes and display a reviewable summary. Expiry is
  a status, not authorization to delete files. The owner can confirm an exact
  workspace cleanup or extend expiry. Cleanup must revalidate ownership,
  identity, reference activity and file list; refuse changed or unrecognized
  items and preserve unrelated/user files. No background recursive deletion.
- Reconnect and cancellation preserve existing transfer authorization and
  ticket receipts. A paused transfer is not complete. If a service restart has
  invalidated an in-memory ticket, report the old transfer as unavailable and
  require a fresh explicit transfer choice rather than silently replaying it.

## Required acceptance before implementation is enabled

Use only isolated synthetic accounts/files: own write vs read-only/foreign
mount, invalid/expired workspace, simultaneous reservations exceeding the byte
budget, interrupted upload resume, unknown completion, replaced directory or
link, cleanup preview/cancel, and confirmation after concurrent file creation.
Verify another workspace and unrelated files stay byte-identical. An unsupported
platform or inability to establish ownership must fail closed, leaving the
ordinary existing file transfer path unchanged.
