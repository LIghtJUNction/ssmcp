# SSMCP Android

**[下载已发布的管理应用](https://github.com/LIghtJUNction/ssmcp/releases?q=android)** · Android 9 及以上 · [当前正式版本与校验](update.json)

一台手机管理多个中继和同一中继的多个消费端账户。点左上角切换账户，左右滑动切换「设备」「资源」「授权」。登录后，点右上角菜单进入「账户与管理」「终端」或「本机服务」。

## 首次启动

首次启动时，先选一种运行方式。从 0.2.5 或更早版本升级后也会出现选择页，原有中继和登录记录保留。

- **普通模式**。点「安装 SSMCP CLI」，按系统提示允许安装来源，确认安装 SSMCP Publisher。管理应用内含单独签名的服务扩展，可离线安装。扩展以普通应用权限运行 CLI，支持 ARM64 和 x86-64。安装不会向 Termux 或系统目录写入命令。
- **Root 模式**。先在 Magisk 或 KernelSU 中刷入 [SSMCP 模块](../../packaging/magisk/README.md) 并重启手机。已有模块可直接点「授权 Root 并识别模块」，在权限管理器中批准 SSMCP。应用会检查模块标识、启用状态和 CLI 版本，保留已有配置。

普通模式会校验扩展签名，并运行 `ssmcp --version` 核对版本。取消安装、拒绝授权、模块尚未生效或检查失败都会停留在选择页。应用会记住通过检查的方式，冷启动时复查。登录前可点「切换运行方式」，登录后可从「本机服务」切换。

## 登录与应用锁

输入 HTTPS 域名或完整的 `/mcp` 地址。第一次用浏览器确认授权，登录后自动返回应用。使用访问令牌时，只能访问令牌允许的资源。

升级后如需管理账户，请对该中继重新登录一次。以前的审批授权仍然只允许审批。每个本机账户使用独立 UUID 和加密登录信息。移除账户只会清除对应本机登录、缓存和审批通知。

在左上角账户列表点击「添加另一个账户」，填写本机名称并在浏览器选择不同账号，或使用该账号的访问令牌。同一中继的其他账户不会被替换。此功能要求中继在根 `/mcp` 地址提供已认证的 `HEAD` 账户身份校验；旧中继仍支持原有单账户。旧版已有账户先重新登录以绑定身份，再添加新账户。相同账号、错账号及无法验证的身份会被拒绝。重登原账户保留 UUID，刷新授权核对身份，挂载列表和审批通知按账户隔离。本机普通模式的发布服务仍使用一个共享目标，切换消费端账户不会自动切换发布服务。

在「偏好设置 → 主题」中预览配色，点「应用」保存。首次设置时也可点右上角的调色盘。0.2.9 起，Android 12 及以上默认使用系统动态取色，其他设备默认使用经典蓝。五套固定配色均可搭配浅色、深色或跟随系统。授权卡片也会使用选定的主题。

在「偏好设置」中可以切换中文或 English。「偏好设置 → 应用锁」默认关闭，可选择独立的 6–12 位数字 PIN，Android 11+ 仅强生物识别（无锁屏密码后备），或生物识别与系统锁屏凭据二选一。开启后，重新打开应用、从后台回到应用或打开审批均需验证；更改或关闭应用锁须先验证当前方式。PIN 仅在本机保存加盐 PBKDF2-SHA256 校验值，连续错误尝试将受到持久化重试限制。忘记独立 PIN 或仅生物识别模式下无法使用已登记的生物识别时，不能直接跳过验证；清除管理应用数据会同时清除本机登录、设置和缓存；后台发布服务及中继授权不受应用锁直接控制。旧版已开启的应用锁升级后继续使用系统验证。

登录页区分三项：浏览器 OAuth 是本应用自己的消费端登录；设备码审批和手机 App 审批用于已有账户确认另一台设备，不是首次登录替代方式。设备码要在签发中继核对，手机审批仅用于已绑定的发布设备；需已有授权及可用的通知权限和轮询。普通模式的本机发布配对也提供设备码、手机 App 审批与浏览器 OAuth，只有验证中继 discovery 支持后才启用，并需更新支持三种方式的 CLI 扩展。

通行密钥用于登录中继。CF Worker 和独立 Meter 用户先使用 GitHub 验证身份，然后在「管理通行密钥」中添加。托管站由身份提供方验证，支持的登录方式以该站点为准。

## 账户、流量和会话

点用户名即可复制。在「账户与管理」中查看服务器公告、编辑连接名、查看或撤销会话。是否可以改名由中继和身份提供方决定。撤销后停止续期，Meter 已颁发的普通 MCP 访问令牌可能在最长一小时内仍然有效。

- **按量中继**提供用量、剩余流量、上传与下载统计、按月图表和历史订单。选择购买数量并核对金额后创建订单，付款前仍需在收银台确认。
- **钱包计费**显示中继提供的账单信息。未提供用量明细时，应用只显示计费方式。免费中继没有购买入口。
- **管理员**可按中继允许的权限查看用户、调整额度、封禁或解封账户、编辑服务器公告。个人 Worker 只有一个所有者。

## 设备、终端与文件

首页「文件」先核对当前账户根目录的真实布局能力。只有中继明确支持 schema 2 的完整只读 FHS 投影（包括 ls、stat、read）时，才展示中继实际返回的 Linux 根目录；当前版本的只读投影提供 /home 和 /mnt。个人目录不自动复制设备目录，尚未启用的个人挂载、/srv、公开工具不会由应用凭空创建。进入用户目录仍按中继权限检查。只读视图仅浏览、预览有界 UTF-8 文本和查看权限信息，不提供编辑、创建、上传、执行或修改权限。当前旧版中继、部分能力或默认关闭投影的中继显示明确的兼容模式；已有设备、传统挂载根目录和网页导航仍可手动打开。传统根目录的系统入口使用易读标签，真实路径不改动。遇到权限、网络、协议或路径不一致错误时不会自动改走传统路径。仅提供显式的传统根目录入口，兼容不提供 /_hosts 的旧中继。

传统挂载目录保留原有可用功能：点在线设备查看挂载，长按设备打开会话、后台进程和访问权限。长按文件可管理共享，目录里可以上传文件或新建文本。点按 JPG / JPEG、PNG、WebP 可在应用内预览（8 MiB 以内，超大图像会限制解码尺寸；动画 WebP 仅显示静态帧），图片不会写入共享存储，离开页面或切到后台即关闭。编辑器支持 256 KiB 以内的 UTF-8 文件，其他文件用系统文件选择器下载。上传新文件不会覆盖同名文件。大文件上传需要中继和设备支持 HTTPS 文件传输。两种布局都可点按面包屑返回上层，输入名称只筛选当前已返回的目录条目。

输入 `ls`，每行显示一个名称，目录以 `/` 结尾。输入 `stat 路径` 查看权限、类型和大小。`pwd` 只显示当前路径。命令成功后不显示退出码。应用保留命令输出和文件中的 JSON。

终端默认使用 MCP shell。输入设备已挂载的解释器路径（例如 `/_hosts/light/bash`）即可切换。已进入设备目录时也可以输入 `/bash`，应用会加上当前设备前缀。也可以点实际挂载的 `bash` 或 `sh`。设备命令逐次执行，工作目录和环境变量可能不会跨命令保留。应用不会自动重发命令或写入。

远程重启和停止需要设备所有者显式开放控制。使用 systemd 用户单元 `ssmcp.service` 的设备可以参考 [ssmcpctl](examples/ssmcpctl)。把脚本装到当前用户自己的可执行目录，设置 0500 权限，在已有的 `[mounts]` 段加入下面一行，替换为实际绝对路径。

```toml
"/ssmcpctl" = { source = "/home/example/.local/bin/ssmcpctl", mode = "0500" }
```

脚本只接受 `status`、`restart` 和 `stop`。应用在重启或停止前要求输入设备名。停止会断开该设备的挂载，可能需要在设备上重新启动。

## 系统分享：临时文件引用

在 Android 文件管理器中选中一个或多个已保存在手机上的文件，点系统「分享 → SSMCP」，核对原文件路径，然后点「分享 24 小时」。完成后复制 Agent 可直接使用的 `/_hosts/设备名/shared-files/…` 引用；也可让 Agent 在设备的 `/shared-files` 中查找。首次支持 Root 模式（需要含 `config share-files` 命令的新核心），每次最多 32 个文件。

引用是原文件位置及文件身份，不会上传、复制或删除原文件；仅按现有设备授权提供只读访问，不会创建公开分享链接。文件移动、移除、替换或到期后，旧引用不再可读。发布端每分钟清理到期的临时配置片段，原文件不受影响。云端虚拟文档、仅能提供临时数据流的应用、无法验证的 URI 以及普通模式暂不支持；请从手机文件管理器选择已保存的文件。

## 本机服务

普通模式下，在「本机服务」中点「连接当前中继」，核对连接名、服务器指纹和设备授权。安装扩展不会自动共享文件。

所有中继共用一份 `config.toml`。编辑器提供模板、挂载目录、权限枚举补全和错误行提示。配置的本地源限于扩展内的 `shared`、`inbox` 和 `notes` 目录；挂载键从本设备根目录开始，例如 `/files`，协商启用只读 FHS 后显示为 `/mnt/<设备名>/files`，配置中无需填写设备名。切换共享目标前请先停止当前共享。运行期间 Android 会显示共享服务通知。

已安装 SSMCP Magisk 或 KernelSU 模块的用户可在「本机服务」中手动授权 Root，查看状态并启动、停止或重启模块。模块继续使用原有配置，管理应用不会自动覆盖它。

从 0.2.11 起，连接页无需登录即可打开「本机服务」，也可从已登录的「本机服务 → 本机 Root 服务与 Android MCP」进入。点击授权 Root 后可查看状态、启动、停止、重启，或直接编辑模块的 `/data/adb/ssmcp/config.toml`。保存时使用 CLI 的 `config save`，校验主文件和全部启用的 `config.d` 片段，若磁盘内容在编辑期间变化则拒绝覆盖。挂载改动遵循原有热加载逻辑；连接设置修改后手动重启。不会自动改写片段、环境文件、授权策略或重启现有连接。

### 本机流量统计 / Local traffic

「流量与订单」页将中继账号计量、手机实际收发、本机模块和流量分类分开。手机部分使用 Android 公开 TrafficStats 网络层累计计数（自本次开机），显示整机、移动网络、非移动网络估计及 Manager 自身 UID；重启重新累计。非移动网络差值包含 Wi-Fi 和其他非移动接口，两次系统读取非原子，差值异常或 API 不支持时显示未知。Manager 的 UID 用量属于整机的一部分，与本机模块或独立发布端不等同。设备计数即时读取、不保存、不上传、不增加权限；不代表运营商账单。副屏、文件、工具调用和心跳尚无可独立核算的传输字节，保持未知，不推断或累加。

The account traffic page also shows live Android network-layer counters since boot: whole device, mobile networks, non-mobile estimate (including Wi-Fi and other interfaces) and the Manager's own UID. No new permission, persistence or telemetry upload. Missing or inconsistent counters remain unknown. This view does not measure carrier billing or attribute the shared publisher stream to screens, files, tools or heartbeat bytes. The local-module viewer is a separate explicitly authorized path.


打开「本机服务 → 授权 Root 并检查」，新版模块与 Manager 会显示本机当月中继传输有效负载总量、上传/下载以及每个已配置 `user@relay` 连接标签的统计；更改标签或端口会开始独立统计项。使用 UTC 自然月，从启用新版模块记录之日起累计；旧版或不可读取的数据呈现「暂不可用」，历史流量保持未知。模块私有目录分别保留至多 62 个连续记录日期和 62 个时间断层日期、64 个独立连接（超出合并至其他），每 5 秒尝试原子保存累积计数，正常停止时限时补存；突然退出或存储故障可能遗漏未持久化的样本。发生系统时钟异常跳变或跨日断层时，将异常范围独立记录，从不用于淘汰既有连续历史，并标注统计受限；系统本地时间没有外部授时保证。较旧的检查点可能表示空闲、服务停止或保存延迟。

统计点是本机模块发布端实际收发的中继 WebSocket 二进制负载（含 MCP 请求/响应及重传，压缩后），与「账户、流量和会话」中的中继账户总配额、计费原始文件大小分别计算。TLS/WS 帧头及控制消息、握手、直接局域网传输、其他应用、SIM/Wi-Fi 与运营商流量均在该统计范围之外。无需中继登录即可通过本机现有 Root 授权查看；没有向远端上传本机计数或增加共享权限。

The local Root service screen displays UTC month-to-date upload/download and per-account relay binary payload for this module publisher, starting with the first measurement. It is independent of relay account quotas and excludes TLS/WebSocket overhead, handshakes, direct LAN transfers, and SIM/Wi-Fi usage. Cumulative checkpoints are attempted every five seconds, with a bounded final flush on normal stop; abrupt exits and storage failures can lose unpersisted samples. Clock discontinuities preserve recorded days and mark the measurement limited. Older modules show unavailable.

### 本机插件管理

Root 模式中，从「本机服务 → 授权 Root 并检查 → 插件管理」进入。需使用包含新版 \`plugin\` 命令的模块核心。用「检查本机插件」查看已安装配置和官方内置预设（p2mcp、Desktop Commander）。每个清单的版本、完整命令参数、资源/挂载均可核对；新安装默认禁用。也可粘贴已审核的本地 manifest JSON，先由 CLI 解析和校验，再确认安装；同名清单进入更新预览。启用、更新（预览内置或本地候选）、停用、移除受管配置均需在本机明确操作，更新不覆盖无关片段。插件配置由核心保存至 \`config.d/plugin-<id>.toml\` 或禁用文件。

配置启用不等于程序运行就绪。应用不会自动下载、安装、探测或启动第三方程序；Desktop Commander 在 Android 上可执行性未确认，p2mcp 必须由用户另行提供本机服务。stdio 命令可能继承 Root 发布端权限及环境，审核后再启用。普通模式继续限制在扩展内的允许目录，不新增插件执行权限。[插件规范](../../docs/plugins.zh-CN.md)。

### 一键安装并配置 Android MCP

在 Android 12+ 的主用户、已授权 Root 的模块模式下，点击「一键安装并配置 Android MCP」，核对共享提示并确认。安装器仅在缺少或官方签名版本过旧时下载固定校验的 Android MCP 1.21.16，不会降级或覆盖非官方签名包。新配置通过经合并校验的 `config save` 原子追加 `/local/android` HTTP resource 和 `/android` 共享挂载（模式 0700），兼容没有新版原子 resource+mount 接口的旧核心。Android MCP 由本机确认的 Root 操作以 Android shell（UID 2000）启动，仅监听 `127.0.0.1:17843`，令牌保存在模块私有目录；不会从降权的普通 stdio 资源中进行提权。仅传递 Android 运行时所需环境变量，启动后验证认证的 MCP 初始化响应。共享范围遵循当前中继与设备授权；插件、接管、设备安装及无人值守的授权政策仍由 Android MCP 独立管理。

重复执行不会添加重复挂载、启动重复服务或覆盖已有同名资源。已有用户配置的本地 HTTP 入口保持不变，原进程和令牌不由本安装器管理。由本安装器创建的本地 HTTP 服务停止或手机重启后，可再次点击该按钮恢复，不会重建令牌或修改配置。目前不自动修改模块开机脚本。已有其他同名资源、主机独立挂载冲突、无效配置或主配置在执行过程中改变时拒绝写入；写入后验证失败只尝试回滚自身写入的确切文档。普通模式不提供该安装配置入口。

### 本机 sudo 验证

从管理应用 0.2.7 起，Android 11 及以上可在 Root 模式下验证模块发来的 `sudo` 请求。默认免验证。要启用验证，请在[模块控制页](../../packaging/magisk/README.md)打开 `shell.toml`，将 `auth` 设为 `"device"`（强生物识别或锁屏凭据）、`"biometric"`（仅强生物识别）或 `"credential"`（仅系统 PIN、图案或密码）。按 `nopasswd` 规则匹配的命令可免验证。

收到请求后，先核对程序路径和所有参数，再点「验证并允许一次」。Android 系统负责验证，应用不会读取锁屏密码。每次只批准当前命令。拒绝、验证不可用或 45 秒内未完成验证时，模块不会执行这条命令。

## 审批通知

在「授权 → 审批通知」开启提醒。只有新的待审批请求会出现在通知栏。同一请求划掉后不会重复提醒。关闭提醒会清除相关通知并取消后台任务。

打开「授权」会立即检查，停留在该页时每 20 秒更新一次。后台由 Android 按 15 分钟周期调度，省电策略或网络中断可能延迟检查。短时请求可能在检查前过期，正在配对时请直接打开「授权」。Android 13 及以上需要允许通知。

Android 12 及以上在手机已解锁且应用锁关闭时，可直接在通知中批准简短的普通请求。较长的内容会打开详情。数字批准始终打开输入框。提交前重新读取请求，核对来源、内容、有效期和当前登录。

## 应用更新

在连接页右上角点「应用更新」，已登录时从右上角菜单进入。点「检查更新」查看 GitHub 正式版，发现新版后点「安装」。首次安装更新时，按系统提示允许 SSMCP 安装应用。系统需要确认时，点通知或回到更新页继续。

「自动更新」默认关闭。开启后，Android 每天在非计费网络上检查一次，有新版就下载并请求安装。省电设置可能推迟执行。关闭开关会取消后续检查，已经交给系统的安装由系统处理。

应用从本目录的 [update.json](update.json) 读取独立发布的版本信息，下载前核对 GitHub 地址。安装前会检查包名、签名、版本、文件大小和 SHA-256。更新应用不会刷写 Magisk 模块。需要同时安装核心和应用时，请选用 [内置应用版](../../packaging/magisk/README.md)。

## 浏览和刷新

切换页面优先显示已读内容。设备和目录列表会复用 30 秒，工具与资源列表共用两分钟的缓存。预览只在内存保留 10 秒。列表过期后再次访问时，应用在后台检查，只在内容有变化时更新界面。点右上角的刷新按钮立即检查当前页面。成功时短暂显示对勾，失败时点按可重试。

设备和资源首页按中继与登录身份分别加密保存。五分钟内重新启动应用可以先显示旧列表。重新登录或移除中继会清除该登录的缓存。审批请求始终向中继核对。

## 构建

最低 Android 9，目标 Android 16。使用 JDK 17 或 21、Android SDK Platform 36、Build Tools 36.0.0、Bash、readelf、zip 和 unzip。无第三方 Android 运行库。

```sh
# 两个 CLI 均须使用同一版本的源码和 Android NDK 编译。
# 将下列变量指向已核验的构建产物，构建时会复核这两个文件的 SHA-256。
export SSMCP_ANDROID_CLI="$CARGO_TARGET_DIR/aarch64-linux-android/release/ssmcp"
export SSMCP_ANDROID_X86_CLI="$CARGO_TARGET_DIR/x86_64-linux-android/release/ssmcp"
export SSMCP_ANDROID_CLI_SHA256="$(sha256sum "$SSMCP_ANDROID_CLI" | cut -d' ' -f1)"
export SSMCP_ANDROID_X86_CLI_SHA256="$(sha256sum "$SSMCP_ANDROID_X86_CLI" | cut -d' ' -f1)"
cd apps/ssmcp-android
./build.sh
adb install -r build/ssmcp-android.apk
```

设置 `ANDROID_HOME` 或 `ANDROID_SDK_ROOT` 指向已安装的 SDK。构建脚本先签名扩展，再将扩展 APK 放入管理应用的 assets。默认使用本机 Android 调试签名。正式包使用 `./build.sh --release`，须指定 `SSMCP_KEYSTORE` 和 `SSMCP_STORE_PASS_FILE` 或 `SSMCP_STORE_PASS`。迁移签名时可通过 `SSMCP_SIGNING_LINEAGE` 传入 Android 签名历史文件。签名材料保存在仓库之外。正式包禁用调试、明文 HTTP 和备份。
本次核心与扩展同时升级，必须重新构建两个 ABI；旧版 0.26.0.1 扩展不符合新版管理应用的版本门槛。仅管理应用升级且扩展版本未变化时，可在确认正式发行物的 SHA-256、版本和签名后更新构建脚本中的固定校验值，再使用 `SSMCP_REUSE_SERVICE_APK=/path/to/ssmcp-service.apk ./build.sh --release` 重用已审核扩展。发布新 APK 并验证下载后的包名、版本、签名和校验值之后，再更新 `update.json`。

## 本地验收

### 独立 JVM 测试

以下测试只需 JDK 17 或 21，不需要 Android SDK、模拟器或网络。从仓库根目录运行：

```sh
cd apps/ssmcp-android
mkdir -p build/tests
javac -d build/tests src/app/ssmcp/relay/UpdateStatus.java tests/UpdateStatusTest.java
java -cp build/tests app.ssmcp.relay.UpdateStatusTest
javac -d build/tests src/app/ssmcp/relay/UpdatePolicy.java tests/UpdatePolicyTest.java
java -cp build/tests app.ssmcp.relay.UpdatePolicyTest
javac -d build/tests src/app/ssmcp/relay/BrowseCache.java tests/BrowseCacheTest.java
java -cp build/tests app.ssmcp.relay.BrowseCacheTest
```

### 本机 sudo 请求测试

在 Linux 上将 `ANDROID_JSON_JAR` 指向 Android 的 `org.json` 实现（如 `com.vaadin.external.google:android-json:0.0.20131108.vaadin1`）。测试在临时目录里核对参数显示、请求变更、过期与重复回复，无需 Root。

```sh
cd apps/ssmcp-android
mkdir -p build/tests
javac -cp "$ANDROID_JSON_JAR" -d build/tests src/app/ssmcp/relay/SudoRequest.java tests/SudoRequestTest.java
java -cp "build/tests:$ANDROID_JSON_JAR" app.ssmcp.relay.SudoRequestTest
```

### Android MCP 配置计划测试

使用真实 Android 的 org.json 或通过 `ANDROID_JSON_JAR` 指向兼容 JVM 实现，编译并运行 `AndroidMcpPlanTest.java` 与 `AndroidMcpPlan.java`。测试覆盖新配置、重复配置、已存在的 HTTP、错误 stdio 参数、冲突以及缺少原子编辑能力，不执行 Root 命令或安装应用。

### 同中继多账户回归

在独占的临时 Android 模拟器上运行 `ANDROID_HOME=/path/to/sdk bash apps/ssmcp-android/tests/run-account-storage-fixture.sh emulator-NNNN`，实际验证 AndroidKeyStore 加密、旧版迁移、重复身份拒绝、账户选择/移除、缓存与 grant 隔离。测试包使用独立应用 ID，只访问本地合成数据，退出后移除该测试包和转发。

### 图片预览生命周期回归

在全新的临时测试模拟器上运行 `ANDROID_HOME=/path/to/sdk bash apps/ssmcp-android/tests/run-image-preview-fixture.sh emulator-NNNN`。测试使用独立应用 ID、临时签名、本机合成 PNG、两个测试账号和私有缓存文件，验证真实 Android 解码、原始字节下载、格式不符、账号切换后拒绝旧图回调、页面切换和退到后台时关闭预览。退出时移除测试包及转发。请在验收后关闭并删除该临时模拟器。

### 模拟器 fixture

以下命令仅针对测试模拟器，需要上述 Android 构建依赖及 adb。测试包使用独立应用 ID、合成数据与本机 HTTP 服务。普通构建不会编入测试授权。从仓库根目录运行：

```sh
cd apps/ssmcp-android
python3 tests/fixture.py &
fixture=$!
trap 'kill "$fixture"' EXIT
./build.sh --fixture
adb reverse tcp:18777 tcp:18777
adb install -r build/fixture.apk
adb shell am start -n app.ssmcp.relay.fixture/app.ssmcp.relay.Main
wait "$fixture"
```

在未安装正式扩展的测试模拟器上，用普通模式完成引导。选择「使用访问令牌」，依次添加 `http://127.0.0.1:18777/mcp` 和 `http://127.0.0.1:18777/mcp/other`。两者的测试值均为 `demo`。切换后应分别显示四台和两台设备。在设备首页打开 light 的 AGENTS.md，再预览「资源 → 使用指南」。

在「全部挂载」中打开 `/_users/light`，检查 `~light` 和 `SKILLS.md` 是否同时可见。进入 `~light/transfers`，打开项目的 `SKILLS.md`。在 `/_hosts/light` 下打开中继提供的 `_skills`，核对完整路径。根目录、个人目录和设备目录依次置顶 `AGENTS.md` 与 `_skills`，其余项目按名称排序。旧版中继示例中的 `~light/$$skills` 在末尾显示为「本地技能（旧挂载）」，打开后仍使用原路径。普通项目目录保留原顺序和文件名。

第一个中继有两条合成请求。数字测试值为 `4827`。尝试错误数字后输入正确值，已批准的请求应消失。重启测试服务可恢复初始队列。

## 服务端集成

新版中继直接提供移动端接口。下表中的补丁只用于所列旧版本，已升级的中继无需再次应用。

| 中继 | 对应版本 | 旧版本升级 |
| --- | --- | --- |
| Meter | [b70f53e](https://github.com/LIghtJUNction/meter/commit/b70f53ed71a4315b576884356f1e2cfbd1ccf08a) | [从 4c51da4 应用补丁](adapters/meter.patch) |
| CF Worker | [bdec6c9](https://github.com/LIghtJUNction/ssmcp-worker/commit/bdec6c9f2f2b8b78e37828fda606a9ac32fc7d9b) | [从 42846dc 应用补丁](adapters/worker.patch) |

[CF Worker abaeaea](https://github.com/LIghtJUNction/ssmcp-worker/commit/abaeaea967c2de11dd61b2d5108f53bdf9305cfc) 支持精简输出。终端调用 `shell` 时在 `params._meta` 中设置 `"ssmcp.dev/terminal": "text"`，中继对常用命令只返回一份文本。原生中继从 [v0.21.1](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.21.1) 起也支持这一格式。对未升级的中继，应用会在本地整理显示。文件浏览和设备管理仍使用完整结果。

客户端在授权服务器元数据中发现 `ssmcp_management_endpoint` 与 `ssmcp_account_management`。根资源 `/mcp` 的原生客户端使用 PKCE，并在授权页单独确认账户权限。审批和账户接口仅接收绑定到本站的管理授权。账户视图使用管理端点的 `?view=account`，GET 返回账户信息和可用操作，POST 提交明确的操作。管理员资格由服务器核验。

Meter 通过 `[mobile_username_policy]` 的 `enabled`、`min`、`max` 控制改名。Worker 支持 `SSMCP_RENAME=disabled`、`SSMCP_USERNAME_MIN` 和 `SSMCP_USERNAME_MAX`，改名后保留部署时的原连接名以兼容现有设备。

### FHS 导航回归

使用已有的本地 JVM org.json 测试 jar 运行以下合成中继测试（不需要手机或中继凭据）：

```sh
bash tests/run-fhs-navigation-fixture.sh /path/to/org.json.jar
```

测试实际 MCP HTTP 调用、完整/部分/关闭/旧版能力、错误不可回退、目录项和文件范围验证，以及现有协议协商和目录显示逻辑。
