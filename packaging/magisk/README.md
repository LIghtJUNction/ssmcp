# SSMCP for KernelSU and Magisk

Choose one ZIP for your arm64 phone. Both use the module ID `ssmcp` and keep the first-run guide at `/data/adb/ssmcp/FIRST-RUN.txt`.

| ZIP | Android | What happens when you flash it |
| --- | --- | --- |
| `ssmcp-magisk-arm64.zip` (default) | 8+ | Installs the core only. No APK is included. |
| `ssmcp-magisk-arm64-with-app.zip` | 9+ | Also installs the [SSMCP app](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) for the device owner. No network is needed. |

The companion ZIP asks Android to install the APK while flashing. If Android is offline in recovery, installation waits for the next boot. An equal or newer app stays in place. Android rejects incompatible signatures. The installer never uninstalls an app to resolve a conflict. A failed app install leaves the core usable.

Each variant has its own module update feed. Flash the other ZIP to switch. Switching to the core or removing the module leaves the app and its data on the phone. Remove the app separately in Android Settings. The app runs without root and can update itself independently.

## Install or check the Android app

Open **Action → Install or check app** in Magisk or KernelSU. The interactive terminal menu offers the same action as option 7. Opening the menu does not check for updates.

- If `app.ssmcp.relay` is installed for the device owner, the button reads the [published release metadata](https://github.com/LIghtJUNction/ssmcp-android/blob/main/update.json) and compares Android version codes. It skips the APK even when an update is available. To install an update, open **App updates** in SSMCP.
- If the app is missing, the button downloads the listed GitHub release, verifies its size and SHA-256, then asks Android to install it for user 0. The action checks the installed version before reporting success. It never replaces an existing app or stores an APK on disk.
- If Android cannot confirm the package state or the release check fails, retry after the problem is resolved. The publisher keeps running.

## Configure the publisher

1. Open **Action → Edit configuration**. Uncomment `[background]` and set `target` to your connection name and receiver in `name@host` form, or use a `targets` list for several receivers. Save the configuration.
2. Select **Start service**. For each new server, the menu shows its exact host, port, and TLS public-key fingerprint. Verify that fingerprint with the server operator, then select **Trust and continue** and confirm the displayed identity. If discovery names a separate relay, review its identity separately. For each relay marked **Sign in**, check the device code and tap the sign-in link on the same row. The relay opens in a separate tab. Confirm the matching code and device, then return to Action. If the page asks you to enter a code, use **Copy code** in that row. A relay that only supports browser sign-in shows a link without a code.
3. Check the online count. Signed-in receivers can connect while another relay awaits approval. The publisher also starts at boot unless paused from the menu.

### Bash and sudo

Open **Action → Plugins → Unix command-line environment → Configuration** to view or edit `/data/adb/ssmcp/shell.toml`. The next command receives the saved PATH. Each sudo request reads the latest policy.

Both `/bash` and the compatibility path `/bin/sh` start the bundled Bash. To check the identities, replace `my-phone` in this command with the published device name.

```sh
exec /_users/<owner>/my-phone/bash -- id -u; sudo id -u; id -u
```

With the default policy, the expected IDs are 9999, 0 and 9999. **Anyone allowed to run this shell can run arbitrary commands as root with sudo by default.** Enable verification before sharing the shell if you need to approve commands on the phone.

```toml
path = "/data/local/ssmcp/bin:/system/bin:/system/xbin:/vendor/bin"
auth = "device"
nopasswd = [
    ["/system/bin/id", "-u"],
    ["/system/bin/getprop", "ro.build.version.release"],
]
```

| `auth` | Behavior |
| --- | --- |
| `none` | Every explicit sudo request runs without confirmation. This is the installation default. |
| `device` | Require a strong biometric or the system screen lock. |
| `biometric` | Require a strong biometric, such as an enrolled fingerprint. |
| `credential` | Require the phone's PIN, pattern or password. |
| `deny` | Block every sudo request, including exceptions. |

The module works on its own with `none` or `deny`. With verification enabled, opening or saving **Bash & sudo** checks for a compatible app on this device. If prompted, choose **Install or check app** and set up Root mode. A missing app blocks commands that require verification. If the feed offers only an incompatible version, the installer skips the download.

Verification needs Android 11 or later and SSMCP Android 0.2.7 or later in Root mode. Review the full command on the phone. Approval applies once. A rejection, unavailable verifier, changed policy or 45-second timeout cancels the request. `sudo -n` returns immediately if approval would be required.

Each `nopasswd` entry matches the exact executable path and all arguments. For example, the first rule allows `sudo id -u` and still prompts for `sudo id`. Arguments are literal, with no wildcard expansion by the policy. Only allow commands whose inputs you trust. Granting an interpreter, a command that runs other programs or a tool that reads commands from standard input can effectively grant unrestricted root access.

Bash uses `/data/local/ssmcp/home` and `/data/local/ssmcp/tmp`. Keep `/data/local/ssmcp/bin` on PATH for sudo and the bundled Unix tools. Root commands start in `/` with a fresh environment. Use absolute paths for files. Sudo looks up program names in `/system/bin`, `/system/xbin`, `/vendor/bin` and `/data/local/ssmcp/bin`, in that order. Only direct children of those directories can appear as the program in an exception.

The module supervisor still needs root to manage the private state and the configured file mounts. Review writable mounts separately. Keep the module, its policy and its runtime binaries outside writable shares. The ordinary Android CLI extension runs under its own app identity.

Run `ssmcp-doctor` for an offline check of your user ID, writable directories and command paths. Scripts can use `ssmcp-doctor --json` and check the exit status. It never requests root. Use `jq` for JSON, `rg` to search files and `tree` to inspect a directory.

Bash sets `umask 077` and creates private directories for configuration, caches, data and state under `$HOME`. Put executable scripts in `~/.local/bin`. This directory comes last in the default PATH and is outside sudo’s search path. Upgrades add it only when the previous `shell.toml` still matches the original file byte for byte.

Every installation checks stock shell mounts and generated tools. The installer retains edited policies, custom mounts, disabled fragments, login data and trusted servers. It removes obsolete BusyBox links and archives an unused, verified legacy Bash installation as `/data/adb/ssmcp/.shell-before-bundled-bash`. Reboot to activate the new publisher before relying on the new execution policy.

An upgrade converts the old path prefixes and empty-directory syntax in `config.toml` and its fragments, validates the combined configuration, and atomically replaces each changed file. Environment and startup commands are preserved. Legacy `read_only` settings and native resource declarations need explicit migration before installation; the upgrader leaves all configuration files unchanged when it detects one. A directory's mode controls that directory and does not make its existing child files read-only.

### Maintenance files

Each sudo command gets a private `TMPDIR` under `/data/adb/ssmcp/run`. `TMP` and `TEMP` point to the same directory. SSMCP removes it when the command ends, including on failure. After a crash, the next sudo request reclaims unlocked work directories. Keep temporary work within one command, for example `sudo sh -c 'cd "$TMPDIR" && mktemp'`. An explicit path outside it stays under the caller's control.

For a manual update spanning a publisher restart, run `/data/adb/modules/ssmcp/control.sh update-begin` as root and save the returned path. Stage the candidate and rollback files together there. Verify the new process and connections, or finish restoring the previous version. Once recovery files are no longer needed, call the same script with `update-finish "$work"` using the exact path returned earlier. A pending update blocks another one. If interrupted, inspect `/data/adb/ssmcp/run/update` before finishing it. The standard module manager installation requires neither command.

### Device name and multiple receivers

New configurations use `publisher_name = "${HOSTNAME}"`. SSMCP resolves the actual hostname at publish time, not during installation. Generic or invalid hostnames (common on Android, including `localhost`) use a random, stable name stored privately in SSMCP's state directory. No hardware serial or model is used. Explicit names such as `my-phone` remain unchanged on upgrade. If another publisher already uses the name on the same account, choose a distinct explicit name. The fallback is stored in `/data/adb/ssmcp/.local/state/ssmcp/device-identity/publisher-name`; preserve it during upgrades. Before rolling back to a binary without placeholder support, replace only the placeholder with the real device name reported on the relay.

```toml
publisher_name = "${HOSTNAME}"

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

Action opens a local browser menu with the GitHub guide, service controls, and **重新初始化** (Reinitialize). Run `action.sh` in an interactive root terminal for the same choices without a browser. The module description shows a short Chinese-first bilingual connection status and a project URL. Connection counts appear when known; receiver details remain in the local manager. The URL can be copied in module managers that do not make links clickable.

The action menu supports English and Simplified Chinese. The browser follows its preferred language and has a language selector. The terminal menu and setup guide follow Android's language. Set `SSMCP_LANG=en` or `SSMCP_LANG=zh-CN` to override the language when running `action.sh` from a terminal.

Reinitializing stops the publisher and clears the contents of `/data/adb/ssmcp`, including custom configuration, trusted server identities, saved OAuth sign-in, and logs. It restores `shell.toml` with passwordless sudo, `config.toml`, `start.sh`, `ssmcp.env`, and `FIRST-RUN.txt` from the installed module and creates an empty `config.d` directory. The service stays stopped until you configure it, select **Start service**, review server identities, and authorize the connection again.

The service log is `/data/adb/ssmcp/service.log`. The current file and two rotated copies are each capped at 256 KiB. Use `service.log.1` for the most recent previous portion. The local Action menu shows recent logs and refreshes them while the menu is open.

## Network recovery and upgrades

The background publisher retries both initial connection failures and interruptions after startup, including temporary DNS failures, receiver restarts and phone network changes. Repeated failures increase the delay from 2 to 4, 8, 16, and at most 30 seconds per idle connection. The module shows **Connecting** when all receivers are unavailable, **Partially connected** when some are online, and **Connected** when every configured receiver has a tunnel. Keep the saved configuration, authorization, and trusted server identities in place; ordinary network interruptions do not require reinitialization.

Receivers with HTTP connection reuse keep completed requests on existing WSS channels, reducing repeated TLS handshakes. Each device has a bounded connection pool; a disconnected TCP connection still needs to be replaced. A complete request can finish its sending direction while continuing to receive the response. A fully interrupted request fails and is not replayed automatically, because the remote action may already have run. Check the result before manually repeating an action with side effects.

Install the new ZIP for your chosen variant over the existing module to preserve configuration and sign-in. Reboot after installation to activate the new module files, then open Action to check its status. Use **Reinitialize** only when you intend to erase the module's configuration, sign-in, trust records, and logs.

The [Android no-reboot update guide](../../docs/android-no-reboot-update.md) separates manager APK and publisher updates, and provides a read-only preflight to detect custom runtime files that the previous official ZIP cannot restore. It does not activate a staged module.

Version 0.12.20 adds the update feed used by Magisk and KernelSU. Install this ZIP once to enable future update checks in the module manager. The feed points to the exact release ZIP and changelog for each version.

## Build

Use [Kam](https://github.com/MemDeco-WG/Kam), set `ANDROID_NDK_HOME` to the installed NDK, and install Rust's `aarch64-linux-android` target. Run `kam build packaging/magisk` from the SSMCP repository. The hook uses the NDK's Android API 26 compiler and produces `packaging/magisk/dist/ssmcp-magisk-arm64.zip`; `CARGO_TARGET_DIR` can point to an existing shared Cargo cache. The module version and version code must match `Cargo.toml`.

The Unix tool build requires an AArch64 GNU cross compiler, binutils, Linux headers, Make, patch, curl and standard host build tools. The hook verifies Bash, BusyBox, musl and jq against `packaging/magisk/unix/sources.lock` and caches the static PIE binaries. The ripgrep build verifies the crate checksum in `unix/ripgrep.sh` and builds its locked dependencies with Cargo and the Android NDK. Distribute `$CARGO_TARGET_DIR/magisk-unix/ssmcp-magisk-unix-sources.tar.gz` alongside the ZIP. The default target directory is `target`.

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

## Bash 与 sudo

每条 sudo 命令都有独立的临时目录。请在提权后的命令中使用 `$TMPDIR`，命令结束后目录会自动清理。手动更新需要跨服务重启时，用 root 执行 `/data/adb/modules/ssmcp/control.sh update-begin`，将返回的完整路径记作 `work`。把候选程序和回滚文件放在该目录中。确认更新或恢复成功后，执行 `/data/adb/modules/ssmcp/control.sh update-finish "$work"`。更新中断时先检查 `/data/adb/ssmcp/run/update`，未处理完前不能开启下一次手动更新。正常刷入模块无需手动执行这些命令。

打开模块的「操作」→「插件」→「Unix 命令行环境」→「配置」，可直接编辑 `/data/adb/ssmcp/shell.toml`。默认挂载 `/bash`，旧入口 `/bin/sh` 也使用 Bash。普通命令以 UID 9999 运行。默认配置 `auth = "none"` 允许能执行 Shell 的用户通过 `sudo` 免验证运行任意 root 命令。

使用 `none` 或 `deny` 时，只装模块即可。启用验证后，打开或保存「Bash 与 sudo」配置会检查本机应用。若提示未安装，请点「安装或检查应用」，再打开应用选择 Root 模式。下载源版本过旧时会跳过下载。没有可用的应用时，要求验证的命令会被拒绝。

如需逐次验证，可复制[上面的配置示例](#bash-and-sudo)。`device` 允许强生物识别或系统锁屏凭据，`biometric` 仅允许强生物识别，`credential` 仅允许锁屏 PIN、图案或密码。验证需要 Android 11 及以上，并在 0.2.7 及以上管理应用中选择 Root 模式。每条 `nopasswd` 规则按程序绝对路径和全部参数精确匹配。设为 `deny` 后，免密规则也会停用。

运行 `ssmcp-doctor` 可离线检查当前身份、目录写入权限和常用命令路径，全程无需 root。脚本可用 `ssmcp-doctor --json` 读取结果，检查失败时退出码为 1。用 `jq` 处理 JSON，`rg` 搜索文件内容，`tree` 查看目录结构。

Bash 默认使用 `umask 077`，在主目录下为配置、缓存、数据和状态创建私有目录。个人脚本可放在 `~/.local/bin`，记得加执行权限。该目录排在默认 PATH 末尾，sudo 不会在这里搜索命令。仅当旧版 `shell.toml` 与出厂文件逐字节一致时，升级才会追加这个目录。

普通命令使用自定义 PATH，建议保留 `/data/local/ssmcp/bin`。root 命令使用固定 PATH，工作目录为 `/`。升级后请重启使新服务生效。安装会保留自定义配置、登录和信任记录，移除失效的工具链接，对确认无引用的旧版 Bash 做归档。

## 设备码登录

在「操作」菜单中，每个待登录的中继会单独显示设备码、手机 App 审批、浏览器 OAuth 三种方式，按已验证的中继 OAuth discovery 能力启用。手机审批只适用于已绑定连接名的发布账户（publish scope），需要在此前已授权的 SSMCP Android App 中核对请求；系统通知取决于通知权限与后台轮询，不能保证实时。浏览器 OAuth 使用本地 PKCE 回调，须在本机浏览器打开。已有有效授权的中继继续在线，切换方式仅重试本行，其他连接不受影响。

每个待登录的中继会单独显示设备码、有效时间和登录链接。点该行的登录链接，核对设备名和短码后确认。如果网页要求手动输入，请回到原标签页点「复制设备码」。只支持网页登录的中继会直接显示入口。

点「换一个码」或「重试」只影响当前中继。重新打开菜单后，可点「检查登录」继续配置离线的中继。保存配置会取消待确认的授权和服务器指纹。修改中继列表后，请停止并重新启动服务。参见[设备码登录](../../docs/device-login.md)。

## Plugins in Action / 操作菜单中的插件

Open the local authenticated Action browser menu and expand **Plugins**. Refresh
the two bundled presets, inspect the actual command or endpoint, install disabled,
and explicitly confirm activation or updating. Enable only accepts an installed
manifest exactly matching the reviewed bundled preset. Disable and remove modify
configuration, not the external program. Custom manifests are managed separately
with the local privileged CLI and reviewed by their owner.

Plugins use the existing configuration under \`/data/adb/ssmcp/config.d\`. No
third-party software is installed by this menu. Desktop Commander needs its
local executable on the publisher's PATH; p2mcp needs the already-running
local endpoint. Configuration enabled is not a runtime health check. Since
the Magisk publisher runs with privileged system permissions, a stdio plugin
can inherit those permissions and environment; this is **not** a sandbox.
Only enable software you independently trust. See [plugin guide](../../docs/plugins.md).

在模块「操作」的本地认证网页展开「插件」：刷新内置 p2mcp 和
Desktop Commander 预设，检查实际命令或端点，先安装为禁用配置，再明确
确认启用或更新。启用只接受与已审核预设相同的现有清单。禁用或移除仅修改
\`/data/adb/ssmcp/config.d\` 中的配置，不卸载外部程序。自定义清单由所有者
在本地特权 CLI 中独立审核管理。不会自动安装依赖；配置启用不代表服务
就绪。Magisk 发布端具有特权，stdio 进程可能继承发布端权限和环境，
并非沙箱。请独立验证依赖来源，只启用可信程序。


## Optional SSMCP Unix Runtime companion / 独立 Unix 环境插件

Bash, BusyBox, jq and ripgrep can also be installed and updated independently
as the [SSMCP Unix Runtime](https://github.com/LIghtJUNction/ssmcp-android-unix)
Magisk companion. Install its reviewed release ZIP in Magisk and reboot.
The main module keeps a complete bundled fallback and selects the companion
only if enabled, runtime API 1, root-owned, and all four regular binaries pass
permission and link checks. Disabling/removing the companion and rebooting
restores the bundled tools. The companion has no root execution service or
policy; this is independent of schema-1 MCP plugins. HOME, TMPDIR, sudo,
authentication, relay configuration and mount authorization remain the main
module's responsibility.

Bash、BusyBox、jq 和 ripgrep 可通过独立的
[SSMCP Unix Runtime](https://github.com/LIghtJUNction/ssmcp-android-unix)
Magisk 环境插件更新。主模块保留完整的内置环境，仅使用显式安装、未禁用、
ABI 版本兼容、属主与文件权限检查通过的插件。禁用或卸载环境插件后重启，
主模块即恢复使用自身内置工具。环境插件不包含 sudo 包装器、发布端服务、
凭据和授权配置；原有主目录、登录、挂载与 sudo 策略保持不动。这套环境插件
与 schema-1 MCP 插件清单是两种独立机制。

The **Plugins** panel shows the independent Unix command-line environment
separately from MCP presets. Refresh to compare the four installed tool files
against the bundled and compatible companion payloads. An installed
companion version does not by itself indicate activation, and equal payloads
cannot prove which package was selected. Custom or incomplete environments
are shown explicitly. The release link opens the independent package's page;
review the ZIP and its checksum, then use Magisk/KernelSU's module manager.
There is no privileged download/installation action in the local web menu.
The card also checks the core-owned sudo and doctor helpers against the
main module, not the companion; it never changes authentication or mount policy.
Select **Configuration** on the Unix card to edit the existing
`/data/adb/ssmcp/shell.toml` directly, with the same parser, private atomic
save and verifier checks as before. No migration or duplicate policy file is
needed. Installed MCP plugins also expose a Configuration entry. The menu
can edit the disabled, reviewed p2mcp preset's literal loopback port; save it,
then review and enable separately. Other manifests require local CLI review
and editing; the privileged menu does not expose arbitrary executable arguments
or credentials.

「插件」面板单列 Unix 命令行环境与 MCP 预设，刷新时比较实际部署的四个
工具文件、内置备用环境及兼容独立插件。安装版本不代表已启用，两份软件包
文件完全相同时也不会猜测活动来源。自定义、缺失或不安全的环境单独显示。
独立插件发布页用于人工审核 ZIP 和校验值，通过 Magisk/KernelSU 模块管理器
安装或更新；网页不下载、不自动安装。卡片独立核对核心 sudo 及 doctor
文件，不更改授权、挂载或权限策略。Unix 卡片内的「配置」直接打开原有
`/data/adb/ssmcp/shell.toml`，保留原有解析、私有原子保存和验证器检查，
无需迁移或创建重复策略文件。已安装 MCP 插件也有「配置」入口。网页支持修改
已禁用且符合审核规范的 p2mcp 预设本地端口，保存后另行审核启用。其他清单
由本地 CLI 审核和编辑，特权网页不展示任意程序参数或凭证。

### Optional device-local downloads

The independently installed and reviewed [SSMCP Unix runtime companion](https://github.com/LIghtJUNction/ssmcp-android-unix) may supply `curl`, `aria2c` and its pinned CA bundle on ARM64. The main module consumes the complete optional trio only when the module manager enables the companion and all files pass ownership/type/mode/link checks. Older/incomplete/disabled companions leave the original runtime unchanged. The installer serializes generation changes using the system file lock and publishes all three managed links together through one atomic generation pointer (Android Toybox rename-exchange for updates), removes them on disable, and never replaces a conflicting user file. A failed update retains the last complete generation; systems lacking the required file-lock or atomic rename-exchange primitive leave the base runtime unchanged.

Use the existing non-root shell and a user-authorized destination writable by that shell, e.g. `curl --disable --fail --location --proto '=https' --proto-redir '=https' --output "$HOME/file" https://example.org/file` or `aria2c --no-conf=true --enable-rpc=false --dir="$HOME" --out=file https://example.org/file`. Validate file provenance and hash before using it. HTTPS verification uses the runtime's pinned CA bundle. Network access remains subject to current shell permissions. Device-local transfers use the device's Wi-Fi or mobile data, not relay bandwidth; later reading the file over a relay still costs relay traffic. Nothing is fetched automatically or granted root access.

### 可选手机本地下载

独立安装并审核的 ARM64 Unix 运行环境可提供 `curl`、`aria2c` 与固定 CA 证书集合。主模块仅在运行环境启用并完整通过文件所有者、类型、权限和链接检查后提供这三个文件；旧版、缺失或禁用的运行环境保持基础工具不变。安装器保留用户文件，并在禁用时移除自身创建的链接。请使用现有的普通 shell、已经授权的下载来源和可写目标路径，下载后核对文件来源和哈希值。本地下载消耗手机 Wi-Fi 或移动网络流量，节省中继流量；之后跨中继读取文件仍计入中继流量。网络权限、挂载和 sudo 策略保持不变。
