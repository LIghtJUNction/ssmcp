# SSMCP Android

**[下载 Android 版 0.1.10](https://github.com/LIghtJUNction/ssmcp/releases/download/android-v0.1.10/ssmcp-android.apk)** · [版本说明与校验文件](https://github.com/LIghtJUNction/ssmcp/releases/tag/android-v0.1.10) · Android 9 及以上

在手机上管理多个中继。应用可以浏览设备、挂载与 MCP 资源，发起共享请求并按你的决定提交审批。手机不会因此发布自己的文件或终端。

## 使用

1. 输入 HTTPS 域名或完整的 `/mcp` 地址。浏览器登录完成后返回应用。已有 MCP 访问令牌时，可在登录页选择「使用访问令牌」。
2. 点左上角的名称添加或切换中继。右上角菜单可以重命名、重新登录或移除本机记录。每个端点单独保存一份登录，同一端点重新登录会替换原账号。
3. 在「设备」选择在线设备并打开挂载。长按项目查看权限。支持资源管理的 Meter 允许所有者在应用内发起共享、撤销或修改权限。先核对连接名、路径、读写范围和到期时间，再批准。完整记录和部分确认需要在中继页面查看。
4. 在「资源」查看工具与参数，或打开服务器声明的 MCP 文本资源。挂载文本默认预览前 64 KiB。二进制文件与可执行程序只显示信息。
5. 在「授权」输入新设备的八位短码。应用将短码带到当前中继的验证页。先核对站点、账号和发起设备，再确认发布。

登录使用系统浏览器、OAuth PKCE S256 和随机本机回调端口。令牌由 Android Keystore 管理的密钥加密。移除中继会清除本机登录并停止该中继的提醒，服务器上其他客户端的授权仍然有效。

## 应用更新

在连接页右上角点「应用更新」，已登录时从右上角菜单进入。点「检查更新」查看 GitHub 正式版，发现新版后点「安装」。首次安装更新时，按系统提示允许 SSMCP 安装应用。系统需要确认时，点通知或回到更新页继续。

「自动更新」默认关闭。开启后，Android 每天在非计费网络上检查一次，有新版就下载并请求安装。省电设置可能推迟执行。关闭开关会取消后续检查，已经交给系统的安装由系统处理。

应用从本目录的 [update.json](update.json) 读取独立发布的版本信息，下载前核对 GitHub 地址。安装前会检查包名、签名、版本、文件大小和 SHA-256。更新应用不会刷写 Magisk 模块。需要同时安装核心和应用时，请选用 [内置应用版](../../packaging/magisk/README.md)。

## 浏览和刷新

切换页面优先显示已读内容。设备和目录列表会复用 30 秒，工具与资源列表共用两分钟的缓存。预览只在内存保留 10 秒。列表过期后再次访问时，应用在后台检查，只在内容有变化时更新界面。点右上角的刷新按钮立即检查当前页面。成功时短暂显示对勾，失败时点按可重试。

设备和资源首页按中继与登录身份分别加密保存。五分钟内重新启动应用可以先显示旧列表。重新登录或移除中继会清除该登录的缓存。审批请求始终向中继核对。

## 审批能力

只有授权服务器声明管理接口且用户明确同意后，应用才会显示原生审批队列。普通 MCP 访问令牌只能用来访问 MCP。当前可用的功能取决于中继部署。

| 中继 | 登录和浏览 | 审批 |
| --- | --- | --- |
| Meter 独立站或托管站 | 支持同源动态注册和浏览器登录 | 可在应用内发起资源授权，在中继页面确认 |
| Meter 加 [移动适配器](adapters/meter.patch) | 同上 | 可在应用内确认、拒绝、共享、撤销和处理权限变更。密码、选择题和设备码仍走网页 |
| 旧版 CF Worker | 使用中继签发的 MCP 令牌。旧版仅接受 ChatGPT OAuth 回调 | 设备码走网页 |
| CF Worker 支持移动端或已加 [移动适配器](adapters/worker.patch) | 通过 GitHub 验证所有者身份 | 新设备需输入短码后四位数字，支持拒绝。连续五次输错后可通过网页核验 |

在「授权 → 审批通知」开启提醒。只有新的待审批请求会出现在通知栏。同一请求划掉后不会重复提醒。关闭提醒会清除相关通知并取消后台任务。

打开「授权」会立即检查，停留在该页时每 20 秒更新一次。后台由 Android 按 15 分钟周期调度，省电策略或网络中断可能延迟检查。短时请求可能在检查前过期，正在配对时请直接打开「授权」。Android 13 及以上需要允许通知。

Android 12 及以上在手机已解锁时，可直接在通知中批准简短的普通请求。较长的内容会打开详情。数字批准始终打开输入框。提交前重新读取请求，核对来源、内容、有效期和当前登录。

## 构建

最低 Android 9，目标 Android 16。使用 JDK 17 或 21、Android SDK Platform 36、Build Tools 36.0.0、Bash 和 zip。无第三方 Android 运行库。

```sh
cd apps/ssmcp-android
./build.sh
adb install -r build/ssmcp-android.apk
```

设置 `ANDROID_HOME` 或 `ANDROID_SDK_ROOT` 指向已安装的 SDK。默认使用本机 Android 调试签名。正式包使用 `./build.sh --release`，须指定 `SSMCP_KEYSTORE` 和 `SSMCP_STORE_PASS_FILE` 或 `SSMCP_STORE_PASS`。迁移签名时可通过 `SSMCP_SIGNING_LINEAGE` 传入 Android 签名历史文件。签名材料保存在仓库之外。正式包禁用调试、明文 HTTP 和备份。

## 本地验收

以下命令仅针对测试模拟器。测试包使用独立应用 ID、合成数据与本机 HTTP 服务。普通构建不会编入测试授权。

```sh
javac -d build/tests src/app/ssmcp/relay/UpdatePolicy.java tests/UpdatePolicyTest.java
java -cp build/tests app.ssmcp.relay.UpdatePolicyTest
javac -d build/tests src/app/ssmcp/relay/BrowseCache.java tests/BrowseCacheTest.java
java -cp build/tests app.ssmcp.relay.BrowseCacheTest
python3 tests/fixture.py &
fixture=$!
trap 'kill "$fixture"' EXIT
./build.sh --fixture
adb reverse tcp:18777 tcp:18777
adb install -r build/fixture.apk
adb shell am start -n app.ssmcp.relay.fixture/app.ssmcp.relay.Main
wait "$fixture"
```

选择「使用访问令牌」，依次添加 `http://127.0.0.1:18777/mcp` 和 `http://127.0.0.1:18777/mcp/other`。两者的测试值均为 `demo`。切换后应分别显示四台和两台设备。在设备首页打开 light 的 AGENTS.md，再预览「资源 → 使用指南」。

在「全部挂载」中打开 `/_users/light`，检查 `~light` 和 `SKILLS.md` 是否同时可见。进入 `~light/transfers`，打开项目的 `SKILLS.md`。在 `/_hosts/light` 下分别打开 `_skills`、`$$skills` 和 `skills`，核对页面显示的完整路径。

第一个中继有两条合成请求。数字测试值为 `4827`。尝试错误数字后输入正确值，已批准的请求应消失。重启测试服务可恢复初始队列。

## 服务端集成

支持移动管理的新版中继不需要重复应用补丁。两个适配器按各自仓库的基线生成。先在目标项目核对适用性，应用后运行对应测试。构建 APK 不改动任何中继。

| 适配器 | 基线 | 验证 |
| --- | --- | --- |
| `adapters/meter.patch` | [Meter bbd9f4f](https://github.com/LIghtJUNction/meter/commit/bbd9f4f) | `cargo test --bin meter` |
| `adapters/worker.patch` | [SSMCP Worker 0544ebf](https://github.com/LIghtJUNction/ssmcp-worker/commit/0544ebf) | `node --test test/mobile.test.js` 和既有 OAuth、设备及站点测试 |

用 `git apply --check` 核对补丁。适配器需要单独发布，并使相应的 `/oauth/mobile`、`/ssmcp/oauth/mobile` 或 `/client-oauth/mobile` 到达正确的授权服务器。重新登录根 `/mcp` 后才能获得管理授权。旧授权不会自动升级。

授权服务器在元数据中声明 `ssmcp_management_endpoint`。原生客户端请求 `mcp ssmcp.manage`，分开使用 `access_token` 和 `management_token`。管理端点的 GET 返回当前账号及请求列表，POST 提交请求 ID、决定及可选数字。只有中继确认成功后，应用才显示操作完成。
