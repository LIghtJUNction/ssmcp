# 面向智能体的 MCP 安全网关设计与实现

**lightjunction　·　开源论文正式版 v1.1　·　2026-12-17　·　45 页**

独立复现补充批次：[2026-12-21 证据目录](reproductions/2026-12-21/) · [补充说明](../docs/release-notes-paper-reproduction-20261221.md) · [GitHub Release paper-v1.1.1](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1.1)

[阅读 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1/ssmcp-paper.pdf) · [固定版本](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1) · [正文源码](ssmcp-paper.md) · [复核记录](review.md) · [BibTeX](citation.bib) · [CC BY 4.0](LICENSE)

[从空目录复现实验](#从空目录复现实验) · [复算原始数据](#离线复算-e4-至-e7) · [在线读回两个版本](#在线读回两个版本) · [复现历史批次](#复现历史批次)

SSMCP 是一个私有 MCP 网关，只负责把用户选定的资源挂载到统一的访问路径下。以实验室为例，智能体可以先选设备，再读取文件、查询测点或运行检查。已有 Linux 脚本还可以通过 mcpfs 访问这些挂载项。

![图 6.1　SSMCP 的设备发布与请求转发](figures/arch.svg)

## 为什么查不到记录时不能立即重试？

假设晚班向巡检文件追加 I02，成功回执丢失。重新查看时只有早班的 I01。第一次请求若已丢弃，补写刚好能补齐。第一次请求若仍在排队，同样的操作就会让一次检查留下两条记录。

![图 1.2　首次读数相同的两种情况](figures/same-read.svg)

| 阅读问题 | 正文位置 |
| --- | --- |
| 如何从巡检任务推导安全约束 | 第 1 至 5 章，含 5 类损失、7 项危险、10 项不安全控制行为和 14 条约束 |
| 如何从路径找到设备、私有服务和工具 | 第 6 章，附 SSMCP shell 和 mcpfs 两种访问示例 |
| 同一文件刷新与独立命令重发有什么差别 | 第 7.8 与 8.6 节 |
| 何时再读一次，怎样识别同号多条或结论冲突 | 第 8.8 至 8.11 节 |
| 同名路径实际连接哪个站点 | 第 8.12 节，含 180 次本机访问的耗时分布 |
| 如何核对开发机与手机上的报告 | 第 9 章，兼论批量统计与人工交班 |

## 八组证据

| 批次 | 对象 | 已记录的观察 |
| --- | --- | --- |
| [E0](validation.json) | [0.12.19](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662) | 30 项单元测试通过，1 项忽略，4 组集成夹具通过 |
| [E1](../docs/validation/mcpfs-2026-12-08.json) | [0.13.4](https://github.com/LIghtJUNction/ssmcp/tree/5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef) | 111 项库级测试通过，1 项忽略。真实 FUSE/TLS 检查包括会话恢复、双向移交和退出清理 |
| [E2](../docs/validation/wag-2026-12-09.json) | [SSMCP 0.14.1](https://github.com/LIghtJUNction/ssmcp/tree/b803f54e04dd9e8a75b5a538bca3042a5ccf48e9) 与 [Meter 0.1.0](https://github.com/LIghtJUNction/meter/tree/f1132f4fc063e3f76a7fb50007fa5055ac16bbb1) | WAG -02 隔离联动 16 组、资源访问 14 组通过。未接入真实平台凭据 |
| [E3](relay-validation.json) | 0.20.1 与 0.20.2 候选构建 | 三个回环中继中，首个离线或停机时其余两个可完成新调用。没有迁移在途操作 |
| [E4](append-validation.json) | [0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2) | 4 项 FUSE 适配器单测通过。另用 6 个场景、4 种调用方策略各重复 3 次，共 72 次文件实验 |
| [E5](trials.json) | 0.27.2 | 5 种事件次序、4 条规则共 60 次。两种补读规则各执行 15 次，均恰好新增一条记录，读取次数分别为 24 和 21 |
| [E6](identity.json) | 0.27.2 | 45 次记录识别试验。按相同输入配对后，15 对最终文件一致，6 对交班决定不同 |
| [E7](mounts.json) | 0.27.2 | 180 次本机调用均返回所选站点标记。文件读取、资源读取、工具调用的耗时中位数依次为 3.78、39.72 和 37.16 毫秒 |

![图 8.6　含进程启动的本机命令计时](figures/e7.svg)

E0 至 E4 沿用原归档。E5、E6 使用调用方的规则和合成文件，通知由试验程序控制。E7 使用本机单次命令，计时不含广域网和中继。各组的计数单位不同。恢复策略由调用方实现，SSMCP 不会替业务方认定某项检查已经完成。

## 2026-12-21 独立复跑批次

在相同的 SSMCP 0.27.2 Linux x86_64 客户端上，另行执行并逐轮保存了 E4–E7 的原始 JSON。新批次与 paper-v1.1 原始归档分开保存，不能把它们合并成单一统计批次。

| 实验 | 逐次记录 | 结果 |
| --- | --- | --- |
| E4 | 72 条 | 6 场景 × 4 策略 × 3 轮，全部与原归档对应格一致 |
| E5 | 60 条 | 两种补读规则仍分别读取 24 次和 21 次 |
| E6 | 45 条 | 15 对最终文件逐字节一致，6 对处置决定不同 |
| E7 | 180 条 | 180/180 返回选定站点标识 |

E7 新批次中位数为 3.6554465 ms（原生文件读取）、35.163701 ms（MCP 资源读取）和 36.050883 ms（MCP 工具调用）。该计时包含独立 CLI 进程启动，数值只适用于本机和合成站点夹具。记录、哈希和检查程序见 paper/reproductions/2026-12-21/；在仓库根目录执行 python3 paper/check_reproduction_batch.py paper/reproductions/2026-12-21 可离线核验。

## 从空目录复现实验

**只核对 E4 至 E7 表格时，做到第一步即可。** 下载材料后，复算不需要账号、中继、SSMCP、Rust 工具链或 FUSE。另采一批数据才需要发行程序。两种操作都不会接触已发布的真实设备。在线复查另见[在线读回两个版本](#在线读回两个版本)。

| 材料 | 固定版本 | 用途 |
| --- | --- | --- |
| [公开实验材料](https://github.com/LIghtJUNction/ssmcp/tree/4a0a6748e57c06aa708b7b5bebbeb435e19ced87/paper) | `paper-v1.1` | 固定正文、原始 JSON 和验证程序。9 份 CSV 取自同版发行附件 |
| [复算入口](https://github.com/LIghtJUNction/ssmcp/blob/e872c6da8678ae509d7c54a9afed4237cd96ad56/paper/reproduce.py) | `e872c6d` | 发行后补充的脚本，单独下载。原始发行压缩包中没有该文件 |
| [被测程序源码](https://github.com/LIghtJUNction/ssmcp/tree/5f62c6e7e365cceba89f8727cbb5118e399748dd) | `v0.27.2` | 文件试验和模拟站点实测使用 Linux x86_64 发行程序 |

### 第一步　独立复算并比对原表

以下命令适用于带有 Python 3.11 或更高版本、curl、sha256sum 和 diff 的 Linux 终端。前三次下载需要联网，下载完成后可离线执行余下步骤。如果已有包含 [reproduce.py](reproduce.py) 的完整仓库，也可在仓库根目录直接执行 `python3 paper/reproduce.py`。每次默认新建结果目录。手动指定 `--out` 时请用尚不存在的路径。

~~~sh
(
set -eu
dir=$(mktemp -d)
printf 'Working directory %s\n' "$dir"
cd "$dir"
base=https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1
rev=e872c6da8678ae509d7c54a9afed4237cd96ad56
curl -fLsS "$base/ssmcp-paper-v1.1-source.zip" -o source.zip
curl -fLsS "$base/ssmcp-paper-v1.1-data.zip" -o data.zip
curl -fLsS "https://raw.githubusercontent.com/LIghtJUNction/ssmcp/$rev/paper/reproduce.py" -o reproduce.py
sha256sum -c - <<'SUMS'
a0b0ba3c08475f2dadda5f6bfa364ad492176c5176dbf071fdc4c4d4e632f61b  source.zip
a7778bea80b4ff85883a1d13b6cd93ac8ba6f433b5e9a1397466efee15fc702c  data.zip
246154530ac06b7f580a73466815a365578c683f037769e2c9610ea808d37a79  reproduce.py
SUMS
python3 -m zipfile -e source.zip .
python3 -m zipfile -e data.zip reference
mv reproduce.py paper/reproduce.py
python3 paper/reproduce.py --out check
diff -r reference check/archive
)
~~~

三份下载文件均应显示校验成功。脚本先核对固定清单中的源码、图表与 E0 至 E7 记录，再从四份 JSON 重新生成 9 份 CSV。看到 `9/9` 后，最后的 `diff` 应无输出且退出码为 0。它逐字节比较新表与独立下载的发行附件。CSV 保留 UTF-8 BOM、引号和换行，先比对再用电子表格软件打开。

以 E5 为例，打开 `check/archive/trials-raw.csv`，按规则分组，分别计数事件序列里的 `r0` 和 `r1`。两者相加，`after` 组有 24 次读取，`select` 组有 21 次。两组各 15 个文件都恰好新增一条记录。差别出在首读已找到目标而结束通知尚未到达的三次试验，条件补读省去了这三次重读。结束通知由实验程序提供。

### 第二步　重新采样

用 `cd` 进入第一步打印的 Working directory，或进入含脚本的仓库根目录。需要 Linux x86_64、`/usr/bin/python3` 和 tar，临时目录须允许运行程序。原测使用 Python 3.14.10。下列命令只提取客户端，既不安装服务也不更改默认配置。

```sh
(
  set -eu
  bin_dir=$(mktemp -d)
  trap 'rm -f -- "$bin_dir/cli.tar.gz" "$bin_dir/ssmcp" && rmdir -- "$bin_dir"' EXIT
  url=https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2
  curl -fLsS "$url/ssmcp-x86_64-unknown-linux-gnu.tar.gz" -o "$bin_dir/cli.tar.gz"
  echo "3db26ce63f91cdcaefe8ff082c70237213794b6c0a29978ff9070226e6f89a10  $bin_dir/cli.tar.gz" | sha256sum -c -
  tar -xzf "$bin_dir/cli.tar.gz" -C "$bin_dir" ssmcp
  python3 paper/reproduce.py --ssmcp "$bin_dir/ssmcp" --batches 5
)
```

脚本在启动前和结束时核对程序的 SHA-256，预期为 `81b065a60c339fd6d37dbd4216c77f2a5211248c371035046df8ec7f590c5333`。原版 E5、E6 将路径写死为 `/usr/bin/ssmcp`，复算入口只在临时副本里替换这一处路径。E7 在临时 PATH 中查找同一个程序。新结果写入脚本打印的独立目录。

| 结果位置 | 应当检查什么 |
| --- | --- |
| `archive/` | 9 份原测表与发行附件一致。E4 原档只保留每组三次一致后合并的 24 格，无法从中还原 72 条逐次轨迹 |
| `raw/` 与 `measured/` | E4 文件试验 72 次，E5 事件时序 60 次，E6 记录识别 45 次。三组共 7 份 CSV 应与原档一致。E4 的 4 项 FUSE 单元测试需[另行运行](#复现-e4) |
| `raw/mounts.json`、`raw/batch-2/` 至 `raw/batch-5/` | 每批独立预热。用种子 20261217 打乱每轮 6 个组合，检查 30 轮的操作顺序、站点、退出码和返回值。每批 180 次，五批共 900 次 |
| `medians.csv` | 首行数据是原测，其后每行是一批新测。三列依次为文件、资源、工具的本机耗时中位数，单位为 ms。计时含进程启动，具体数值随环境变化 |
| `examples/` 与 `controls.json` | 两个附加对照的配置、模拟服务、文件摘要和站点标记。对照单列，未计入 E4 至 E7 的次数 |

只想采一批时，省略 `--batches 5`。程序摘要不符时，请核对是否选成了其他架构、重新编译的版本或压缩包本身。若系统禁止从临时目录执行文件，请在允许执行的用户目录下解出已核验的客户端，用 `--ssmcp` 指定其路径。核验原始脚本时保留 Python 的断言检查。

### 检查权限和站点选择

**只读挂载是否真的拒绝追加？** 源文件 `note.txt` 的系统权限保持为 `0600`，初始内容是 `I01` 加一个 LF 换行。用同一挂载路径 `/note` 读取并尝试追加 `I02` 和一个 LF。挂载模式为 `0400` 时，读取成功，追加因权限不足退出，退出码为 1，源文件仍为 4 字节。仅将挂载改为 `0600`，相同请求成功，退出码为 0，文件变为 8 字节。每一步都对照本地字节与挂载读回值。可从[配置解析](../src/config.rs)、[写入检查](../src/proxy/shell.rs)和[本机权限判定](../src/config/native/permissions.rs)追踪执行过程。此项核对只覆盖这个文件入口。

**三次成功响应是否来自同一站？** 进入新测结果的 `examples/` 目录，以下命令中的 `SSMCP` 指向自行保留并校验过的客户端。第二步下载的临时程序会在该步骤结束时清理。若系统安装了相同版本，可先设置 `SSMCP=/usr/bin/ssmcp`。若只读结果，可直接查看上级目录的 `controls.json`。

~~~sh
for cfg in A.toml B.toml mixed.toml; do
  "$SSMCP" -F "$cfg" config validate
  "$SSMCP" -F "$cfg" shell 'read /snapshot.txt'
  "$SSMCP" -F "$cfg" shell 'read /station/reading'
  "$SSMCP" -F "$cfg" shell 'exec /station/status {}'
done
~~~

三份配置都应通过校验。按文件、资源、工具的顺序，前两组分别返回 A、A、A 和 B、B、B。混合配置保留 A 站文件，服务参数改为 B，结果是 A、B、B。九条操作的编号和结论都是 `I02/OK`。如果只看退出码或结论，值班员就会漏掉来源的变化。站点标记来自模拟服务，用于检验路由选择，不能充当设备身份证明。

### 在线读回两个版本

在线复查需要一台自己有权使用的设备、一份合成文件和一个获授权的 MCP 客户端。在发布设备上[安装客户端](../README.zh-CN.md#下载与安装)，记下 `ssmcp --version` 的输出。[实例首页](https://ssmcp.lmm.best/) · [中文指南](https://ssmcp.lmm.best/guide/zh) · [客户端接入](../README.zh-CN.md#让-ai-读到这个文件)。下面以临时目录和设备名 `lab` 为例。已有同名发布端时请换一个未占用的设备名。

1. 在发布设备的终端运行下面的命令。它会打印临时目录，创建只读挂载并在本机试读。把 `alice` 换成自己的连接名。首次连接须向运营方核对服务器指纹，按提示授权后保持前台运行。请使用单独的测试终端。

~~~sh
dir=$(mktemp -d) || exit 1
printf '%s\n' "$dir"
cd "$dir" || exit 1
printf 'I02,rev=1,ok\n' > record.txt
printf 'publisher_name = "lab"\n[mounts]\n"/record" = { source = "record.txt", mode = "0400" }\n' > config.toml
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /record'
wc -c record.txt
sha256sum record.txt
ssmcp -F ./config.toml alice@ssmcp.lmm.best
~~~

2. 在客户端添加 Streamable HTTP 地址 `https://ssmcp.lmm.best/mcp`，完成访问授权。在中继的 MCP `shell` 里依次运行下列命令，核对实际设备名。每次保存返回对象中解码后的 `text` 字段，保留一个末尾 LF，不要把整段 JSON 算入摘要。

~~~text
ls /_hosts
read /_hosts/lab/record
stat /_hosts/lab/record
read /_hosts/lab/record
~~~

3. 在发布设备的第二个终端进入第一步打印的临时目录，确认目录中的文件是刚才生成的测试记录。运行 `printf 'I02,rev=2,ok\n' > record.txt`，再执行 `wc -c record.txt` 和 `sha256sum record.txt`。在客户端重复第二步。用 `cmp` 或 SHA-256 将每次保存的返回值与对应版本逐字节比较。
4. 两个版本各 13 字节，SHA-256 前 12 位依次为 `3ce7fe919117` 和 `9dd439eebc72`。同一版本的两次读回均应与该版本的源文件相同。结束时用 Ctrl+C 停止临时发布，清理此次创建的配置和测试文本。在线读回与 E7 本机计时分别记录。

## 离线复算 E4 至 E7

如需逐条复算，直接在原版源码包根目录用 Python 3 运行以下命令，无须连接设备。可将输出与[发行附件](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1)中的九份 CSV 比对。

~~~sh
python3 paper/recheck_e4.py paper/append-validation.json --out results
python3 paper/check_trials.py results
python3 paper/check_mounts.py results
~~~

重新采样需在 Linux 上准备归档指定的 SSMCP 0.27.2 可执行文件。E5 和 E6 从 /usr/bin/ssmcp 读取并核对二进制摘要，E7 从 PATH 查找命令。使用独立目录，避免覆盖归档。不同环境的耗时会有差异。

~~~sh
mkdir -p samples
python3 paper/run_order_trials.py > samples/trials.json
python3 paper/run_identity_trials.py > samples/identity.json
python3 paper/run_mounts.py > samples/mounts.json
cp paper/check_trials.py paper/check_mounts.py samples/
python3 samples/check_trials.py samples/results
python3 samples/check_mounts.py samples/results
~~~

## 复现 E4

在 Linux 安装 [SSMCP 0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2)，在 [paper-v1.1 源码](https://github.com/LIghtJUNction/ssmcp/tree/paper-v1.1)根目录运行。脚本仅依赖 Python 标准库，逐次建立独立临时文件和挂载配置，执行离线 `shell` 命令。无需启动服务、登录或连接实际设备。

~~~sh
ssmcp --version
python3 paper/verify_append.py --ssmcp "$(command -v ssmcp)" --repeats 3 > e4-local.json
python3 paper/check_release.py --experiment e4-local.json
~~~

[实验程序](verify_append.py)控制投递时点和回执是否可见。试验结束后独立检查原有字节和新增内容。每种策略的汇总以六个场景为分母。相同场景的重复值须完全一致才能合并。P4 需要夹具提供的投递终态信息，不能将这种额外信息假定为所有线上调用都具备的能力。

同句柄行为由仓库中的 Rust 测试单独检查。安装项目编译依赖后执行以下命令，依赖齐全时可加 `--offline`。

~~~sh
cargo test --locked --lib client::mcpfs::fuse::tests:: -- --test-threads=1
~~~

## 复现历史批次

- **E0** 使用上表固定的源码。该提交还没有验证脚本，需将本版 [verify.py](verify.py) 放入对应源码的 `paper/`，再执行 `python3 paper/verify.py --target-dir target`。脚本默认把新结果写到临时目录，保留原记录。
- **E1** 在 0.13.4 固定提交上按 E1 记录的 `checks` 执行。真实挂载需要 Linux、可用的 `/dev/fuse` 与 `fusermount3`，将 `--bin-dir` 指向实际构建的 debug 目录。[mcpfs 上游](https://github.com/openai/mcpfs/tree/48b359f59fb58b7d679594d42dadaa205fd2e62c)按记录固定。
- **E2** 依据记录固定两个仓库的提交与依赖锁文件。按 `checks` 在对应仓库构建，以实际路径替换 `<bin>`，分别运行资源访问与 WAG 夹具。
- **E3** 两次均使用 [270ae5b 中的三中继脚本](https://github.com/LIghtJUNction/ssmcp/blob/270ae5b5a92efb813fa045fb9147694703e47ab7/tests/background-multi.py)及[配套脚本](https://github.com/LIghtJUNction/ssmcp/blob/270ae5b5a92efb813fa045fb9147694703e47ab7/tests/https-tunnel.py)。从 [c9bd78a](https://github.com/LIghtJUNction/ssmcp/tree/c9bd78afbe52caca84298435ebb4184fa5eca70f) 构建旧版。候选构建另取 [270ae5b](https://github.com/LIghtJUNction/ssmcp/tree/270ae5b5a92efb813fa045fb9147694703e47ab7) 中记录列出的五个变更输入。核对摘要后执行记录中的构建和测试命令。

## 构建与核对

Markdown 是唯一正文源。[构建脚本](build_pdf.py)经 Pandoc 生成临时 Typst 文本，再调用[排版入口](ssmcp-paper.typ)。正式文件使用 Pandoc 3.1.11.1、Python 包 typst 0.15.2、Liberation、DejaVu Sans Mono 和 Noto CJK 字体。安装 Poppler 可记录页数。模板来自 [daskol/typst-templates](https://github.com/daskol/typst-templates/tree/174844bda981e48334bf8c02c906abaab61d8ac1) 的 bloated-neurips 0.8.0，仅用于排版。

~~~sh
python3 paper/check_release.py
python3 paper/build_pdf.py --typst-backend python
python3 paper/check_release.py --pdf paper/ssmcp-paper.pdf
~~~

如使用 Typst CLI，可省略后端参数。构建会更新工作目录的 [build-info.json](build-info.json)。字体和编译器差异可能改变文件摘要。核对下载文件时，请在重新构建前使用固定版本的构建清单或发行附件中的 `SHA256SUMS`。

## 引用与许可

~~~bibtex
@misc{lightjunction2026ssmcp,
  author      = {{lightjunction}},
  title       = {面向智能体的 {MCP} 安全网关设计与实现},
  howpublished = {SSMCP 开源技术论文},
  year        = {2026},
  month       = dec,
  date        = {2026-12-17},
  version     = {1.1},
  note        = {开源论文正式版 v1.1, CC BY 4.0},
  url         = {https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1}
}
~~~

[机器可读引用](../CITATION.cff) · [上一版 v1.0](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.0)

© 2026 lightjunction。论文、原创图表与 PDF 采用 [CC BY 4.0](LICENSE)，转载或改编请保留署名、题名、出处及许可链接，说明修改。项目自有软件与构建、验证脚本采用 [MIT](../LICENSE)。第三方模板和 mcpfs 分别保留其 MIT 与 Apache-2.0 许可。
