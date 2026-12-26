# WAG 工作负载授权

SSMCP 通过 Meter 接收 Workload Authorization Grant（WAG）。已受信任平台上的工作负载用自己的身份换取短期 MCP 访问令牌。管理员配置平台信任和本地权限，工作负载不需要逐个注册 OAuth 客户端，也不获得资源所有者的管理身份。

本实现针对 **draft-carleton-workload-authz-grant-02**。该版本发布于 2026 年 11 月 2 日，是个人提交的 Internet-Draft，尚未成为 RFC，也不是已采纳的 OAuth 工作组规范。Anthropic 于 2026 年 12 月 8 日宣布产品支持；这些日期分别代表草案版本和产品公告。[草案状态](https://datatracker.ietf.org/doc/draft-carleton-workload-authz-grant/) · [Anthropic 公告](https://claude.com/resources/articles/workload-authorization-grant)

本页说明 SSMCP 与 Meter 的接入方式和实现边界。真实 Anthropic 组织的端到端互操作尚未验证；本地签名测试不能替代产品侧联调。

## 角色与访问流程

**Meter 是 OAuth 授权服务器（AS），ssmcpd 是 MCP 资源服务器（RS）。** 平台身份提供方签发 WAG；Meter 验证身份并决定权限；ssmcpd 在转发业务请求前重新查询当前授权。发布设备上的 ssmcp 执行已经获准的资源操作。

```mermaid
sequenceDiagram
    participant I as 工作负载身份提供方
    participant A as 工作负载客户端或代理
    participant M as Meter 授权服务器
    participant S as ssmcpd 资源服务器
    participant P as 发布设备
    I->>A: 签发 WAG 断言
    A->>M: assertion、resource、scope
    M->>M: 验签、策略匹配、原子重放检查
    M-->>A: 短期访问令牌
    A->>S: MCP 请求和访问令牌
    S->>M: 验证当前授权和具体操作
    M-->>S: 允许或拒绝
    S->>P: 转发获准的操作
    P-->>A: 经 ssmcpd 返回结果
```

WAG 证明工作负载的身份，不代表某位真人的同意。这里不把 WAG 转换为用户登录会话，不授予发布设备、修改资源权限或批准人工解锁的能力。原有 OAuth 用户流程保持独立。

## 启用前需要准备什么

管理员应先确认三个身份和两个地址：

| 配置对象 | 使用什么值 |
| --- | --- |
| 工作负载 issuer | 从可信管理员渠道确认的完整 HTTPS issuer URL |
| 工作负载 tenant / workspace | 平台实际签发的、需要精确匹配的声明值 |
| 本地 owner | 已有 Meter 账号的稳定 subject；不能填显示名称或任意 JWT 声明 |
| Meter issuer | 授权服务器元数据中的 issuer，作为 WAG 的 aud |
| MCP resource | 受保护资源元数据中的完整 resource URL |

owner 是现有资源和流量账户。GitHub 账号 subject 使用已有的正整数标识；OIDC 账号使用 Meter 已生成的 oidc- 标识。不要根据用户名自行生成一个新值，也不要把上游 sub 直接写入 owner。

部署还需要保持现有 Meter 与 ssmcpd 的签名、计量密钥配置一致，并配置 ssmcpd 使用 Meter。WAG 令牌在没有 Meter 的接收端上会被拒绝。Meter 继续监听回环地址，由部署中的 HTTPS 反向代理提供公开端点。

### 安装私有配置

1. 从 [配置示例](../examples/wag-providers.example.toml) 复制一份部署配置，替换所有演示值。示例中的 .test 域名、账号 42、租户、工作区和设备名称都只用于说明，注册默认禁用。
2. 将文件放到一个管理员控制的绝对路径，例如 /etc/meter/wag-providers.toml。文件必须是 **Meter 服务进程所有者持有、权限为 0600、只有一个硬链接的普通文件**；不使用符号链接。保护好父目录的写权限。
3. 在已有 Meter 主配置的顶层添加以下字段，不覆盖原有账号、密钥或账本设置。

```toml
wag_file = "/etc/meter/wag-providers.toml"
```

4. 确认信任来源、现有 owner 和所需资源后，将对应 provider 的 disabled 改为 false，再按现有部署方式加载加入 wag_file 的主配置。

未配置 wag_file 时，WAG 功能不启用。启用后，provider 文件在换票和授权检查时重新读取；对既有文件的策略更新不需要重启服务。建议先在同目录写完整的新文件，设置正确的所有者与权限，再原子替换，以免写入中的半个 TOML 暂时中断访问。无效或不可读的配置会使请求被拒绝。

### 配置可信公钥

每个 provider 必须且只能配置一个公钥来源：jwks_uri 或 jwks_file。jwks_uri 是管理员预先配置的 HTTPS 地址；jwks_file 是本地公开 JWK Set 文件的绝对路径，文件必须属于 Meter 服务用户或 root，不能允许组或其他用户写入，且不能是符号链接。

本实现不会从收到的 JWT 中选择公钥来源，也不会自动信任一个新 issuer。JWT 内嵌的 jwk、jku、x5u 等密钥提示不会被用于验证。若平台通过 OIDC discovery 公布 jwks_uri，管理员先确认 discovery 中的 issuer 与准备信任的值完全一致，再把核实后的公钥 URL 填入配置。配置中不保存平台签名私钥。

远程公钥缓存 300 秒；遇到未知 kid 时会尝试刷新，同一公钥来源两次刷新尝试至少间隔 10 秒。正常轮换应让平台在切换签名密钥前发布新公钥，并保留仍在有效期内的旧公钥。更换验证公钥与撤销已发访问令牌是两个不同操作。

## Provider 字段和匹配规则

| 字段 | 含义与要求 |
| --- | --- |
| id | 此部署中唯一且稳定的注册名称 |
| issuer | 完整 HTTPS URL，无 query 或 fragment；与 iss 精确匹配 |
| owner | 已有本地账号 subject，决定资源所属账号和流量归属 |
| resources | 允许访问的完整 MCP 根入口 URL 列表；必须属于部署的 public_url，没有通配符。文件路径不作为独立 MCP URL |
| jwks_uri / jwks_file | 可信 HTTPS 公钥地址或本地公开 JWK Set；二选一 |
| allowed_algorithms | 默认 ES256；可显式允许 RS256，必须与可信密钥类型匹配 |
| required_claims | 声明名到字符串值的映射；每一项都必须存在且完全相等 |
| aud_tenant | 可选的 AS 侧账号标识；配置后，断言必须包含相同的 aud_tenant |
| disabled | 立即阻止该注册下后续授权；默认 false |
| denied_subjects | 拒绝的完整 sub 列表；只影响所列主体 |
| max_assertion_lifetime_seconds | exp − iat 的上限，默认 600 秒，可设为 1–3600 秒 |
| access_token_lifetime_seconds | 访问令牌有效期上限，默认 300 秒，可设为 1–3600 秒；实际不超过断言剩余寿命 |
| permissions | 设备、虚拟路径和操作组成的明确允许列表 |

tenant 表示身份提供方的租户；aud_tenant 表示目标授权服务器内的账号，两者不能互相替代。required_claims 可以进一步限定 workspace 等平台已公开的字符串声明。不要使用 nickname 判断身份或权限。

required_claims 用于额外声明，不接受 iss、sub、aud、exp、iat、nbf、jti、scope、nickname 或 aud_tenant 这些受专门处理的字段。若需要按平台的工作负载标识收窄策略，可以匹配该平台公开的 agent_id 声明；禁用某个完整 sub 使用 denied_subjects。

共享 issuer 的多租户必须配置能区分租户的声明。若多个注册共享 issuer，其匹配条件必须互斥；服务会拒绝可能同时匹配一个断言的注册组合。对于每客户独立的 issuer，可以通过完整 issuer 识别客户，再按需要增加 workspace 等约束。

每个注册在自己的命名空间内解释 sub 和 jti。不同租户相同的 sub 不会合并成一个主体，不同租户相同的 jti 也不会误判为同一断言。上游应保证 sub 稳定且不重新分配；SSMCP 无法检测受信任平台是否在其内部错误复用了身份。

### 设备与路径权限

SSMCP 对外只提供一个 `shell`。文件树的节点只有文件和目录，权限用四位八进制 `mode` 表示；MCP 工具是可执行文件，技能是普通目录。工作负载在根 MCP 入口中发送文件路径，例如 `exec /_users/<owner>/build-host/tools/build {"target":"test"}`（旧 `/_users/<owner>/...` 已弃用）。底层 MCP 连接由发布端内部处理，没有公开的原始子 MCP 透传入口。

`permissions` 中的 `device` 是 owner 名下的确切发布设备名；`path` 是该设备上的虚拟文件路径。例如，对 `/_users/<owner>/docs-host/docs/reference` 的授权写成 `device = "docs-host"`、`path = "/docs/reference"`。`resources` 使用受保护资源元数据提供的根入口 URL，例如 `https://mcp.example.test/mcp`。

路径授权覆盖该路径及其后代，并按完整路径段匹配。`/docs` 不会匹配 `/docs-private`。路径不允许 `..`、空路径段或反斜杠。祖先目录仅提供 `list`、`inspect`、`traverse` 导航能力，目录结果继续按子项权限过滤，不因此授予祖先文件的读取或执行权限。

| 操作 | 授予的能力及文件系统约束 |
| --- | --- |
| `list` | 列举获准目录中的可见项目；目录需要 `r+x`。 |
| `inspect` | 查看获准节点的元数据。没有文件 `r` 时不返回其描述和输入输出 schema。 |
| `traverse` | 进入或穿过目录；路径中的目录需要 `x`。 |
| `read` | 读取文件内容，包括 MCP 可执行文件的 JSON 参数说明；文件需要 `r`。 |
| `write` | 修改已有文件内容；文件需要 `w`。原子替换还检查实际参与替换的父目录。 |
| `create` | 在已获准的父目录中创建条目；父目录需要 `w+x`。 |
| `exec` | 执行指定文件；文件需要 `x`，不要求文件 `w` 或 `r`。 |

**实际访问是发布端模式、接收端账号 ACL 和 WAG 路径/操作范围的交集。** 每一级祖先的查找权限与口令锁仍生效。WAG 不会自动创建人工解锁动作，也不能管理 owner 的资源授权；确需人工批准的操作继续走独立的用户流程。

下面只给一个可执行文件授予执行操作：

```toml
[[providers.permissions]]
device = "build-host"
path = "/tools/build"
operations = ["exec"]
```

该授权不包含读取参数说明或执行 `/tools/clean` 等兄弟文件的能力。请求时使用 `exec /_users/<owner>/build-host/tools/build {"target":"test"}`，不需要先选择 MCP。目录导航不会扩大授权；`resume` 恢复保存的 cwd/root 后，实际文件路径仍重新检查。

`exec` 的边界是可执行文件本身。向通用 shell 程序授予执行权限，会授予该程序根据自身权限能够提供的能力。SSMCP 不解析命令参数或程序行为来建立额外的操作系统沙箱；需要更小的执行范围时，应发布职责明确、能力有限的程序。

### 旧授权迁移

旧 WAG 配置中的 `call` 不再是有效操作。管理员应先确认原端点实际需要开放的工具，再把策略写成具体可执行文件的 `exec` 授权；不要把旧端点的授权自动扩展为整个目录的执行权限。修改权限会改变策略指纹，工作负载需要以新断言换票。

接收端账号权限也采用新的文件 `x` 语义。旧显式策略和共享记录保留目录查找能力，但不会自动增加文件执行权限；所有者需要通过明确的 `chmod` 或 `share` 恢复相应授权。无显式策略的默认所有者权限保持可用。旧 `read_only` 仅作为存储迁移限制保留，不再是新配置参数；详细步骤见 [权限迁移](access.md#旧权限的安全迁移)。

升级应配套更新 Meter、接收端与发布端。先部署能识别 `exec` 和 schema 2 的 Meter，再启用新文件系统协议；不要删除原有策略或重放记录来处理版本切换。

## 发现与换票

客户端先读取 MCP 受保护资源元数据，再获取对应的授权服务器元数据。启用 WAG 的元数据同时声明以下两项；原有 OAuth 授权类型可以与它们并存。

```json
{
  "grant_types_supported": [
    "urn:ietf:params:oauth:grant-type:jwt-bearer"
  ],
  "authorization_grant_profiles_supported": [
    "urn:ietf:params:oauth:grant-profile:wag"
  ]
}
```

使用元数据返回的 token_endpoint 和 issuer，不根据 MCP URL 猜测。一般部署的换票路径为 /oauth/token；配置了其他公开 issuer 路径的部署，应以实际元数据为准。WAG 的 aud 是授权服务器 issuer，resource 则是要访问的 MCP 端点，两者用途不同。

### 断言校验

Meter 要求 WAG 类型的签名 JWT，规范 typ 为 oauth-wag+jwt；断言必须有 iss、sub、aud、exp、iat 和非空 jti。aud 必须是当前 Meter issuer 的单个值，可以是字符串或单元素数组，不能在多个受众中仅包含正确值。

实现检查签名算法和可信密钥、已注册 issuer、租户和其他必需声明、有效期、可选 nbf、resource 及本地权限；过期断言直接拒绝。iat 和 nbf 的未来时钟偏差最多容许 30 秒。普通 ID token 不会因为签名正确就成为 WAG。

token 请求通过 application/x-www-form-urlencoded 提交，无需逐 Agent 的 client_id 或 client_secret。resource 必须显式提供且与注册允许值完全一致；scope 只支持 mcp，省略时使用 mcp。若 JWT 自带 scope，它必须允许 mcp；其中出现其他值不会扩大本地权限。

以下地址是演示值。假设客户端已从平台取得有效的紧凑 JWT，并将其作为无额外换行的内容写入私有文件，可以发出：

```sh
umask 077
curl --fail-with-body --silent --show-error \
  'https://mcp.example.test/oauth/token' \
  -H 'Content-Type: application/x-www-form-urlencoded' \
  --data-urlencode 'grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer' \
  --data-urlencode 'assertion@/run/agent/wag.jwt' \
  --data-urlencode 'resource=https://mcp.example.test/mcp' \
  --data-urlencode 'scope=mcp' \
  --output /run/agent/wag-token.json
```

成功响应包含 access_token、token_type = Bearer、expires_in 和 scope = mcp，不包含 refresh_token。客户端仅把访问令牌发送到对应 MCP 资源；WAG 断言用于向 Meter 换票。访问令牌对 resource 精确绑定，签给一个 MCP 端点的令牌不能切换到另一个端点。

## 续期、会话与撤销

**续期使用新的 WAG 断言，不使用 refresh token。** 同一工作负载在相同 resource 和相同授权策略下换取新访问令牌后，可以继续使用原 MCP session，以及保存的目录 cwd/root 上下文。接收端使用 Meter 验证后提供的稳定会话身份；请求方不能通过自报头部选择其他工作负载的身份。

稳定会话身份同时受 principal、resource 和策略指纹约束。不同主体、租户、资源或授权策略不能共享会话；新请求仍必须携带未过期且未被禁用的访问令牌。没有有效凭证时，已知 session ID 也不能继续访问。 `chroot` 只能收窄当前会话；`resume` 只能借用相同根或其子根的上下文，不能扩大范围或进入另一分支。恢复操作不重新绑定原 MCP 会话。

身份粒度由上游 sub 决定。同一个 Agent 的多个线程、运行实例或平台会话可能使用相同 sub，因此不应把它们宣传为不同的身份。需要按实例独立授权时，由身份提供方为各实例分配不同且不可复用的 sub。

### 禁用主体和修改策略

把某个完整 sub 加入对应注册的 denied_subjects，可以拒绝该主体的后续请求而不使同注册下其他主体失效。disabled = true 则禁用整个注册。issuer、资源范围、权限或其他授权配置改变后，旧策略下签发的访问令牌失效，需要重新换票。

禁用和 denylist 是当前策略条件；解除禁用后，尚未到期且仍匹配当前策略的旧令牌可能再次有效。不要把短暂切换 disabled 当作不可逆的凭证销毁。永久停用的主体应继续保留在拒绝列表中。

ssmcpd 在后续请求和后续计量流分块重新检查授权。撤销不杀死已经启动的进程，也不撤销已经完成的程序效果。若执行已开始而输出因过期或撤销中断，应先确认实际结果，再决定是否重试；SSMCP 不自动重放 exec。

### 文件传输票

WAG 文件传输票与创建它的原始访问令牌绑定。响应通过 requires_authorization = true 表明下载、上传或其他传输请求需要携带该原始 Bearer 令牌；响应不会把令牌写进 URL 或返回给调用方。

只有 URL、使用另一 Agent 的令牌、缺少 Authorization 或发送多个 Authorization 头都会被拒绝。同一 Agent 换到新访问令牌后，也需要重新申请传输票；MCP 会话的续期规则不会延长既有传输票。每次使用票仍检查授权、访问策略和发布者连接。

### 持久状态

Meter 在现有 state_dir 中持久保存已消费的 jti 和有效授权记录，并使用既有单写者租约。并发兑换同一断言只能成功一次，正常重启不会清空重放记录。访问令牌本身不写入这份状态，记录中保存其哈希。

不要通过删除或回滚 wag-state.json 来处理换票错误；这会破坏已经消费过的断言记录。多个 Meter 进程不能各用独立状态来宣称集群范围的单次使用保护。状态写入失败或容量不可用时，服务拒绝新的兑换，不通过丢弃仍有效的重放记录继续放行。

## Anthropic 产品接入边界

Claude Managed Agents 官方接收端文档描述了每客户独立的 issuer、当前 ES256 签名、最长 45 秒的 WAG 断言，以及 workspace、agent_id 和可选 aud_tenant。配置时使用平台实际返回的 issuer，并从它的可信 discovery 核实公钥地址。这里的访问令牌仍被限制为断言剩余寿命，因此客户端必须能够及时重新换票。[Managed Agents 接收端文档](https://platform.claude.com/docs/en/managed-agents/accept-workload-authorization-grants)

面向本实现创建平台 WAG credential 时，scope 使用 mcp，mcp_server_url 使用实际 MCP resource。若管理员配置了 aud_tenant，credential 必须提供相同值；不要直接照搬其他业务系统示例中的 tickets:read 等 scope。

**Claude Tag 的联邦身份令牌与严格 WAG 配置不能直接等同。** Tag 官方文档使用共享 issuer 和组织 subject/tenant 校验，令牌寿命、声明格式及直接网关场景的重放语义与 Managed Agents 不同。Tag 页面也说明存在与草案不同之处。本实现没有通过放松所有 WAG 类型校验来隐式兼容 Tag，也没有宣称完成 Tag 实际互操作。[Tag 令牌参考](https://claude.com/docs/claude-tag/admins/federated-access/token-reference) · [Tag 授权服务器接入](https://claude.com/docs/claude-tag/admins/federated-access/authorization-server)

## 部署验收与排查

仓库中的 `tests/wag-e2e.py` 使用 Python 标准库、OpenSSL 和三个真实可执行程序，创建独立账号、签名密钥、TLS 服务与挂载资源，并在结束时清理临时状态。分别构建 SSMCP 和 Meter 后，把下面的路径替换为实际产物即可运行：

```sh
python3 tests/wag-e2e.py \
  --ssmcp /path/to/ssmcp \
  --ssmcpd /path/to/ssmcpd \
  --meter /path/to/meter
```

账号权限、人工确认和旧授权迁移回归可使用相同的三个参数运行 [resource-access-e2e.py](../tests/resource-access-e2e.py)。[WAG 验证记录](validation/wag-2026-12-09.json) 是此前协议的历史运行记录，不能代替本次文件系统与 `exec` 迁移的验收。当前测试源码覆盖精确文件执行、执行与读取分离、关闭原始 MCP 入口、会话续期和实时撤销；部署时应记录当前版本的实际运行结果。

使用隔离的测试资源验证以下边界，再接入正式业务：

1. 两个未预注册 sub 都能按相同平台策略换票，并分别留下身份关联；不需要创建 OAuth 客户端。
2. 已授权文件按范围可读或可执行；仅有 `exec` 时可执行但不能读取描述，兄弟工具、其他设备和未授权操作被拒绝；目录不暴露未经允许的子项。
3. 错误 issuer、tenant、workspace、受众、过期时间、签名和重复 jti 被拒绝；JWT 中的外来公钥 URL 不产生可信来源。
4. A 的 token 不能使用 B 的 session/context；同一主体的新合法 token 在相同 resource 和策略下可继续原会话。
5. WAG 传输票要求创建票的原 bearer；无头和另一主体的 bearer 被拒绝。
6. 禁用 A 后，A 后续请求失败，B 仍可访问；服务重启后，同一断言仍不能再次兑换。

| 现象 | 首先检查 |
| --- | --- |
| 元数据没有 WAG profile | 正在读取的 AS 是否为当前 Meter issuer，wag_file 是否已加载 |
| invalid_grant | issuer/声明是否精确匹配，JWT 类型、签名、时间和 jti 是否有效 |
| invalid_target | resource 是否显式提供、在注册中列出，并与实际 MCP URL 一致 |
| invalid_scope | 请求 scope 是否为 mcp；JWT 中的 scope 是否包含 mcp |
| 配置更新后暂时不可用 | 文件所有者、0600、单硬链接、TOML 结构和互斥匹配条件 |
| 未知 kid 兑换失败 | 公钥是否已发布、可信 URL 是否可达、是否刚触发刷新限速 |
| 换票成功但文件执行失败 | owner 是否为已有可用账号，是否授权确切文件的 exec，发布端模式与原有 ACL 是否允许 x |
| 会话恢复被拒绝 | 主体、resource 或策略是否变化；新 token 是否有效；保存 root 是否超出当前 root |
| 传输 URL 拒绝新 token | 重新申请传输票；原票不随 MCP 会话续期 |

诊断时记录注册、工作负载主体、资源、操作和授权结果，不记录 WAG 原文、访问令牌或 Authorization 头。错误信息和测试记录应区分协议校验失败、权限拒绝、设备离线与真实业务执行失败。

## 实现与验证依据

- [接收端文件授权](../src/tunnel/server/access.rs)：规范化叶路径、当前目录与根约束、公开 shell 和每次操作的权限检查。
- [发布端文件系统](../src/proxy/filesystem.rs)：节点类型、模式上限、文件读写与执行。
- [WAG TLS 回归](../tests/wag-e2e.py)：签名换票、资源绑定、精确文件操作、会话、传输票及撤销边界。
- [权限 TLS 回归](../tests/resource-access-e2e.py)：旧显式权限安全迁移、人工确认、目录上下文和重启后的授权状态。

## 规范与官方资料

- [WAG 草案 v02](https://datatracker.ietf.org/doc/html/draft-carleton-workload-authz-grant-02)：身份、JWT 配置、注册命名空间和授权服务器元数据。
- [RFC 7523](https://www.rfc-editor.org/rfc/rfc7523)：JWT bearer authorization grant。
- [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707)：resource 参数。
- [RFC 8414](https://www.rfc-editor.org/rfc/rfc8414)：OAuth 授权服务器元数据。
- [Claude Managed Agents WAG 设置](https://platform.claude.com/docs/en/managed-agents/workload-authorization-grants)及[接收端要求](https://platform.claude.com/docs/en/managed-agents/accept-workload-authorization-grants)。
- [Claude Tag 身份令牌](https://claude.com/docs/claude-tag/admins/federated-access/token-reference)及[授权服务器设置](https://claude.com/docs/claude-tag/admins/federated-access/authorization-server)。

草案要求必需的 jti，但 v02 仍把强制单次使用列为开放问题。本实现选择持久化拒绝重放；同时提供本地 ACL 求交、实时策略检查和会话隔离。这些是 SSMCP/Meter 的实现策略，不应全部写成 WAG 草案本身已经保证的性质。
