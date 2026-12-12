# SSMCP for KernelSU and Magisk

Choose one ZIP for your arm64 phone. Both use the module ID `ssmcp` and keep the first-run guide at `/data/adb/ssmcp/FIRST-RUN.txt`.

| ZIP | Android | What happens when you flash it |
| --- | --- | --- |
| `ssmcp-magisk-arm64.zip` (default) | 8+ | Installs the core only. No APK is included. |
| `ssmcp-magisk-arm64-with-app.zip` | 9+ | Also installs the [SSMCP app](../../apps/ssmcp-android/README.md) for the device owner. No network is needed. |

The companion ZIP asks Android to install the APK while flashing. If Android is offline in recovery, installation waits for the next boot. An equal or newer app stays in place. Android rejects incompatible signatures. The installer never uninstalls an app to resolve a conflict. A failed app install leaves the core usable.

Each variant has its own module update feed. Flash the other ZIP to switch. Switching to the core or removing the module leaves the app and its data on the phone. Remove the app separately in Android Settings. The app runs without root and can update itself independently.

## Install or check the Android app

Open **Action → Install or check app** in Magisk or KernelSU. The interactive terminal menu offers the same action as option 7. Opening the menu does not check for updates.

- If `app.ssmcp.relay` is installed for the device owner, the button reads the [published release metadata](../../apps/ssmcp-android/update.json) and compares Android version codes. It skips the APK even when an update is available. To install an update, open **App updates** in SSMCP.
- If the app is missing, the button downloads the listed GitHub release, verifies its size and SHA-256, then asks Android to install it for user 0. The action checks the installed version before reporting success. It never replaces an existing app or stores an APK on disk.
- If Android cannot confirm the package state or the release check fails, retry after the problem is resolved. The publisher keeps running.

## Configure the publisher

1. Open **Action → Edit configuration**. Uncomment `[background]` and set `target` to your connection name and receiver in `name@host` form, or use a `targets` list for several receivers. Save the configuration.
2. Select **Start service**. For each new server, the menu shows its exact host, port, and TLS public-key fingerprint. Verify that fingerprint with the server operator, then select **Trust and continue** and confirm the displayed identity. If discovery names a separate relay, review its identity separately. For each relay marked **Sign in**, check the device code and tap the sign-in link on the same row. The relay opens in a separate tab. Confirm the matching code and device, then return to Action. If the page asks you to enter a code, use **Copy code** in that row. A relay that only supports browser sign-in shows a link without a code.
3. Check the online count. Signed-in receivers can connect while another relay awaits approval. The publisher also starts at boot unless paused from the menu.

The bundled config mounts Android's `/system/bin/sh` at `/bin/sh` with mode `0755`. From the account's root shell, run `exec /_hosts/my-phone/bin/sh {"args":["-c","id"]}`, replacing `my-phone` with the device name. This program runs with the module user's root privileges.

An upgrade converts the old path prefixes and empty-directory syntax in `config.toml` and its fragments, validates the combined configuration, and atomically replaces each changed file. Environment and startup commands are preserved. Legacy `read_only` settings and native resource declarations need explicit migration before installation; the upgrader leaves all configuration files unchanged when it detects one. A directory's mode controls that directory and does not make its existing child files read-only.

### Device name and multiple receivers

The module derives the initial device name from Android's model properties, converts it to a path-safe name, and saves it as a top-level `publisher_name`. It never publishes the phone under the placeholder `default`. Set `publisher_name = "my-phone"` before `[background]` to choose your own name; upgrades and reconnects keep that value. Give two phones of the same model different names when publishing to the same account.

```toml
publisher_name = "my-phone"

[background]
targets = ["alice@first.example", "alice@second.example", "alice@third.example"]
```

Use either `target` or `targets`, then restart after changing the target list. Each receiver has separate trust, authorization, mounts and retries. The Action menu remains available when the configuration needs repair. The module status shows each receiver and a partial-connection state when only some are online.

Use independent relay hosts so another route remains available if one host fails. Open an online relay to continue working. Existing requests stay on the original route.

**Retry** starts a new sign-in attempt for one failed relay. **New code** replaces the pending login for just that relay. Reopening Action shows the current tunnel status. Tap **Check sign-in** to resume setup for any remaining relays. Saving changes cancels pending logins and server confirmations. Stop and start the service to apply a changed relay list.

### Configuration fragments

The module creates `/data/adb/ssmcp/config.d/` with mode `0700` and preserves its existing files during upgrades. Put each module in a regular `*.toml` file such as `10-tools.toml`. Files load after `config.toml` in filename order. Hidden files, subdirectories, symbolic links, and disabled suffixes are ignored. Relative paths resolve from `/data/adb/ssmcp`.

```toml
# /data/adb/ssmcp/config.d/20-files.toml
[mounts]
"/phone-files" = { source = "/sdcard/Documents", mode = "0755" }
```

Define each setting once. A duplicate key reports both source files. Rename a fragment to `.toml.disabled` to disable it. Mount changes reload after two matching 500 ms observations; invalid fragments leave the last valid mounts active. Restart after changing connection settings or `publisher_name`.

**Edit configuration** continues to edit the main file. Saving validates it together with the fragments and leaves fragment contents untouched. Connection discovery and device naming also use the combined configuration. Changing a fragment invalidates a pending server identity confirmation, just as editing the main file does.

Check the saved configuration from a root terminal:

```sh
/data/adb/modules/ssmcp/bin/ssmcp -F /data/adb/ssmcp/config.toml --check-config
```

This checks structure and lists source files without starting resources or signing in. See [modular configuration](../../docs/configuration.d.md) for the complete rules.

## Server identity

The Action menu uses normal TLS certificate and hostname verification before displaying a public-key fingerprint. An unknown identity stops that connection before any HTTP request or credential is sent. Confirmation applies only to the displayed identity and the saved configuration used to observe it. Saving the configuration, starting a new attempt, cancelling, or expiry of the menu invalidates that pending decision. Confirmation saves the exact identity and starts a new connection, which verifies TLS and the stored fingerprint again.

Boot startup and reconnects never wait for a human or trust an unknown key. If a module upgrade introduces the trust requirement, open **Action → Start service** and review the identity; saved OAuth credentials do not silently establish trust. Normal module upgrades preserve approved identities. A changed key remains blocked and displays both fingerprints; the menu cannot overwrite an existing identity.

The menu and supervisor share `/data/adb/ssmcp/.local/state/ssmcp/known_servers.json`, stored with mode `0600`. For a server rotation that you have verified, use a root terminal to remove only the exact old identity, then reopen the Action menu to review the new one:

```sh
XDG_STATE_HOME=/data/adb/ssmcp/.local/state \
  /data/adb/modules/ssmcp/bin/ssmcp trust remove HOST:PORT 'SHA256:EXACT_OLD_FINGERPRINT'
```

Replace both placeholders with the existing record you verified. The same environment prefix works with `trust list` and explicit `trust add HOST:PORT 'SHA256:VERIFIED_FINGERPRINT'`; there is no accept-any option. The browser menu is bound to a random loopback port. Every trust action requires its private bearer token and exact Host; requests declaring another Origin are rejected.

## Action menu

The menu recovers automatically after a temporary connection failure and preserves unsaved configuration text. **Refresh** stays available during startup and recovery. If its private authorization has expired, reopen Action. Starting an unconfigured module shows the configuration step before launching a service.

Action opens a local browser menu with the GitHub guide, service controls, and **重新初始化** (Reinitialize). Run `action.sh` in an interactive root terminal for the same choices without a browser. The module description shows the connected receiver when its tunnel is online, the connecting state while it retries, and a red ❌ when stopped.

The action menu supports English and Simplified Chinese. The browser follows its preferred language and has a language selector. The terminal menu and setup guide follow Android's language. Set `SSMCP_LANG=en` or `SSMCP_LANG=zh-CN` to override the language when running `action.sh` from a terminal.

Reinitializing stops the publisher and clears the contents of `/data/adb/ssmcp`, including custom configuration, trusted server identities, saved OAuth sign-in, and logs. It restores `config.toml`, `start.sh`, `ssmcp.env`, and `FIRST-RUN.txt` from the installed module and creates an empty `config.d` directory. The service stays stopped until you configure it, select **Start service**, review server identities, and authorize the connection again.

The service log is `/data/adb/ssmcp/service.log`. The current file and two rotated copies are each capped at 256 KiB. Use `service.log.1` for the most recent previous portion. The local Action menu shows recent logs and refreshes them while the menu is open.

## Network recovery and upgrades

The background publisher retries both initial connection failures and interruptions after startup, including temporary DNS failures, receiver restarts and phone network changes. Repeated failures increase the delay from 2 to 4, 8, 16, and at most 30 seconds per idle connection. The module shows **Connecting** when all receivers are unavailable, **Partially connected** when some are online, and **Connected** when every configured receiver has a tunnel. Keep the saved configuration, authorization, and trusted server identities in place; ordinary network interruptions do not require reinitialization.

Receivers with HTTP connection reuse keep completed requests on existing WSS channels, reducing repeated TLS handshakes. Each device has a bounded connection pool; a disconnected TCP connection still needs to be replaced. A complete request can finish its sending direction while continuing to receive the response. A fully interrupted request fails and is not replayed automatically, because the remote action may already have run. Check the result before manually repeating an action with side effects.

Install the new ZIP for your chosen variant over the existing module to preserve configuration and sign-in. Reboot after installation to activate the new module files, then open Action to check its status. Use **Reinitialize** only when you intend to erase the module's configuration, sign-in, trust records, and logs.

Version 0.12.20 adds the update feed used by Magisk and KernelSU. Install this ZIP once to enable future update checks in the module manager. The feed points to the exact release ZIP and changelog for each version.

## Build

Use [Kam](https://github.com/MemDeco-WG/Kam), set `ANDROID_NDK_HOME` to the installed NDK, and install Rust's `aarch64-linux-android` target. Run `kam build packaging/magisk` from the SSMCP repository. The hook uses the NDK's Android API 26 compiler and produces `packaging/magisk/dist/ssmcp-magisk-arm64.zip`; `CARGO_TARGET_DIR` can point to an existing shared Cargo cache. The module version and version code must match `Cargo.toml`.

To also build the companion ZIP, sign the Android app with the same key used for your previous APK. Run these commands from the repository root after the Kam build with Android SDK 36 configured.

```sh
apps/ssmcp-android/build.sh
python3 scripts/release-artifacts.py bundle-android \
  --core packaging/magisk/dist/ssmcp-magisk-arm64.zip \
  --apk apps/ssmcp-android/build/ssmcp-android.apk \
  --out packaging/magisk/dist
```

For a full release, pass `--apk apps/ssmcp-android/build/ssmcp-android.apk` to `scripts/release-artifacts.py assemble` before finalizing. Include the companion assets on every subsequent stable release so both update channels remain available. The original ZIP remains the default and its feed is unchanged. Assembly verifies the APK signature, package and version, then includes the standalone APK, companion ZIP, `ssmcp-android-update.json` and `ssmcp-magisk-with-app-update.json` in the release checksums. Increase the app version code whenever its APK changes.

On a Linux development host, `make test-magisk` checks installation and upgrade preservation, the shipped menu handlers, authenticated approval routes, and real TLS connections to controlled discovery and relay endpoints. It requires Python 3.11+, Node.js, OpenSSL, and Cargo. These host checks do not replace installing the Android archive and testing Action, authorization, boot, and reconnect behavior on a rooted device.

## 设备码登录

在「操作」菜单中，每个待登录的中继会单独显示设备码、有效时间和登录链接。点该行的登录链接，核对设备名和短码后确认。如果网页要求手动输入，请回到原标签页点「复制设备码」。只支持网页登录的中继会直接显示入口。

点「换一个码」或「重试」只影响当前中继。重新打开菜单后，可点「检查登录」继续配置离线的中继。保存配置会取消待确认的授权和服务器指纹。修改中继列表后，请停止并重新启动服务。参见[设备码登录](../../docs/device-login.md)。
