# Publication prefix migration

[简体中文](path-prefix-migration.zh-CN.md) · Reference: stable v0.30.15.

**Migration target, not an enabled interface.** The proposed user-chosen publication prefix is a presentation path, replacing the user-visible publisher-name configuration only after compatible implementations are verified. It does not replace the stable authenticated device identity. Devices remain containers; an account may choose arbitrary valid presentation names without a required `/home`, `/mnt` or `/files` hierarchy.

## Current versus proposed

| Current resource | Proposed presentation example |
|---|---|
| Device `desk`, mount `/notes`, canonical `/_hosts/desk/notes` | User chooses publication prefix `/work`, preserving the same resource identity |
| Current owner-approved, recipient-bound share of a concrete file | Recipient chooses a destination alias such as `/incoming/report`, preserving only that grant |

These names illustrate the model, not supported configuration keys. The existing `publisher_name`, device-relative mount keys, legacy account/device paths and existing configured sources remain valid. The current optional FHS read-only preview uses supported `/mnt` and `/home` paths; it is separate from the proposed prefix model. A display label is never a credential or permission.

## Migration checklist

1. **Protect the working state.** Keep a private, verified backup of the selected configuration and fragments, relevant access policy state and current release rollback. Record the actual account/device/resource identity, displayed path and revision for each existing mount and share. Do not export credentials, publish private mappings or restore stale permission/usage data.
2. **Precheck without applying.** The current documented local tools `config layout-check TARGET` and `config layout-migrate TARGET --dry-run` validate the existing declared layout and snapshot; `--expect REV` rejects a changed plan. They do not create a new prefix or contact a receiver. For a local declaration-only rehearsal, add `--prefix /work`; the result proposes display names without validating native file types or registered identity and leaves server conflict checks pending. Future prefix migration must likewise validate a revision-bound plan, normalize path names and reject ambiguous, overlapping or reserved destinations before any change.
3. **Review the exact mapping.** Resolve each old canonical resource to the same authenticated identity; a selected prefix or recipient alias changes only its display position. A share retains owner, exact resource, recipient, rights, expiry and current policy revision. A recipient's destination can expose only the already-granted resource. Reject conflicts and ask the user to choose a different unused destination; never silently merge, overwrite or create a broader grant.
4. **Verify compatibility before activation.** Confirm positive protocol capabilities for the exact client/receiver versions, old paths and unchanged authorization. Independently test same invited recipient, denial for another account, expiry/revocation, normalized/colliding names, unchanged source identity and unsupported versions. The agreed release must include a migration guide and actual tested transition; preview, saved configuration or a new binary alone is not activation. Keep the legacy path until the stable owner-approved migration gate is met.
5. **Rollback on failure.** Stop the proposed transition and retain the last working route/configuration. Future applied alias changes need a compatible, reviewed rollback preserving current restrictive permissions and subsequent revocations; do not restore expired or revoked access or stale ledgers. Verify the existing authorized legacy resource still works. Do not remove working paths or update unrelated devices during an incomplete migration.

No prefix-writing or recipient-alias command is specified here until it is implemented and reviewed. Existing sharing uses the current authorization and typed owner review. See [SPEC](../SPEC.md), [current configuration](configuration.d.md), [existing FHS contract](layout-protocol-contract.md), [access](access.md).
