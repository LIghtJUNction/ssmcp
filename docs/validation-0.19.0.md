# SSMCP v0.19.0 validation

Validated on 2026-12-10 (Asia/Taipei).

## Source and release identity

- SSMCP: [1124ac6dbaef60b724687f336d7b31e0cf20ed70](https://github.com/LIghtJUNction/ssmcp/commit/1124ac6dbaef60b724687f336d7b31e0cf20ed70), immutable tag `v0.19.0`.
- Meter: [9e4be156461933612e55101c566ee94212911b39](https://github.com/LIghtJUNction/meter/commit/9e4be156461933612e55101c566ee94212911b39).
- [Published release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.19.0): 18 assets; complete manifest, SHA256SUMS and GitHub asset digests agree.
- This later validation and AUR recipe update does not move the release tag or change its compiled source.

## Local acceptance

| Check | Result |
| --- | --- |
| SSMCP `cargo test --locked` | 161 passed; 1 pre-existing ignored test |
| Meter `cargo test --locked` | 113 passed |
| Meter `tests/device_login.py` using real Meter and SSMCP executables | 14 groups passed |
| Meter `tests/mount_browser.py` | 8 groups passed |
| SSMCP `tests/server-trust.py` | Passed |
| Rust formatting and Git whitespace checks | Passed |

The device flow suite uses temporary state, synthetic accounts and a local verified TLS endpoint. It covers existing browser sessions, hosted OIDC return, explicit confirmation, refusal, CSRF and origin checks, client/resource binding, concurrent single-use redemption, account-name isolation, refresh rotation, private credential storage and real CLI background reconnection. Anonymous lookup limits cannot consume an authenticated account's lookup allowance.

The full SSMCP test suite was followed by a fresh build and targeted OAuth tests after the device display name was changed to use the configured publisher name. The 14-group device flow suite was rerun against that rebuilt executable and passed.

## Native, Android and installer checks

[Native build 48435101911](https://github.com/LIghtJUNction/ssmcp/actions/runs/48435101911) and [published installer verification 48437562045](https://github.com/LIghtJUNction/ssmcp/actions/runs/48437562045) both succeeded for Linux, macOS and Windows on x86_64 and aarch64. All six native build records identify the frozen release commit and the same build run.

Android was built from the same commit using the repository's API 26 module build. The resulting KernelSU module was installed on a rooted PHK110 and its running publisher reconnected using existing credentials. The configuration hash stayed unchanged. Both the live module and the staged module for the next normal reboot contain version 0.19.0.

Five Linux x86_64 publishers were upgraded and queried again through their live connections. Their running process executables match the published binary. Both independently deployed receivers also match the published receiver binary.

| Executable | SHA-256 |
| --- | --- |
| Linux x86_64 publisher | `e0aa4ac9b9bb4865ba19a13a5fb0562b4c6f02b76eedc5a574198af079c4dd96` |
| Linux x86_64 receiver | `71efcdd9c4027052a6140f0b9cc0653793e4543b3642ae0fe97f991f868b6bf6` |
| Android arm64 publisher | `059d82c257564e714fa6d2d6ee8bcbfba4bb573d71d04f91447cf3355b23aa0c` |

The Arch binary package was assembled from the verified Linux archive and installed through pacman. Source and binary AUR recipes use the final published archive hashes. The recipes are included in the release; this record does not claim an AUR-hosted repository push.

## Independent deployments

[Meter deployment 48434984454](https://github.com/LIghtJUNction/meter/actions/runs/48434984454) updated both authorization services. [SSMCP update 48437568313](https://github.com/LIghtJUNction/meter/actions/runs/48437568313) updated each deployment's receiver and publisher successfully.

Live checks passed for both `https://ssmcp.lmm.best` and `https://api.lmm.best/ssmcp`:

- Metadata advertises the correct device authorization endpoint.
- Device-only client registration returns 201 and code creation returns 200.
- The verification page returns 200 and responses prevent caching.
- An unauthenticated approval request is rejected with 401.
- Token polling returns `authorization_pending` before approval.

These live checks did not approve a production test authorization. Successful authorization, token redemption and background reconnect were exercised in the isolated end-to-end suite.

## Behavior boundaries

New devices show a ten-minute code, and an already signed-in browser confirms each new device. Each deployment keeps its own browser session and account namespace. Successful authorization creates independent refresh credentials rather than copying another device's credentials.

Pending codes are held in one Meter process; a restart discards pending requests and the user must request a new code. Existing saved refresh credentials remain valid. Existing remote MCP consumer login is unchanged; this release adds the device flow for publisher login.

Usage and endpoint details: [device-login.md](device-login.md).
