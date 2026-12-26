# 用户资源、访问权限与人工确认

SSMCP 对外只提供一个 shell，以及由文件、目录和权限位组成的文件树。程序和 MCP 工具是可执行文件；技能是普通目录，说明文件照常读取。每个资源可以设置访问模式、共享对象和口令锁；需要人决定或输入口令时，服务器返回一个本站链接，由人登录后完成操作。

这里的 `/` 指 SSMCP 的挂载资源树。主机磁盘中的文件或目录，需要先由发布端显式挂载。权限与共享均绑定账号、设备和资源路径。

## 资源路径

| 路径 | 含义 | 状态 |
| --- | --- | --- |
| `/` | 当前账号的普通挂载根，以及服务器提供的特殊入口。 | 现行 |
| `/_users/` | 当前账号自己，以及主动公开连接名的用户。 | 现行 |
| `/_users/lightjunction/` | `lightjunction` 的设备列表（目标规范：统一只放设备目录，不再平铺默认设备根目录）。 | 目标规范 |
| `/_users/lightjunction/light/notes` | `lightjunction` 的 `light` 设备上的 `/notes` 挂载（无 `_hosts`、无 `~` 前缀）。 | 目标规范 |
| `/_users/<owner>/`、`/_users/<owner>/light/notes` | 旧版当前账号设备列表与挂载入口。 | **待淘汰（兼容层）** |
| `/_host/` | 旧版当前会话默认设备入口。 | **待淘汰（兼容层）** |
| `/_users/lightjunction/~light/notes` | 旧版用 `~` 区分设备名与默认设备一级目录的共享路径。 | **待淘汰（兼容层）** |

> **迁移说明（淘汰 `/_host`、`/_users` 与 `~` 前缀）**：新客户端与新文档统一使用 **`/_users/<owner>/<device>/<mount>`**。`/_users/<owner>/`、`/_host/` 与 `~<device>` 仅在服务端过渡期保留兼容，待现有调用方切换完毕后从路由中移除。

用户投影隐藏根下 `_` 开头的特殊入口，并拒绝通过这些路径进入其他命名空间。资源本身仍须经过访问权限和口令锁检查。

用户的连接名默认不在其他人的 `ls /_users` 结果中列出。公开连接名只允许别人看见名称；进入目录、列举子项、读取文件和执行文件需要各自的权限。隐藏连接名后，已经获得指定资源授权的接收人仍可使用完整共享路径访问。

```text
ls /_users
ls /_host
ls /_users
ls /_users/lightjunction/~light/notes
```

## 挂载来源与权限位

挂载配置只需要路径、来源和可选的 `mode`。本机来源按实际对象识别为文件或目录；空来源建立虚拟目录。权限用四位八进制字符串表示，也可在 TOML 中写成 `0o750`。

```toml
[mounts]
"/" = ""
"/notes" = { source = "/srv/notes", mode = "0750" }
"/bin/report" = { source = "/srv/tools/report", mode = "0500" }
"/skills" = "/srv/skills"
"/tools" = "resource:/configured/provider"
```

示例中的本机路径须已存在，`/configured/provider` 须已在配置中声明。`/srv/skills` 与其他目录使用相同规则；`SKILL.md` 没有独立资源类型。MCP 来源投影为目录，其中每个工具是一个文件。例如 `/tools/build` 可以读取参数说明，也可以在获准后执行。

挂载 `mode` 是发布端的权限上限。省略时使用 `0777` 作为上限，但实际权限仍受来源限制：本机文件使用发布进程实际可用的权限，MCP 工具默认是 `0555`，MCP 资源文件默认是 `0444`，合成目录默认是 `0555`。把一个没有执行位的本机文件配置成 `0755` 不会为它增加执行权限。

目录的 `mode` 控制目录本身。目录 `0555` 可以查找和列出子项，不能在其中创建条目；其已有子文件能否修改或执行，继续看文件自己的权限位。需要只读文件时，将源文件或具体导出文件设置为 `0444`。新配置不再接受 `resource`、`read_only` 或 `dir:` 等旧的挂载分类写法。

## 文件操作与目录会话

模型和命令行使用相同的文件路径。`stat` 返回 `kind` 和四位八进制 `mode`；`kind` 只有 `file`、`directory`。 MCP 可执行文件的参数说明通过 `read` 读取，受文件 `r` 控制；无读取权限时，`stat` 和 `ls` 不返回其描述或输入输出 schema。`ls` 列出目录，或返回指定文件自身的元数据。

```text
ls /_users/light
stat /_users/<owner>/light/bin/report
read /_users/<owner>/light/tools/build
exec /_users/<owner>/light/tools/build {"target":"test"}
exec /_users/<owner>/light/bin/report {"args":["--format","json"]}
```

`exec PATH JSON` 直接执行文件。MCP 文件接收该工具的 JSON 参数对象；本机程序接收 `{"args":["参数1","参数2"]}`。路径含空格时使用 `exec {"path":"/路径/程序","args":{...}}`。不需要先选择 MCP，也没有 `enter` 或 `call` 状态。

```text
cd /_users/<owner>/light/notes
pwd
read readme.txt
chroot /_users/<owner>/light/notes
pwd
read /readme.txt
```

`cd` 改变当前目录，`chroot` 收窄本会话可解析的路径根。上述 `pwd` 返回全局 `root` 为 `/_users/<owner>/light/notes`、相对当前根的 `cwd` 为 `/`。绝对路径从当前根解释，`..` 不能越过它；需要更大的根时建立新会话。

导航结果中的 `context` 可用于 `resume CONTEXT COMMAND`。恢复上下文只能保持或收窄当前根，不能恢复更大范围或另一分支。该命令借用保存的目录会话执行一次，不把当前 MCP 会话重新绑定到它。保存的目录会话仍绑定账号和客户端，后续操作重新检查权限。同一设备上执行本机文件时会使用当前原生目录；跨设备执行不会携带另一设备的工作目录。

这里的 `chroot` 是文件树会话的路径根。被执行程序仍以发布进程的身份运行，其参数和实际操作范围由程序实现决定；文件执行权限不会另外建立一个操作系统沙箱。

公开 MCP 入口只列出 `shell`。子目录和可执行文件不再提供独立的原始 MCP 透传端点。使用 `/_users/<owner>/...` 或 `/_users/...` 路径操作它们；底层 MCP 连接由发布端内部处理。

## 权限如何判断

每组权限由 `r = 4`、`w = 2`、`x = 1` 相加得到。例如 `0750` 表示所有者 `rwx`、组成员 `r-x`、其他人 `---`。接收端没有显式策略时默认 `0700`；组成员是访问管理中指定的账号列表。

| 操作 | 必需的权限 |
| --- | --- |
| 读取文件 | 文件 `r`。 |
| 写入或追加文件 | 文件 `w`。 |
| 执行文件 | 文件 `x`，不要求文件可写。 |
| 查找已知子路径、进入目录 | 目录 `x`。路径中的各级祖先也要允许查找。 |
| 列出目录 | 目录 `r+x`。只有 `r` 不能执行 `ls`。 |
| 创建新条目 | 父目录 `w+x`。 |
| 原子替换文件 | 文件 `w`，以及实际替换涉及的父目录 `w+x`。 |

`write`、`edit` 通过临时文件及原子替换更新内容，`create` 在目标不存在时发布新文件。直接挂载的单个文件保留其虚拟入口，底层源父目录由发布端检查；合成目录的 `0555` 不会单独阻止已挂载文件写入。`append` 修改已有文件内容，不创建兄弟条目。

**实际访问同时受发布端权限、接收端账号授权、可选 WAG 范围和口令锁约束。** 任一层拒绝，操作就不会继续。发布端使用本机身份检查来源；接收端按远端账号检查授权，两者不共享操作系统 UID/GID。远程 `stat`、`ls` 中的 `mode` 表示当前访问者可用权限与发布端模式的交集；原始所有者、组和其他人的策略模式在访问管理页面中查看。

接收端的路径策略可由后代继承，也可以在具体文件上覆盖。子路径 `chmod` 的组权限位同时限制从祖先继承的命名共享权限；因此对子文件收紧权限会立即限制已有目录共享。再次明确 `share` 可以在该节点恢复指定用户的授权。所有操作仍要穿过可访问的祖先，并满足其口令锁。

```text
chmod {"path":"/_users/<owner>/light/notes","mode":"0750","group":["alice"]}
chmod {"path":"/_users/<owner>/light/tools/build","mode":"0500"}
```

这些命令生成具体的人工确认链接，由所有者批准。`0500` 文件可读、可执行；`0400` 文件可读、不可执行。调整权限或撤销共享后，现有会话的下一次操作使用新权限。

## 旧权限的安全迁移

权限存储格式升级为 schema 2，同时读取 schema 1。加载旧文件不会清空策略、共享记录或口令锁。下一次正常的权限变更会原子写入新格式，并保留未修改规则的权限版本。

旧设计把目录查找与工具调用共用 `x`，工具调用还要求 `w`。因此旧的 `r-x` 不能自动解释为文件执行授权。升级后的处理如下：

| 原有状态 | 升级后的行为 |
| --- | --- |
| 没有显式访问策略 | 默认所有者 `0700` 继续可用，不要求所有设备重新授权。 |
| 旧显式 mode 或旧共享 grant | 保留读取、写入、目录查找等原有范围，但不贡献文件执行权限。 |
| 新的 `chmod`，明确提供 mode | 对该路径采用新的文件 `x` 语义，并清除该路径自身的旧只读标志。 |
| 新的 `share` | 仅对本次明确授予的命名共享采用新语义。 |
| 仅修改组、口令或可见性 | 不会把旧 `x` 自动升级为文件执行权限。 |

旧的 `read_only` 仅作为磁盘迁移限制保留，不再是新配置或命令参数。祖先旧只读规则仍限制写入，直到在该原路径重新设置权限；明确的新 `chmod` 或 `share` 可以单独恢复所授权的文件执行。未升级的旧共享不会因重启而恢复执行。

部署需要配套更新 Meter、接收端和发布端。先部署能识别 `exec` 和新权限格式的 Meter，再启用使用新命令的接收端与发布端；版本切换期间对无法识别的新操作应保持拒绝。新格式一旦写入，旧 Meter 不支持读取；不要直接回退旧二进制或删除权限文件来绕过迁移。旧 WAG 配置中的 `call` 也需按实际可执行文件重新设置，详见 [WAG 授权](workload-authorization.md)。

## 分享一个目录或文件

分享请求必须明确资源、接收人和权限。下面的命令请求把 `light` 设备上的 `/notes` 以读取和查找权限共享给 `alice`，有效期为批准后的 7 天：

```text
share {"path":"/_users/<owner>/light/notes","user":"alice","permissions":"r-x","expires_in":604800}
```

服务器会返回类似结果；其中 ID、URL 和时间由服务器生成：

```json
{
  "status": "human_action_required",
  "action_id": "服务器生成的动作ID",
  "url": "https://mcp.example.com/_/actions/服务器生成的动作ID",
  "expires_at": 1800000000,
  "summary": "将指定资源授权给 alice"
}
```

所有者打开链接后，可以核对资源路径、设备、接收人、权限和有效期。确认成功后，`alice` 可以使用明确指定设备的路径：

```text
ls /_users/lightjunction/~light/notes
read /_users/lightjunction/~light/notes/readme.txt
```

只共享一个文件时，将 `path` 改为文件的完整挂载路径。接收人将得到通往该文件的路径，不会因此得到同目录其他文件的访问权。 如果只希望读取普通文件，使用 `r--`；`r-x` 包含执行位，目录下可执行文件也可能获得执行授权。只授予执行可用 `--x`，此时不授予读取文件内容的权限。

`permissions` 可以使用 `r-x`、`rwx` 等形式，也可以使用 `1` 至 `7` 的单个八进制数字。`expires_in` 单位为秒；省略或设置为 `0` 表示持续到撤销，最长的有限有效期为一年。

撤销授权同样通过人确认：

```text
access {"kind":"revoke","path":"/_users/<owner>/light/notes","user":"alice"}
```

## 分享原生文件与目录

发布端、接收端和 Meter 都要支持文件分享。网页端从“挂载资源”进入文件或目录的“权限”，选择“分享链接”。确认范围和有效期后，所有者在本站批准。打开“我的分享”可查看和撤销已发出的链接及跨站授权，撤销时设备可以离线。

| 访问方式 | 适用对象 | 可见范围 |
| --- | --- | --- |
| `unlisted` | 临时交付文件 | 持有链接的人均能访问，公开目录不会列出 |
| `public` | 发布资料 | 任何人都可在本站 `/mcp/_shares/` 找到并下载 |
| `user@relay` | 分享给另一中继的指定账号 | 仅该站验证过的接收账号可访问 |

在根 MCP shell 中，每次执行一条命令。例如把文件分享一天，或把一个目录公开一周。

```text
share {"path":"/_users/<owner>/light/transfers/report.pdf","visibility":"unlisted","expires_in":86400}
share {"path":"/_users/<owner>/light/Public","visibility":"public","expires_in":604800}
```

返回的第一个 URL 供所有者确认。批准页面会显示下载地址。发起者也可运行 `action 动作ID` 取得 `url` 和 `share_id`。保管好完整链接，转发链接会一并转交访问权。下载支持 GET、HEAD 和单段 Range，单个文件上限 8 GiB。访客不能通过下载链接取消授权。

```text
access {"kind":"revoke_link","path":"/_users/<owner>/light/transfers/report.pdf","share_id":"创建时返回的编号"}
```

上面的新分享默认有效 24 小时，有限授权最长一年。显式指定 `expires_in: 0` 表示持续到撤销。默认使用实时分享，授权绑定设备和挂载路径。用同名文件替换原文件后，链接会提供新内容。目录包含以后新增的可读子项。建议使用专门的发布目录。设备必须在线，文件下载流量计入资源所有者的账户，跨站调用还受接收站的常规用量策略约束。

公开页和下载链接只允许原生目录和普通非可执行文件。点号开头的路径、符号链接、嵌套挂载、被锁内容、网络资源和 MCP 工具均不提供。原生文件名相同不能证明内容不变。撤销或到期会拒绝新请求并在流式下载的后续权限检查时中止传输，已发送的字节不受影响。

### 离线文件快照

临时交付一份固定版本时，在“分享链接”中选择“离线快照”，或在命令中加 `"snapshot":true`。来源设备在批准时须在线。上传成功后，设备离线、原文件更新或删除都不会改变已发布的内容。存放副本的私有对象存储和原站中继仍需在线。

```text
share {"path":"/_users/<owner>/light/transfers/report.pdf","visibility":"unlisted","snapshot":true,"expires_in":86400}
share {"path":"/_users/<owner>/light/transfers/report.pdf","user":"alice@b.example","permissions":"r--","snapshot":true,"expires_in":3600}
```

每份快照限一个普通文件，最大 32 MiB。可选择 `public`、`unlisted`，或给跨站账号授予 `r--`。目录、覆盖和执行使用实时分享。审批成功后 `action ID` 返回 `snapshot` 和 `size`。上传失败不会发布链接，也不会改为实时分享。文件传入中继的流量按段计入账户，存储写入失败时已计入的流量仍会保留。下载也计入资源所有者的用量。

下载时中继复核授权、口令锁与文件权限，按 1 MiB 分块校验内容。撤销或到期后停止提供读取，后台删除副本并对失败的删除重试。已下载的文件由接收人保管。

## 跨中继指定账号分享

两站管理员需先配置相互信任。假设资源在 a.example，接收人在 b.example。接收人可在本站公开连接名供精确解析，也可以提供本站稳定的账号 ID。发起分享时，单文件用 `r--`，目录用 `r-x`。这两种授权只允许查找、列举、读文件和查询元数据。旧授权继续按原范围生效。

```text
share {"path":"/_users/<owner>/light/transfers/report.pdf","user":"alice@b.example","permissions":"r--","expires_in":86400}
share {"path":"/_users/<owner>/light/Public","user":"alice@b.example","permissions":"r-x","expires_in":604800}
```

所有者核对确认页上的站点和接收账号 ID 后批准。接收人在自己的中继执行下列命令。第一条列出本站配置的中继，第二条才会向对端查询当前账号收到的分享。可直接使用条目的 `path`，也可使用 `source` 中标明的具名路径。

```text
ls /_shared
ls /_shared/a.example
cd /_users/light@a.example/~light/Public
ls
read guide.txt
```

每次操作都回到来源站核对当前权限。跨站不支持二次转发授权和 WAG。大文件使用 `read` 的 `offset` 与 `limit` 分段读取，每次上限 256 KiB，二进制内容使用 `encoding: "base64"`。原站可以按分享 ID 撤销，也可以按接收人撤销对应的授权。

```text
access {"kind":"revoke","path":"/_users/<owner>/light/Public","user":"alice@b.example"}
```

### 覆盖单个文件或执行固定程序

所有者在“权限”中选择“跨站写入或执行”，或对一个明确挂载的路径提交申请。确认页列出接收站点、账号 ID、操作和有效期。同一接收人和同一路径的新授权会替换旧授权。对方获得的路径以审批结果为准。

```text
share {"path":"/_users/<owner>/light/docs/note.txt","user":"alice@b.example","permissions":"rw-","expires_in":3600}
share {"path":"/_users/<owner>/light/report-status","user":"alice@b.example","permissions":"--x","expires_in":600}
```

接收人在 b.example 上可以分别运行以下命令。示例假设来源账号为 `light`。

```text
write {"path":"/_users/light@a.example/~light/docs/note.txt","text":"已收到"}
exec /_users/light@a.example/~light/report-status {}
```

- `rw-` 可读取并原子替换一个已有普通文件。每次最多 256 KiB，内容选用 `text` 或 `base64`。该授权无法新建、追加、删除文件或执行程序。仅授权可被完整覆盖的文件。
- `--x` 允许重复执行一个直接挂载的 Linux 或 Android ELF 程序，文件最大 64 MiB。通过 shell 申请时，发布端计算 SHA-256 供所有者核对。网页申请需填写可信的摘要。调用方不能添加参数、环境变量或标准输入。工作目录为 `/`，运行超时为 3 秒。发布端以自身的系统权限执行，接收人能看到程序输出。只授权行为明确、输出不含隐私的程序。程序内容改变后需再次批准。
- 授权只对指定账号和精确路径生效。目录的 `r-x` 仅用于浏览。撤销会阻止后续操作，已经覆盖的内容和执行产生的影响会保留。

### 管理员配置

两个中继都应把 `/mcp/_shares/` 及其子路径转发给本站 ssmcpd，包括使用 `/ssmcp` 登录前缀的网站。Meter 的 `/internal/shares` 与其他内部路由只在回环地址提供。普通分享链接无需配置对端。应在反向代理和分析服务中关闭分享路径记录或对标识脱敏，禁用响应缓存。

跨站功能默认关闭。为每一对中继独立配置同一个高熵随机密钥，建议使用 32 个随机字节的十六进制表示。仅在双方 Meter 的私有服务环境中提供，勿写入仓库，也不要复用账号或发布令牌。a.example 的环境映射如下，值是环境变量名称。

```text
METER_SHARE_PEERS={"b.example":"SHARE_A_B"}
```

b.example 设置反向映射。两站均须另外设置 `SHARE_A_B` 并重启 Meter。非默认 HTTPS 端口需包含在站名中。

```text
METER_SHARE_PEERS={"a.example":"SHARE_A_B"}
```

服务之间使用 HTTPS 和逐请求 HMAC-SHA256 签名。每个对端只能证明自己站点上的账号身份。请只与信任其账号管理的站点配对。两站时钟差须在 15 秒内。私有 CA 可通过 `METER_SHARE_CA` 指向 PEM 文件。撤销已有授权后再解除站点配对，以免日后恢复信任时复用未过期的授权。首条有效签名请求会建立有上限的防重放记录。升级后权限存储含有效分享时，旧版 Meter 无法读取新增字段。

Cloudflare Worker 可以加入同一信任关系。把 Worker 的正式域名作为对端，并按 [Worker 联邦说明](https://github.com/LIghtJUNction/ssmcp-worker#4-与其他中继分享挂载资源) 配置。Worker 使用所有者的账号 ID，对外发出的分享由 `SSMCP_SHARE_GRANTS` 定义。撤销时移除对应项并重新部署。由 Meter 发出的授权可在“我的分享”中撤销。

### 配置 R2 或 S3

在来源站 Meter 的私有服务环境中设置以下变量。每个来源站选择一个私有桶，桶内使用 `ssmcp/v1/` 前缀。服务账号只需该前缀的 GetObject、PutObject 和 DeleteObject 权限。不要开放匿名桶访问。中继通过 HTTPS 进行 SigV4 签名请求，接收人只看到中继地址。

| 环境变量 | R2 示例 | S3 示例 |
| --- | --- | --- |
| `METER_SNAPSHOT_ENDPOINT` | `https://ACCOUNT_ID.r2.cloudflarestorage.com` | `https://s3.us-west-2.amazonaws.com` |
| `METER_SNAPSHOT_REGION` | `auto` | `us-west-2` |
| `METER_SNAPSHOT_BUCKET` | 私有桶名 | 私有桶名 |
| `METER_SNAPSHOT_ACCESS_KEY_ID` | R2 访问密钥 ID | AWS 访问密钥 ID |
| `METER_SNAPSHOT_SECRET_ACCESS_KEY` | R2 私有访问密钥 | AWS 私有访问密钥 |
| `METER_SNAPSHOT_SESSION_TOKEN` | 使用临时凭据时设置 | 使用临时凭据时设置 |

更新配置后重启 Meter。来源站的 Meter 需要能访问自己的 `POST /mcp/_shares/capture`。该接口只接受批准时签发的一次性取件凭证。私有 CA 可分别用 `METER_SNAPSHOT_CA` 和 `METER_SNAPSHOT_RELAY_CA` 指定对象存储与本站证书链的 PEM 文件。存储端点使用 HTTPS 根地址，桶名单独配置。切换端点或桶之前先撤销旧快照并等待清理，旧对象不会自动迁移。启用对象版本控制时需配置非当前版本的生命周期。

用隔离的两站测试检查实际行为。测试使用本机回环 TLS、临时目录和合成账号。

```sh
python3 tests/share-e2e.py --bin-dir target/debug --meter ../meter/target/debug/meter
python3 tests/snapshot-e2e.py --bin-dir target/debug --meter ../meter/target/debug/meter
```

## 口令锁

口令锁作用于资源已经具有的权限之上。访问者需要先拥有资源权限，再完成人工解锁。锁住目录时，其子项也受到该目录口令锁的保护。

设置口令时，agent 提交资源路径，服务器返回一个人工页面。口令由人直接在该页面输入：

```text
lock {"path":"/_users/<owner>/light/notes"}
```

浏览挂载页面会显示小锁或访问管理入口。所有者可以设置、修改、重置或移除口令锁；已获授权的访问者可以为发起请求的客户端解锁。口令不会出现在 MCP 请求参数、动作状态或 agent 收到的完成结果中。

| 操作 | 命令中的 `kind` | 人在页面上完成的内容 |
| --- | --- | --- |
| 设置口令 | `set_password` | 输入并确认新口令。 |
| 修改口令 | `change_password` | 输入当前口令，再输入并确认新口令。 |
| 重置口令 | `reset_password` | 所有者确认重置，再设置新口令。 |
| 移除口令锁 | `remove_password` | 所有者确认移除锁配置。 |
| 解锁 | `unlock` | 有资源权限的访问者输入口令。 |

```text
access {"kind":"change_password","path":"/_users/<owner>/light/notes"}
access {"kind":"reset_password","path":"/_users/<owner>/light/notes"}
access {"kind":"remove_password","path":"/_users/<owner>/light/notes"}
```

访问锁住的资源时，服务器也会自动返回解锁请求链接。完成解锁后，在原客户端重试刚才的操作即可。解锁状态绑定发起请求的账号、客户端授权、资源与锁版本，最长持续 30 分钟，并受客户端授权本身的有效期限制。

修改或重置口令会使旧的解锁状态失效。访问权限或共享发生变化后，客户端也应按服务器提示重新解锁。口令锁控制经 SSMCP 的访问，原文件继续由发布端文件系统保存。

## 公开或隐藏连接名

可见性只决定名字是否出现在用户列表中。公开连接名需要人确认：

```text
user {"visible":true}
```

隐藏连接名：

```text
user {"visible":false}
```

浏览挂载页面的“可见性”入口提供同样的操作。资源共享与口令设置分别管理，不会随着连接名公开而自动开放。

## 统一的人工操作入口

`human` 支持普通确认和选择题。agent 只描述问题与允许的选项，服务器保存该请求，并生成供人打开的页面。

```text
human {"kind":"confirm","question":"是否继续这次操作？"}
human {"kind":"choice","question":"本次使用哪个方案？","choices":["方案 A","方案 B"]}
```

普通确认或选择题会返回人的决定，后续操作仍需使用相应工具，并经过该操作自己的权限检查。资源共享、改权限和口令管理使用各自的动作类型，把具体资源与操作内容绑定在确认页面中。

用返回的动作 ID 查询结果：

```text
action 服务器返回的动作ID
```

状态可能为 `pending`、`completed`、`rejected` 或 `expired`。选择题完成后还会返回选中的选项；口令始终不会被返回。

每个请求在生成后 10 分钟过期，只能成功执行一次。页面要求登录对应账号；仅持有链接不会得到批准权限。批准时服务器会重新检查资源权限版本，以及共享接收人和组成员的身份。请求过期、权限发生变化或接收人发生变化时，应重新发起请求，由人核对新内容。

## 独立部署与页面地址

人工操作入口服从当前服务的登录与路径配置。独立 SSMCP 服务使用 `/_/actions/<ID>`；使用 `/ssmcp` OAuth 前缀的集成服务使用 `/ssmcp/_/actions/<ID>`。

例如，两个独立服务各自生成本站链接：

- `https://ssmcp.lmm.best/_/actions/<ID>`
- `https://api.lmm.best/ssmcp/_/actions/<ID>`

两个服务分别保存自己的权限、口令锁、人工请求和解锁状态。某个站点的登录、确认或解锁不会为另一个站点授予访问权。

账号、资源路径和客户端授权共同确定访问身份。重新登录、换客户端或切换站点，都不会复用另一个身份的目录会话或解锁状态。权限格式与文件系统协议的升级要求见上文迁移说明。

## 一个完整例子

下面的过程把一个目录共享给指定用户，再增加口令锁：

1. 发布端将 `/srv/notes` 挂载为 `/notes`，按需要设置目录和文件的权限位。
2. 所有者的 agent 执行 `share {"path":"/_users/<owner>/light/notes","user":"alice","permissions":"r-x","expires_in":604800}`，把返回链接交给所有者确认。
3. 所有者的 agent 执行 `lock {"path":"/_users/<owner>/light/notes"}`，所有者在第二个链接中设置口令。
4. `alice` 使用 `/_users/lightjunction/~light/notes` 访问。遇到锁时，由对应的人打开服务器返回的链接并输入口令，再由原客户端重试。
5. 所有者需要结束共享时，发起 `revoke` 并确认。接收人的后续操作随即重新检查授权。

这几步中的链接都是服务器生成的临时请求。agent 保留动作 ID 用于查询状态，口令输入始终留在人与本站页面之间。

## 测试用户、申请与邀请

同时更新账号中继的 SSMCPD 和 Meter 后，登录用户在 `/_users` 下可以看见 `@demo` 与 `@guest`。这两个名字没有登录凭据，也没有真实主机。目录和文件名公开，读取文件、执行工具需要授权。每个账号独立练习，测试授权最长 30 分钟，Meter 重启后清空。

### 先试一次授权和撤销

```text
ls /_users/@demo
request {"path":"/_users/@demo/hello.txt","permissions":"r--"}
```

打开返回的本站链接，以自己的账号确认练习。然后执行 `read /_users/@demo/hello.txt`。用 `access {"kind":"release","path":"/_users/@demo/hello.txt"}` 发起放弃授权，确认后在同一会话再次读取，结果应为拒绝。

还可以申请 `/_users/@demo/docs/example.txt`，或给 `/_users/@demo/bin/echo` 申请 `r-x`，确认后执行 `exec /_users/@demo/bin/echo {"text":"hello"}`。内置 echo 只回显文本，不启动系统进程。

### 由所有者决定共享哪些资源

`request` 向公开连接名的用户申请资源。下列三条命令分别指定一个文件、给出候选清单，或把选择权交给所有者。候选清单限同一设备内的 12 条路径，勾选的资源一起生效。空选不会授予设备根目录。所有者自由选择时，可以浏览设备并勾选，或直接填写具体路径。

```text
request {"path":"/_users/alice/~light/docs/a.txt","permissions":"r--"}
request {"path":"/_users/alice/~light","paths":["/docs/a.txt","/docs/b.txt"],"permissions":"r--"}
request {"path":"/_users/alice","select":true,"permissions":"r--"}
```

在挂载页面打开“协作”，或执行 `inbox` 查看待办。审批人须在本站登录并确认。申请人通过 `action ID` 获取获批的 `paths`。请求有效期为 10 分钟。授权默认持续 600 秒，真实用户的申请或邀请最长为 7 天。

### 邀请对方使用自己的设备

`invite` 由所有者确认后送达对方，接收人接受后才授予权限。原有 `share` 继续用于所有者直接授权。目录授权会覆盖子项。只想分享文件时写明完整文件路径，授予执行权限前请核对程序可执行的操作。

```text
invite {"path":"/_users/<owner>/light/docs/a.txt","user":"bob","permissions":"r--","expires_in":600}
cancel ID
access {"kind":"revoke","path":"/_users/<owner>/light/docs/a.txt","user":"bob"}
```

`cancel` 撤回尚未完成的申请或邀请。授权生效后，所有者使用 `revoke`，接收人使用 `release`。撤销会影响下一次访问，包括从已保存目录恢复的操作。已执行的命令和已取得的数据无法追回。其他独立授权或组权限仍可能允许访问。

测试用户只能验证本次邀请的精确路径，不获得账号、文件内容或终端。默认 `probe` 调用发布端的 `stat`。如需验证真实读取，在邀请中显式加入 `"read_sample":true`，使用无敏感内容、没有执行位的测试文件。确认后执行 `probe`，由中继请求首个字节并丢弃结果，只报告操作是否成功。

```text
invite {"path":"/_users/<owner>/light/docs/a.txt","user":"@demo","permissions":"r--","read_sample":true}
probe {"path":"/_users/<owner>/light/docs/a.txt","user":"@demo"}
access {"kind":"revoke","path":"/_users/<owner>/light/docs/a.txt","user":"@demo"}
```

## 团队目录

`/_teams` 只列出自己创建或加入的团队。团队文件由本站保管，不依赖个人设备在线。创建、添加成员、调整角色和移除成员都需要所有者确认。`reader` 可以浏览和读取，`writer` 还能建目录、创建文件、写入和追加文本。团队目录不执行程序。

```text
team {"kind":"create","team":"studio"}
team {"kind":"add","team":"studio","user":"bob","role":"writer"}
mkdir /_teams/studio/notes
create {"path":"/_teams/studio/notes/today.txt","text":"今天试一下协作"}
append {"path":"/_teams/studio/chat.log","text":"文件已更新"}
read /_teams/studio/chat.log
team {"kind":"remove","team":"studio","user":"bob"}
```

根目录的 `chat.log` 只能追加。服务器把发送人的账号名、时间和文本写成一行 JSON，单条消息最多 4096 字节。使用 `read` 返回的 `next_offset` 增量读取。每个团队最多 64 名额外成员，单个 UTF-8 文件上限 256 KiB，团队文件内容合计上限 1 MiB。达到上限会拒绝写入，不自动覆盖旧消息。

工作负载令牌不能办理协作申请、打开测试用户或访问团队目录。以上操作使用本站普通账号授权。

## 实现与验证依据

- 文件和目录的来源、模式上限及执行入口：[共享文件系统](../src/proxy/filesystem.rs)。
- 本机权限、无符号链接访问与原子写入：[NativeMount](../src/config/native.rs)。
- 规范化路径、接收端授权和会话绑定：[接收端文件操作](../src/tunnel/server/access.rs)。
- 隔离 TLS 回归：[resource-access-e2e.py](../tests/resource-access-e2e.py)，包含旧策略迁移、重启、精确执行权限、当前目录和公开透传拒绝。测试源码表示应覆盖的行为；部署验收应记录实际运行结果。
