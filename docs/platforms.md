# Platform verification

[English setup](getting-started.md) · [中文入门](getting-started.zh-CN.md) · [Connection diagnosis / 连接诊断](connection-compatibility.md)

The [official workflow](../.github/workflows/release.yml) separates native source builds from verification of published installers. Both modes use an existing release tag and its full commit SHA.

## Current release gates

This section describes the procedure from v0.13.3 onward, not the result of a completed run. The historical evidence below keeps its original source revisions and outcomes. See the [v0.13.2 candidate status](release-notes-0.13.2.md) for the Windows test failure that blocked its publication.

Dispatch the workflow from the frozen tag. Set `release_tag` to that existing tag, `source_sha` to its 40-character commit SHA, and `mode` to `build` or `verify-installers`. A tag/SHA mismatch must fail before building or installing. The workflow has `contents: read`; it does not create tags, publish releases, or promote `latest`.

| Stage | Required work |
| --- | --- |
| Frozen source | Commit the release source and version metadata, create the tag, and use its resolved commit SHA for all builds. Keep the v0.13.0 and v0.13.1 preview tags and the unpublished v0.13.2 candidate tag unchanged. |
| `build` | Build and test native Linux, macOS and Windows packages for x86-64 and ARM64 from that tag. Protocol checks use the newly built binaries. This mode does not use an older `latest` installation as evidence for the candidate. |
| Android | Build the ARM64 module locally from the same SHA with Kam 0.6.16 and NDK r30. Record the actual NDK revision from `source.properties`, its file hash, and the client binary and module ZIP digests. |
| Complete release | Run `scripts/release-artifacts.py assemble` with the [signed manager APK](../packaging/magisk/README.md#build) (`--apk`), then finalize and verify the assets. Publish with `latest=false` so the versioned downloads are available for testing. |
| `verify-installers` | Run all six native installer jobs against the exact release tag. |
| Promote to `latest` | Require all six jobs to pass **and** check the Android assets below. Leave `latest` on the previous complete release if either check fails. |

Magisk and KernelSU check `releases/latest/download/` for the feed matching the installed ZIP. Confirm that the candidate includes both pairs:

- `ssmcp-magisk-update.json` → `ssmcp-magisk-arm64.zip`
- `ssmcp-magisk-with-app-update.json` → `ssmcp-magisk-arm64-with-app.zip`

Also check for `ssmcp-android.apk` and `ssmcp-android-update.json`. A passing installer run alone does not prove the companion files are present: [`verify-published`](../scripts/release-artifacts.py) only checks their metadata when the manifest declares `android_build.app`.

The versioned source archive excludes `packaging/aur` and `packaging/aur-bin` to avoid a checksum referring to the archive that contains it. Generate AUR recipes and `.SRCINFO` separately using the final source archive checksum. Later AUR metadata and verification records can be committed to `main` without moving the release tag.

Record completed runs with their source SHA, workflow URLs, actual test outcomes and packaged-asset checksums. Distinguish package digests from the outer GitHub Actions artifact ZIP digests. Final counts and run links may be added in an evidence commit after they exist; historical results do not establish that a new candidate passed.

## Release verification for v0.30.8

[Source](https://github.com/LIghtJUNction/ssmcp/commit/9a8dd933583ecc20e540ce95877dea1f0da80451) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.30.8) · [Native builds](https://github.com/LIghtJUNction/ssmcp/actions/runs/51275119030) · [Installer checks](https://github.com/LIghtJUNction/ssmcp/actions/runs/51277837960)

All six native build jobs, all six exact-version installer jobs and all six main branch verification workflows for the frozen commit passed. All 23 immutable published assets matched their local SHA-256 and sizes; `SHA256SUMS` SHA-256 is `e424addf0ee3b6279b866d6cd64812ea3540b0f6456989ac5e8a7046a19c55c1`. On the identical source tree 353 Rust tests passed (4 ignored), strict Clippy passed, and actual plugin and consumer profile lifecycle tests passed. The ARM64 Magisk module SHA-256 is `b27872be81989307820e47439d59c40166c21aeb136f3f660bdf220d36742731`. Android manager 0.2.19 (31), non-root publisher 0.30.8.1 (13), and the previous stable APK share the same signing lineage. The manager APK hash is `58c9a1786d9a7a057f4b724ac83af395ad301445766cfd343bf152aa80a21d54`. Every latest update feed was checked byte-for-byte; the public APK was downloaded and verified. This build did not perform a rooted-device installation or modify production services.

## Release verification for v0.30.7

[Source](https://github.com/LIghtJUNction/ssmcp/commit/8d391c51f0e44f9b435b9f0e8ed5a5dad5376fa2) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.30.7) · [Native builds](https://github.com/LIghtJUNction/ssmcp/actions/runs/51265085686) · [Installer checks](https://github.com/LIghtJUNction/ssmcp/actions/runs/51267172663)

All six native build jobs and all six exact-version installer jobs passed. The 23 published assets matched their recorded sizes and SHA-256 values. The SHA-256 of `SHA256SUMS` is `742339d18a6067d685dbec7a3931998b98091847ec20879df4e17a2a4ddff47f`. Every main branch verification workflow for the frozen commit passed. The ARM64 Magisk module was built with Kam 0.6.16 and NDK 30.0.16248370; its SHA-256 is `97f45caba42249187c92b302182a111a6541faabfd64aec54931c6baa43d9a52`. The signed manager 0.2.18 (code 30) and the non-root publisher 0.30.7.1 (code 12) use the same signing lineage as the previous stable package; the manager APK SHA-256 is `0823aa9bc48868795faba7515d930f5558acfcb8f10781d362ba01f7077d1f68`. The published APK and all update feeds matched the exact local bytes. No rooted-device installation test was performed by this release build.

## Release verification for v0.30.1

[Source](https://github.com/LIghtJUNction/ssmcp/commit/6865c186c2e577d7e72a8e137f8cae9e39e11c29) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.30.1) · [Native builds](https://github.com/LIghtJUNction/ssmcp/actions/runs/50975320733) · [Installer checks](https://github.com/LIghtJUNction/ssmcp/actions/runs/50976741791)

All six native builds and six installer checks passed. The 23 published assets matched their local sizes and digests. The SHA-256 of `SHA256SUMS` is `094717fcc109b6d1451800903425628636594b422347c902655aaf8e55b984a2`. The ARM64 publisher uses version code 3001. The signed manager remains at 0.2.12.

The Linux test run passed 330 tests with four ignored. Strict Clippy reported a media filter warning on the tag. The follow-up on main simplifies the filter. Arch package revision 2 uses the same released binaries and pins the [editor completion fix](https://github.com/LIghtJUNction/ssmcp/commit/03dc6df17b7a83a33e8527cea71359d8584230a8). Run `node tests/omarchy-completion.mjs` to exercise both global and host mount tables.

## Release verification for v0.30.0

[Source `855a34b`](https://github.com/LIghtJUNction/ssmcp/commit/855a34b901fa16f98705e55e7d72c220eff4cc9e) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.30.0) · [Native build](https://github.com/LIghtJUNction/ssmcp/actions/runs/50837821805) · [Published installers](https://github.com/LIghtJUNction/ssmcp/actions/runs/50842155995)

The six native builds and six installer checks passed. All 23 published assets matched the local sizes and SHA-256 values. The digest of `SHA256SUMS` is `87e02c1187baf77a844be5aa98e4a25ea196119dfde69f765d34dcf53785d301`. The Android ARM64 module was built with kam 0.6.16 and NDK 30.0.16248370. Its SHA-256 is `a705f083c087e09696ee89eecea0fe725274c3f42bb08e316a32cffc34e683d6`. The signed companion application is 0.2.12.

The tagged Linux build passed 327 Rust tests with four ignored, strict Clippy, formatting, nine offline installer tests, portable smoke, server trust, authentication and multi-relay tests. The Linux terminal fixture in `tests/auth-cli.py` exercised cancellation, failed discovery, path collisions, a shell command over TLS and a second setup without rewriting the file or credentials. An isolated Meter instance exercised Chinese device-code login, explicit fingerprint approval and an English rerun with the same authorization. The packaged CLI also passed three cancellation checks, including an IPv6 relay and an explicit config path. A separate default-English run first skipped shell access, then added a custom shell path and reused the same authorization on the third run. These checks used synthetic accounts.

## Release verification for v0.29.2

[Source `c563156`](https://github.com/LIghtJUNction/ssmcp/commit/c563156176c9fd4babcf518f35f317aa6a8ac860) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.29.2) · [Build 50709834255](https://github.com/LIghtJUNction/ssmcp/actions/runs/50709834255) · [Installers](https://github.com/LIghtJUNction/ssmcp/actions/runs/50710988125)

All six native builds and versioned installer verification jobs passed before promotion. The release controller compared all 23 published asset sizes and SHA-256 values with the assembled files. SHA-256 of SHA256SUMS: `aaefee2acab56f952ec569d1dff22872ca1d0fddbecca6d10c458f5372e2fb9d`. Android was built with kam 0.6.16 and NDK 30.0.16248370; the module SHA-256 is `9cf6c2af0d39fe1c0dbd3fb7ebb17836a507bc2e59791650989c5296a29236e5`. Both Android feeds and the previously signed app companion were verified.

The frozen Linux source passed 319 Rust tests (four ignored), nine offline installer tests, and a real TLS/MCP smoke test during both components' staged update, integrity failure, no-op and offline rollback. The existing stdio MCP service retained its process identity and call count. The initial v0.29.1 Linux updater also verified both components against the saved, checksum-verified official v0.29.0 archive: implicit downgrade rejected, explicit downgrade and offline restoration succeeded. Strict Clippy reports a pre-existing collapsible-if warning in src/config/native.rs; the ordinary Clippy run completed. The v0.29.1 online Windows installer gate failed on a verbatim drive path; its public release was marked as a pre-release, and the corrected v0.29.2 version reran all six build and published installer jobs. No production receiver, publisher, or rooted phone was restarted or updated in these checks.

## Release verification for v0.29.0

[Source `0fa830f`](https://github.com/LIghtJUNction/ssmcp/commit/0fa830fb9fe61a114d0f8208462bba2d0b00641b) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.29.0) · [Build 50663367366](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663367366) · [Installers 50664313248](https://github.com/LIghtJUNction/ssmcp/actions/runs/50664313248)

All six Linux, macOS and Windows native build and installer jobs passed, on x86-64 and ARM64. All 23 published files matched the local sizes and SHA-256 digests. The SHA-256 of [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.29.0/SHA256SUMS) is `c6a10caf7a0416f42a42053c7d6dc02630dcf96a2355dea821e7113f8d5661ef`. Both module feeds, both module ZIPs, the app APK and app feed were verified before promotion to latest.

The frozen Linux checkout passed 316 Rust tests with four specialized fixtures ignored by the default run. The Android TLS fixtures and separate user-namespace shell identity test passed independently. The [paired real Windows/Meter workflow](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663282362), [ordinary OAuth](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663282460), [native relay VM](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663282324), [terminal configuration](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663282396), and [atomic resource configuration](https://github.com/LIghtJUNction/ssmcp/actions/runs/50663282338) also passed from the exact release source.

Kam 0.6.16 and Android NDK 30.0.16248370 built the ARM64 module. Its ZIP SHA-256 is `1a664baebe2ae7606565cdb5797db6671065f9c08e71e578e32ba70455770b62`. The companion APK is the independently signed Android 0.2.11 release. This release verification did not update or test an installed rooted device.

## Release verification for v0.27.2

[Source `5f62c6e`](https://github.com/LIghtJUNction/ssmcp/commit/5f62c6e7e365cceba89f8727cbb5118e399748dd) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2) · [Build 49230749882](https://github.com/LIghtJUNction/ssmcp/actions/runs/49230749882) · [Installers 49232735158](https://github.com/LIghtJUNction/ssmcp/actions/runs/49232735158)

Linux, macOS and Windows passed all six native builds and all six versioned installer checks across x86-64 and ARM64. GitHub's sizes and SHA-256 digests matched all 23 files. The SHA-256 of [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2/SHA256SUMS) is `b5a931103330e1ba8c683ef1e6748688a7b8d0befaae32e48085de3c661b3453`. The [manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2/RELEASE-MANIFEST.json) records build inputs and artifact hashes.

Linux passed 293 Rust tests and three additional Android tests with TLS fixtures or a user namespace. The PowerShell cleanup fixture simulated a locked client and verified recovery on a subsequent install. The ARM64 module built with Kam 0.6.16 and Android NDK 30.0.16248370. The module ZIP has SHA-256 `d4bbf3d0a497cf9a650f14ac2a9cd01329fb986f8ffe05a4b69cdbdcd53acb9e`.

On PHK110 the packaged binary validated the existing configuration. Three staging cycles rejected a second update and a mismatched finish path, then released the correct slot. The run directory was empty afterwards. The installed publisher remained online with three connections during these checks.

## Release verification for v0.27.0

[Source `c0a560b`](https://github.com/LIghtJUNction/ssmcp/commit/c0a560b9a850b261e2dda0ce95f77659dbb841d9) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.0) · [Build 49167430846](https://github.com/LIghtJUNction/ssmcp/actions/runs/49167430846) · [Installers 49168298968](https://github.com/LIghtJUNction/ssmcp/actions/runs/49168298968)

All six Linux, macOS and Windows builds and versioned installer checks passed on x86-64 and ARM64. All 23 files matched the sizes and SHA-256 digests reported by GitHub. The [manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.0/RELEASE-MANIFEST.json) records each build. The SHA-256 of [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.0/SHA256SUMS) is `5498a5474a34db5cecc59f6855ab78d07f046d4e5992aeb7315d041a3692da72`.

Linux passed 291 Rust tests. Three Android tests passed separately with local TLS peers and a Linux user namespace. Both Linux builds exercised mail delivery over TLS, including account isolation, stateless identity, terminal output, pipelines and file tool errors. An isolated Meter fixture also verified delivery between two credentials for one account. An independent access regression suite passed 26 checks. The optional legacy Meter administration suite stopped at its obsolete welcome form before its mailbox checks.

The ARM64 module built with Kam 0.6.16 and NDK 30.0.16248370. A live Android upgrade verified the running executable digest and restored all three relay connections without a device reboot. The signed Android manager remains at 0.2.9. Both module feeds and the app feed matched the published files.

## Release verification for v0.26.0

[Source `789e99c`](https://github.com/LIghtJUNction/ssmcp/commit/789e99cf222d5c51bcde15523f80ce90dd34309b) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.26.0) · [Build 49137030946](https://github.com/LIghtJUNction/ssmcp/actions/runs/49137030946) · [Installers 49138074547](https://github.com/LIghtJUNction/ssmcp/actions/runs/49138074547)

Linux, macOS and Windows passed the native build and published installer checks on both x86-64 and ARM64. All 23 uploaded files matched the local SHA-256 digests. The [manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/RELEASE-MANIFEST.json) records the native and Android build identities. The SHA-256 of [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.26.0/SHA256SUMS) is `caa2279bb88ac1eb3c32180ecb9212ef0c2080068a34909c2aef32c95545264f`.

Kam 0.6.16 and Android NDK 30.0.16248370 built the ARM64 module. On PHK110, we exercised the release CLI and ripgrep in temporary directories against the installed Bash environment. All 62 checks passed without replacing the running publisher. The interactive approval cases used non-interactive requests to check when user confirmation would be needed. The [Android 0.2.9 release](https://github.com/LIghtJUNction/ssmcp/releases/tag/android-v0.2.9) and companion ZIP contain the same signed manager APK. Both module update feeds and the app feed matched the released files after promotion.

## Release verification for v0.21.1

[Source `78036e2`](https://github.com/LIghtJUNction/ssmcp/commit/78036e2fa76b3c559bd90b06690d29c49188be50) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.21.1) · [Build 48699619216](https://github.com/LIghtJUNction/ssmcp/actions/runs/48699619216) · [Installers 48701739607](https://github.com/LIghtJUNction/ssmcp/actions/runs/48701739607)

Linux, macOS and Windows passed both the native build and the published installer checks on x86-64 and ARM64. On Linux x86-64, 233 Rust tests passed. The two tests that require local TLS peers passed separately in `tests/magisk-trust.py`. The HTTPS fixture checked legacy sessions and stateless requests for root listings, device selection and subsequent structured browsing.

The packaged Linux binaries passed the isolated resource, workload authorization and sharing suites against Meter. The terminal checks cover both MCP protocol modes and a structured directory listing following a text request. The Android ARM64 module was built with Kam 0.6.16 and NDK 30.0.16248370. The optional bundle includes the signed Android manager 0.2.1.

All release files were checked against their GitHub SHA-256 digests. The [manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.21.1/RELEASE-MANIFEST.json) records the frozen source and platform build identities. [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.21.1/SHA256SUMS) covers all other assets.

| Published file | SHA-256 |
| --- | --- |
| `RELEASE-MANIFEST.json` | `5620aca8e7561489010fe973460cdc43a48530cda4677ed0d97a00bf3054c585` |
| `SHA256SUMS` | `941f6cc77e4cfeef342aa95b11ac3948dc39c32416b202a0bf74597e27c49077` |
| `install.ps1` | `afc47448e6326256b8d5d661dd8ead9ddf2b8134efd404d295fe1544112062b4` |
| `install.sh` | `bb77e0a84dd6c6556f972c4afefa25ebd7c2e850011c8d9e46af5b83420522b6` |
| `ssmcp` | `172667fc086f6a2c0e513655db08f9e9fa3bf50958c9b3464b54e01c65d618ec` |
| `ssmcp-0.21.1-aur-recipes.tar.gz` | `29e35829087849374b866b128af05448c1b10c927e90ceaf4a47a2138263aa94` |
| `ssmcp-0.21.1-source.tar.gz` | `40b723416c5b9e44ac7d0a9590fcfbe3d4c9e559c92b0a05d9ff385bc85ea472` |
| `ssmcp-aarch64-apple-darwin.tar.gz` | `47023a3eef408685a5b894382bb32234b818d2d854a240c7f995d34fe6f52b22` |
| `ssmcp-aarch64-pc-windows-msvc.zip` | `def3d07d1944bcb27e232811adc2f077d8bed6958c886cabd32f2fc7f7a8bb33` |
| `ssmcp-aarch64-unknown-linux-gnu.tar.gz` | `a5dad61632e008c72d5136dde31cf7a2b7b9f23049a7527fe271d1463a844e18` |
| `ssmcp-android-update.json` | `36cb835fe14bbe11d1cc893749a3b41019fc2a27412f8c1feee1597af725f2b2` |
| `ssmcp-android.apk` | `17978b0cf47e2b979e12386fc68e92a8d872361c5362bc4d459c8c682d3cecde` |
| `ssmcp-bin-0.21.1-1-x86_64.pkg.tar.zst` | `37c9678d8ee50e32cc88b75c5807f6c078402d7bca302c551da7826d04456a3d` |
| `ssmcp-magisk-arm64-with-app.zip` | `8fa1fd17cd4cceb5b447b3c163f38e2d0981ade443864635598daf3e275f9bd3` |
| `ssmcp-magisk-arm64.zip` | `ecf248321da08028858ef89c87df4a5e1d761be95f0153f28cafc90151819826` |
| `ssmcp-magisk-changelog.md` | `8255b2d120511200279ff43dddf7ea5be4eaa80783b8cdf6d96d194c343f2f68` |
| `ssmcp-magisk-update.json` | `2496423c849ae24959f8f016aedaa3851519f5403c2cd4cd390ec546ec4cec8f` |
| `ssmcp-magisk-with-app-update.json` | `5d152f548575c1ce37e2ef5707c151cbd5d2afebdcf48f842a95020d037ce43c` |
| `ssmcp-x86_64-apple-darwin.tar.gz` | `89c8be276e9b269476ea425f7bc36f0a7e3d82013041ff655f98396d58a1f747` |
| `ssmcp-x86_64-pc-windows-msvc.zip` | `16ea41117d12ead9c894436fbae4628f4492ca7dc20cc67388660a0b8ed204d4` |
| `ssmcp-x86_64-unknown-linux-gnu.tar.gz` | `a7494e9fed5375105e7e977cef4630ed9bda45f25ccf8d68caff752f7e64bfd2` |
| `ssmcpd` | `d2b50058f7a11b19db96b61d71dcecc98596c0fd7a4334ef10a2d577db1f3c50` |

## Release verification for v0.21.0

[Source `283c4f7`](https://github.com/LIghtJUNction/ssmcp/commit/283c4f7cb5ff40edec28c4841e1a0e481b4f7b01) · [Release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.21.0) · [Build 48678926447](https://github.com/LIghtJUNction/ssmcp/actions/runs/48678926447) · [Installers 48680486373](https://github.com/LIghtJUNction/ssmcp/actions/runs/48680486373)

Linux, macOS and Windows each passed native builds and installation from the versioned release on x86-64 and ARM64. The installer jobs ran before promotion to latest.

| Native runners | Rust tests passed per runner | Ignored per runner |
| --- | ---: | ---: |
| Linux | 226 | 2 |
| macOS | 179 | 0 |
| Windows | 170 | 0 |

The two Linux tests that need local TLS peers passed separately in `tests/magisk-trust.py`. The ARM64 Magisk package was built using Kam 0.6.16 and NDK 30.0.16248370 from the tagged source archive. All 1,150 tracked files were compared with their Git blobs before and after the build. No rooted-device installation was performed.

The isolated end-to-end suites passed with the packaged Linux x86-64 binaries and Meter. They covered 24 resource-access checks including approvals, demo invitations, team roles and revocation, 16 workload authorization checks and six public or cross-relay sharing checks.

The [manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.21.0/RELEASE-MANIFEST.json) ties native packages to the build run. All 18 release assets were checked against GitHub's SHA-256 digests. [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.21.0/SHA256SUMS) covers the 17 other files, including the manifest. The hashes below refer to published files. GitHub Actions wraps them in separate archives for transport.

| Published file | SHA-256 |
| --- | --- |
| `install.ps1` | `afc47448e6326256b8d5d661dd8ead9ddf2b8134efd404d295fe1544112062b4` |
| `install.sh` | `bb77e0a84dd6c6556f972c4afefa25ebd7c2e850011c8d9e46af5b83420522b6` |
| `RELEASE-MANIFEST.json` | `b150039133102e590ce65e61d22f1f2550fa8dd191ee634705a44a1c3cdc7888` |
| `SHA256SUMS` | `44233718d499cad986a682507dc28ddd7717bc67bd49e60a23f945879c5c5c5c` |
| `ssmcp` | `551d9896a233013ea3eb185b9410678a4320f1b5244c1697406a066b0454d344` |
| `ssmcp-0.21.0-aur-recipes.tar.gz` | `a2c043cf58a388221a0375120f39b63792cdebc4334e5e1024b99bda444e6ee2` |
| `ssmcp-0.21.0-source.tar.gz` | `b98c739a7ef9a8a17af3340295277b3774bcab7c362f66c3ac36b900579ffaa1` |
| `ssmcp-aarch64-apple-darwin.tar.gz` | `2d31eb66ced666b707a5dc2dbe5c3d2128453d639701b762d00a56dc85af12f8` |
| `ssmcp-aarch64-pc-windows-msvc.zip` | `36ce6de0b8f808948dc253dd0a43e67c0e18d4dc061d4629c11134d1013ec63d` |
| `ssmcp-aarch64-unknown-linux-gnu.tar.gz` | `67b5bd1ecdd1eac6bbf9fd4d66d4f4599a99dd10e2cfd52b90e46d247de618b2` |
| `ssmcp-bin-0.21.0-1-x86_64.pkg.tar.zst` | `d09ff3685e69c94605aed50ee02eacb54b04263a9bb47c13011b04cd7279751b` |
| `ssmcpd` | `92ffdbce12eba4b3948c8630acd42729a463ff7fe6d8cbb5ecd706efa84fb223` |
| `ssmcp-magisk-arm64.zip` | `7e7d888cf7c983914a7a109b7708207d684dd6c902e66613f962b1693f28b008` |
| `ssmcp-magisk-changelog.md` | `5ba46cb4158f3d325ed6b568d4b66403421ad0212c63fa64e778f6b141c96fbe` |
| `ssmcp-magisk-update.json` | `ccd6d58b3a3fa8d0f9afeca5f1657e374a069f24e74beabddbeb4adef80277a7` |
| `ssmcp-x86_64-apple-darwin.tar.gz` | `df0e937deacb91635d1dc53603103ab6b3aeef45c5987635619990201944b3b7` |
| `ssmcp-x86_64-pc-windows-msvc.zip` | `3f6847b079bb3277ec5a8cad8c2998a65acd8a427359f3e3e9f98e0f960723c5` |
| `ssmcp-x86_64-unknown-linux-gnu.tar.gz` | `7ca520cbfc444d439ef2a26eccb71e16f5029e6b058a3f5befa4e073fdfd3478` |

## Release verification: v0.13.4 — 2026-12-08 (Asia/Taipei)

Frozen release source: [`9897483bb7725af8980fb35844622f3737948829`](https://github.com/LIghtJUNction/ssmcp/commit/9897483bb7725af8980fb35844622f3737948829), tag `v0.13.4`. Release binaries, the Android module and the source archive use this commit. The later AUR recipe and evidence update on `main` leaves the tag and the source identity in the published manifest unchanged.

Primary records: [v0.13.4 release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.13.4), [RELEASE-MANIFEST.json](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.13.4/RELEASE-MANIFEST.json), [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.13.4/SHA256SUMS), and the [versioned release API](https://api.github.com/repos/LIghtJUNction/ssmcp/releases/tags/v0.13.4).

### Native builds and published installers

[Build run 47895520118](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118) and [installer run 47898918205](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205) both completed all six native jobs successfully. The build was dispatched on `main` at the frozen commit and checked out the input tag `v0.13.4`; the installer run was dispatched on that tag. Both runs report the full frozen SHA above.

| Target | Native build and Rust tests | Fixed-version installer |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896909713); 107 passed, 0 failed, 1 ignored | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885608) |
| `aarch64-unknown-linux-gnu` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896909765); 107 passed, 0 failed, 1 ignored | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885651) |
| `x86_64-apple-darwin` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896909688); 82 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885601) |
| `aarch64-apple-darwin` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896909291); 82 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885652) |
| `x86_64-pc-windows-msvc` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896909750); 79 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885599) |
| `aarch64-pc-windows-msvc` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47895520118/job/146896910041); 79 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47898918205/job/146908885356) |

The native jobs built both executables, ran the portable protocol fixture against the new binaries, and packaged the matching architecture. Both Linux jobs also passed the HTTPS and background multi-target fixtures. The portable and HTTPS fixtures include the new paged-read and append operations.

The single ignored Rust test in each Linux batch requires the controlled TLS peers provided by `tests/magisk-trust.py`; these CI workflows did not execute it. It is separate from the Python `tests/background-multi.py` fixture, which passed in both Linux release jobs.

The complete stable release was first published with `latest=false`. The six installer jobs then downloaded their versioned packages, verified their checksums, installed into paths containing a space and checked the installed client version. Windows used `-NoModifyPath`. After those jobs passed, v0.13.4 was promoted to `latest`.

### Published assets and packaging

The stable release has **18 assets**. Each published asset's GitHub-reported SHA-256 digest and size matched the locally finalized file, including the manifest and checksum file. `verify-published` passed for the exact frozen tag and SHA, and the GitHub latest API subsequently identified stable release `472774487` as `v0.13.4`.

The Android module was cross-built from the same frozen source using **Kam 0.6.16**, **NDK 30.0.16248370** and **Rust 1.100.0**. Its manifest records the actual packager and compiler identity, NDK properties hash, dependency lock hash, module digest and embedded client digest. The Arch binary package was built as `ssmcp-bin 0.13.4-1` and passed final asset verification.

| Artifact | SHA-256 |
| --- | --- |
| Android module `ssmcp-magisk-arm64.zip` | `b29b432a33927182490fcd58e4715fef68074234d45c5feab45cc331db3b8e6c` |
| Android `bin/ssmcp` inside the module | `9671d6f22b7ce468252a12a6797b205b23850b03923c122bb793782d173e7628` |
| Arch `ssmcp-bin-0.13.4-1-x86_64.pkg.tar.zst` | `0c609880e955bb8025495e167260b027e406a995a47fcaac3b53a04ff3c315e5` |
| Frozen source archive | `c2f26f73dacbe15261bf017d325f7088765ed5dce192674587012f20d03e07cb` |

The AUR `PKGBUILD` and `.SRCINFO` files now match the recipes generated from these final assets. As in the preceding release, the source archive excludes `packaging/aur` and `packaging/aur-bin`, so updating their checksums on `main` does not create a self-referential archive digest.

Rooted-phone installation, boot, screen-off behavior and network switching were not validated for this module. The Meter-dependent resource-access end-to-end fixture was updated with append coverage but was not part of these release runs.

## Release verification: v0.13.3 — 2026-12-08 (Asia/Taipei)

Frozen release source: [`983239250ee89a878bb7764f8123df72f5041bd9`](https://github.com/LIghtJUNction/ssmcp/commit/983239250ee89a878bb7764f8123df72f5041bd9), tag `v0.13.3`. Release binaries and the source archive use this commit. Later `main` commits that add generated AUR recipes or this verification record are metadata updates; they do not change the source identity recorded in the release manifest or move the tag.

Primary publication records: [v0.13.3 release](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.13.3), [RELEASE-MANIFEST.json](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.13.3/RELEASE-MANIFEST.json), and [SHA256SUMS](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.13.3/SHA256SUMS). The stable release contains all 18 expected assets. Each published asset's GitHub-reported SHA-256 and size matched the locally finalized file. The public manifest, checksum file and Android update feed were also downloaded and checked. The Arch binary package was built with `makepkg` as v0.13.3-1 and its complete payload was compared with the release inputs.

### Native source builds

[Build run 47875168709](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709) completed all six native jobs successfully at 01:19:21 on 2026-12-08 (Asia/Taipei; 2026-12-07 17:19:21 UTC). Its `head_branch` is `v0.13.3` and its full source SHA is the frozen commit above.

| Target | Native build and Rust tests | Fixed-version installer |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824799327); 98 passed, 1 ignored | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838313220) |
| `aarch64-unknown-linux-gnu` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824799217); 98 passed, 1 ignored | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838313078) |
| `x86_64-apple-darwin` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824798795); 73 passed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838313350) |
| `aarch64-apple-darwin` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824799302); 73 passed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838313304) |
| `x86_64-pc-windows-msvc` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824799517); 71 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838312773) |
| `aarch64-pc-windows-msvc` | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47875168709/job/146824799116); 71 passed, 0 failed | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731/job/146838312939) |

The native jobs ran the Rust tests, built both executables, exercised the portable protocol fixture and packaged the matching architecture. The Linux jobs also ran the HTTPS and background multi-target fixtures. Both Windows jobs passed the read-only directory test that had blocked v0.13.2, including cleanup after releasing the directory handles.

The one ignored test in each Linux Rust batch requires controlled TLS peers. The Android fixture ran that test separately in two controlled scenarios during local acceptance.

### Published installer verification

[Installer run 47878995731](https://github.com/LIghtJUNction/ssmcp/actions/runs/47878995731) passed all six native jobs using `release_tag=v0.13.3` and `source_sha=983239250ee89a878bb7764f8123df72f5041bd9`. The complete release was published with `latest=false` before this run. Each job downloaded its matching versioned client package, verified the release checksum, installed into an isolated path containing a space, and checked `ssmcp --version`. The Windows jobs used `-NoModifyPath`. These outcomes verify the published packages separately from the source-build results above.

After all six installer jobs passed, v0.13.3 was promoted to `latest`. At 01:31:31 on 2026-12-08 (Asia/Taipei), the GitHub latest API returned stable release `472652858` with all 18 assets. The default [release manifest](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/RELEASE-MANIFEST.json) and [Android update feed](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-magisk-update.json) matched the locally finalized files byte for byte; they identify the frozen source SHA above and Android version code `1303`, respectively.

### Android ARM64 artifact

The module was cross-built locally from the same frozen SHA using Kam 0.6.12, NDK 30.0.16248370 and Rust 1.100.0, then checked against that source. The release manifest records the compiler output, Kam binary hash, NDK `source.properties` hash and dependency-lock identity.

| Artifact | SHA-256 |
| --- | --- |
| `ssmcp-magisk-arm64.zip` | `ee8945215bcd4e0a967e106908f4c939a469228687794cde997576b7c179ffed` |
| Android `bin/ssmcp` inside the module | `30aa319d4811cfce2e125700c6971c5cb4ba288a25a7eeaa522670791bc9db19` |

These identify the Android ZIP and its embedded client. The publication manifest and checksum file are the primary records for the full asset set.

Android host fixtures cover startup, upgrade preservation, menu recovery, trust and controlled TLS behavior. Rooted-device installation, boot, screen-off behavior and network switching remain unvalidated.

## Verified run: 2026-12-06

Source: [`bf77f70d1e0babd28736bd40d9c373e76e1aa08c`](https://github.com/LIghtJUNction/ssmcp/commit/bf77f70d1e0babd28736bd40d9c373e76e1aa08c).
[Run 47567325962](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962) completed successfully at 04:52:57 on 2026-12-06 (Asia/Taipei; 2026-12-05 20:52:57 UTC).

| Target | Native runner | Result |
| --- | --- | --- |
| x86_64-unknown-linux-gnu | Ubuntu 22.04 | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943918) |
| aarch64-unknown-linux-gnu | Ubuntu 22.04 ARM | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943759) |
| x86_64-apple-darwin | macOS 15 Intel | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943933) |
| aarch64-apple-darwin | macOS 15 Apple Silicon | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943812) |
| x86_64-pc-windows-msvc | Windows Server 2025 | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943844) |
| aarch64-pc-windows-msvc | Windows 11 ARM | [Passed](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/job/145821943578) |

These runner versions describe the validation environment. They are not a claim about the oldest supported operating system.

Every job passed `cargo test --locked`, `cargo build --locked --release --bins`, the portable protocol suite against `target/release`, the matching published-client installer in a path containing spaces, executable version checks, packaging, and artifact upload. The Linux jobs also passed the full HTTPS suite. Windows installer checks used Windows PowerShell and `-NoModifyPath`.

Local Linux validation also passed `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, 15 Rust tests, and both Python suites against the freshly built Cargo output. The two OAuth regression tests verify that a complete response survives a connection-shutdown error and that a truncated response is still rejected.

The installer checks downloaded [published release v0.12.17](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.12.17). The source artifacts below contain the later fixes from `bf77f70` while retaining Cargo version `0.12.17`. The source commit and hashes identify these builds; this workflow did not publish a new release.

### Build artifacts

These SHA-256 values identify the **outer GitHub Actions artifact ZIPs**, as reported by GitHub. Each contains the platform's packaged ZIP or tar.gz. The external links preserve the build identity without storing generated binaries in Git.

| Artifact | SHA-256 of Actions artifact ZIP |
| --- | --- |
| [x86_64-unknown-linux-gnu](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15952079745) | `0473f12a223e67454439e245eaee31818667198e0ada2c9b48c2291f6f5fffd6` |
| [aarch64-unknown-linux-gnu](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15951934851) | `6ca603b50f010b5109f6e52150885ff07985407a62821bd4da30a466ccbc3f37` |
| [x86_64-apple-darwin](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15953281226) | `0a14bb54fa0c0640310148751e5dae20f3a8f438765840d375e838cfa7b6226e` |
| [aarch64-apple-darwin](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15952272612) | `59a0f1ea1314e5917ee78bf69becb5ebb86955937861c6c0b035dccf9abbbe0a` |
| [x86_64-pc-windows-msvc](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15952886639) | `720671e642254702e328c04b61708411265ea7a0db6c3b8c4b990e7ce3b54d50` |
| [aarch64-pc-windows-msvc](https://github.com/LIghtJUNction/ssmcp/actions/runs/47567325962/artifacts/15952582164) | `17025690b3813b6a32e564c3162eefc6952ee5e4b3299d46964156c596e656e4` |

The Windows ARM64 artifact was additionally inspected without executing it: both executables have PE Machine `0xAA64` and PE32+ magic `0x20B`. Its downloaded outer ZIP matched the artifact digest above.

| Windows ARM64 executable | SHA-256 |
| --- | --- |
| `ssmcp.exe` | `7297dc3c5a432b724df3b84d95ff0f654f63297d0b45210dcf8726d31a56fcea` |
| `ssmcpd.exe` | `1f951a03111284c77974a29c95d6dc495d59a7b6d357fe3f88e1b78be79b4893` |

## Native protocol checks

[portable-smoke.py](../tests/portable-smoke.py) starts the real publisher and receiver with a temporary TLS certificate and account credentials on loopback. It uses Python's standard library and OpenSSL for the test certificate; the shipped executables do not require a Python or OpenSSL installation.

| Area | What the check exercises |
| --- | --- |
| Executables | Both versions match Cargo.toml; both help commands exit successfully |
| Configuration | Default home directory, explicit `-F`, saved credentials, and `ssmcp.env` |
| Tutorial | The exact [quickstart configuration](../examples/quickstart.toml), file readback, directory contents, empty Meta directory, and read-only enforcement |
| MCP transports | HTTP and stdio initialization, tool discovery, and real tool calls |
| CLI2MCP | Argument arrays including spaces, Unicode, shell punctuation and an empty argument; stdout, stderr and nonzero exit status |
| Local resources | File read/create/edit/write, Unicode filenames, home paths, skills and skill collections |
| Sessions | A fresh MCP client resumes the existing context and stdio process |
| Reload | Saving the publisher TOML preserves the unchanged active stdio process and context |

On Windows the fixture removes `HOME` and supplies `USERPROFILE`. This catches the local-resource path regression that native PowerShell users encountered. Its temporary home and configuration paths contain spaces. The test checks running child processes through their handles and avoids Unix-only symlink and signal assumptions.

The full [HTTPS suite](../tests/https-tunnel.py) also runs on Linux. It covers account isolation, imports, incremental streaming, mount replacement, session cleanup, and initialization before a publisher is online.

## Run from a source checkout

Python 3 and OpenSSL must be on `PATH`. On Windows, run from a shell that can find OpenSSL, such as Git Bash, or add its installation directory to `PATH`.

```sh
cargo test --locked
cargo build --locked --bins --target-dir target
python3 tests/portable-smoke.py --bin-dir target/debug
```

In Windows PowerShell, use `python` instead of `python3`. Specifying `--target-dir target` avoids accidentally testing old binaries when a global Cargo configuration selects another output directory. The smoke test rejects a binary whose version differs from Cargo.toml.

On Linux, `make test` builds into its selected Cargo target directory and runs the Rust and Python suites listed in the Makefile.

## Installer checks

Run `mode=verify-installers` after the complete release for `release_tag` is published with `latest=false`. Each native job downloads the matching client from that explicit version, verifies the release checksum, installs into an isolated directory whose name contains a space, and checks `ssmcp --version` against the requested version. Windows uses `-NoModifyPath` so the job does not modify user PATH. Downloads and checksum verification occur on the hosted runner.

Source-build and installer outcomes are separate records tied to the same tag and SHA. The `build` mode tests the newly compiled programs; `verify-installers` checks the published client packages. All six installer jobs must pass before promotion to `latest`. Neither workflow mode publishes or promotes the release.

## Interactive checks

The protocol fixture signs its own short-lived credentials for its local receiver. Real browser OAuth, remote-provider behavior, and background-job login/logout lifecycles are covered by the manual steps in the setup guides. Native loopback results do not assert completion of those external interactions.

Android host verification covers the module's startup, upgrade preservation, menu, trust and controlled TLS fixtures. Those results apply to the source revisions recorded with each run. During preparation for v0.13.2, ADB reported no attached device. Installation, boot, screen-off behavior and network switching on a rooted Android device remain unvalidated; native platform builds and host fixtures do not establish those results.
