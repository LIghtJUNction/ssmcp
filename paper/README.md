# 面向智能体的 MCP 安全网关设计与实现

**作者：lightjunction**

**开源论文草稿 v0.6-draft · 2026-12-11**

本稿从安全工程视角分析人员、任务智能体、SSMCP 执行网关、工具和软件资源之间的控制关系。全文采用 STPA 的损失、危险、不安全控制行为、致因场景和安全约束主线，说明各控制主体应承担的职责，并以 SSMCP 的执行机制与真实运行记录建立验证追踪。

## 阅读与材料

- [已发布的 v0.5 PDF（原题名）· 31 页](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.5/ssmcp-paper.pdf)
- [历史 v0.4 PDF · 30 页](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.4/ssmcp-paper.pdf)
- [当前可编辑正文（v0.6-draft）](ssmcp-paper.md)
- [Typst 排版入口](ssmcp-paper.typ)
- [v0.5 修订与证据复核](review.md)
- [BibTeX 引用](citation.bib)
- [历史验证记录 E0](validation.json)
- [mcpfs 增量验证记录 E1](../docs/validation/mcpfs-2026-12-08.json)
- [WAG 隔离联动验证记录 E2](../docs/validation/wag-2026-12-09.json)
- [三中继故障隔离验证记录 E3](relay-validation.json)
- [已发布的历史 v0.2 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf)

Markdown 是唯一正文源，Typst 负责排版。v0.5 保留十章的系统安全分析，以及五类损失、七类危险、十项不安全控制行为、七组致因场景和十四条安全约束。第 7.7 节和图 4 说明如何用多个独立中继避免单一中继节点故障切断访问。第 8.5 节报告实际工具调用结果，第 9.4 节讨论共用设备、网络与身份服务的故障边界。

当前源码已采用新题名，尚未发布对应的 PDF。已发布的 v0.5 PDF 保留原题名；其校验信息见 [v0.5 的 build-info.json](https://github.com/LIghtJUNction/ssmcp/blob/paper-v0.5/paper/build-info.json)。上面的 v0.2 链接对应旧题名《SSMCP：安全私有的 MCP 服务器聚合网关设计与实现》的历史已发布文件。

## 研究范围与证据

论文以软件资源读取、变更和运行为边界，对既有系统开展回溯性系统安全分析。危险与致因场景是设计分析产物；运行验证使用受控 MCP 客户端和工具夹具，检查执行层的允许、拒绝、恢复和清理行为。任务语义核对列为拟议控制，整体能力范围、反馈充分性和总资源治理部分落实，具体状态与证据见正文第 6、8 章。

| 批次 | 对象 | 已记录结果 |
| --- | --- | --- |
| E0 历史基线 | 软件 0.12.19 | 30 项单元测试通过，1 项忽略；四组集成夹具通过 |
| E1 mcpfs 增量 | 软件 0.13.4 | 111 项库级测试通过，0 项失败，1 项忽略；构建、Clippy 与真实 FUSE/TLS 夹具通过 |
| E2 WAG 隔离联动 | WAG -02；Meter 与 SSMCP | Meter 109 项、SSMCP 127 项测试通过（SSMCP 另有 1 项忽略）；16 组 WAG 与 14 组既有资源访问检查通过 |
| E3 三中继故障隔离 | 软件 0.20.1 和 0.20.2 候选构建 | 首个中继启动时离线或运行中停机，其他两个中继均完成新的调用。首个中继恢复后，三个入口均可用 |

E0 固定提交为 [a741509c5d371fca9d7c060c79448a9d773a8662](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662)。历史六项耗时保持原记录：5.901、0.075、3.518、14.338、1.063、59.994 秒。

E1 固定提交为 [5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef](https://github.com/LIghtJUNction/ssmcp/tree/5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef)。端到端夹具观察资源与工具投影、工具帮助、6 秒调用、错误传播、只读拒绝、TLS 调用、失效会话恢复、目录变更、禁用与恢复、非空目录保留、双向目标移交和正常退出清理。其墙钟耗时 12.820 秒包含准备、受控等待及清理，表示该验证批次的运行成本。

增量记录保存真实运行二进制 SHA-256、依赖锁文件和脚本摘要、执行命令及计时口径。多目标移交问题来自代码时序审查，本批记录的是所有权约束实施后的双向通过结果。OpenAI mcpfs 上游固定为 [48b359f59fb58b7d679594d42dadaa205fd2e62c](https://github.com/openai/mcpfs/tree/48b359f59fb58b7d679594d42dadaa205fd2e62c)，其 Apache-2.0 归属随源码保留。

E2 使用 Meter 的 WAG 授权模块与 SSMCP 的 MCP 接收路径。显式登记提供方、租户和设备／路径／操作权限，权限结果与原有 ACL 共同执行；会话保留工作负载归属，文件传输票据绑定原始 Bearer。新的资源请求重查当前策略，已开始的工具不由该授权模块终止。本批未使用 Anthropic beta 凭据，评价范围为 WAG -02 实现与隔离联动验证。

E3 在 Linux 回环网络上用一个发布端和三个接收端验证故障隔离。每个入口预置独立测试授权，探测调用通过返回的上游路径确认实际目标。调用方选择已授权的可用入口时需要核对资源，原会话和在途请求不会自动迁移。现场可用率、移动设备后台行为与共同故障需要另行评价。

## 复现运行验证

历史基线在其对应源码与工具环境中使用：

~~~sh
python3 paper/verify.py --target-dir target
~~~

依赖已缓存时可添加 --offline。脚本核对基线并控制测试子进程的配置加载环境，结果写入 paper/validation.json。

增量实现的主要入口为：

~~~sh
cargo test --locked --lib
cargo build --locked --bins
cargo clippy --locked --all-targets -- -D warnings
python3 tests/mcpfs.py --bin-dir target/debug
~~~

FUSE 场景需要 Linux、可用的 /dev/fuse、fusermount3、Python 与夹具所用工具，具体已验证版本见 E1 记录。若设置了独立的 Cargo 构建目录，将 --bin-dir 指向该目录中的 debug 子目录。夹具创建临时证书、账户、配置及挂载目录，使用受控工具完成检查。

E2 的复现命令直接保存在 [WAG 验证记录](../docs/validation/wag-2026-12-09.json) 的 checks 中。运行使用受控 OpenSSL 签名及隔离的回环服务，源码、产物与输入身份按该记录固定；真实平台发行者与 beta 凭据的互联另行记录。

E3 对两个构建使用相同的三中继夹具，命令在仓库根目录执行。

~~~sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build --locked --bins
python3 tests/background-multi.py --bin-dir target/debug
~~~

复现 0.20.1 的结果时，使用提交 `c9bd78a` 的程序配合本次修订的三中继夹具。原提交内的旧夹具只配置两个接收端。两次验证的源码、脚本和二进制摘要见 [E3 记录](relay-validation.json)。

## 构建 PDF

构建脚本将 Markdown 经 Pandoc 转为临时 Typst 正文，再统一排版。题名、版本、日期和许可证读取正文 YAML 元数据，同步到文档标识与构建报告。build-info.json 保存工具链、源文件摘要和 PDF 摘要，schema 版本为 3，paper_date 表示文稿日期。安装了 Poppler 的 pdfinfo 时，构建同时记录实际页数。

~~~sh
python3 paper/build_pdf.py
~~~

默认使用 Typst CLI，可用 --typst /path/to/typst 指定程序；--output /path/to/paper.pdf 指定输出。已安装可选 Python typst 包的环境也可使用相同构建流程：

~~~sh
python3 paper/build_pdf.py --typst-backend python
~~~

构建依赖 Pandoc、Typst 及所用字体。模板采用 [daskol/typst-templates](https://github.com/daskol/typst-templates/tree/174844bda981e48334bf8c02c906abaab61d8ac1) 的 bloated-neurips 0.8.0 / neurips2026 版式，固定提交为 174844bda981e48334bf8c02c906abaab61d8ac1，使用 Liberation 与 Noto CJK 字体。模板作者 Daniel Bershatsky 的署名及 MIT 许可随源文件保留。

PDF 与临时构建产物位于忽略目录。源码仓库保存正文、排版、SVG 和构建脚本；公开 PDF 按实际发布记录分发。版本变化后重新构建，以报告中的源文件摘要对应最终阅读版本。

## 引用

引用当前修订稿时，建议同时记录访问日期或文稿提交：

~~~bibtex
@misc{lightjunction2026ssmcp,
  author = {{lightjunction}},
  title = {面向智能体的 {MCP} 安全网关设计与实现},
  year = {2026},
  month = dec,
  date = {2026-12-11},
  version = {0.6-draft},
  howpublished = {开源论文草稿},
  note = {安全工程与 STPA 分析，涵盖 mcpfs、WAG 授权和三中继故障隔离验证，CC BY 4.0},
  url = {https://github.com/LIghtJUNction/ssmcp/tree/main/paper}
}
~~~

引用历史 PDF v0.2 时，保留其原题名、日期 2026-12-07 和固定发布地址 [paper-v0.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2)。

## 许可与署名

论文正文、原创图表与公开 PDF 采用 [CC BY 4.0](LICENSE)。引用、分享或改编时，请保留作者网名、论文题名、出处与许可证链接，并注明修改。

SSMCP 自有软件及构建、验证脚本采用项目根目录的 [MIT 许可证](../LICENSE)。第三方 Typst 模板与 OpenAI mcpfs 分别遵循其 MIT 与 Apache-2.0 许可，原有版权和归属声明随对应源码保留。

© 2026 lightjunction。
