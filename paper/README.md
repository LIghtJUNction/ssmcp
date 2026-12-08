# 面向工具调用的智能体系统安全设计与实现——以 SSMCP 为例

**作者：lightjunction**

**开源论文修订稿 v0.3 · 2026-12-08**

本稿从安全工程视角分析人员、任务智能体、SSMCP 执行网关、工具和软件资源之间的控制关系。全文采用 STPA 的损失、危险、不安全控制行为、致因场景和安全约束主线，说明各控制主体应承担的职责，并以 SSMCP 的执行机制与真实运行记录建立验证追踪。

## 阅读与材料

- [可编辑正文](ssmcp-paper.md)
- [Typst 排版入口](ssmcp-paper.typ)
- [修订与证据复核](review.md)
- [BibTeX 引用](citation.bib)
- [历史验证记录 E0](validation.json)
- [mcpfs 增量验证记录 E1](../docs/validation/mcpfs-2026-12-08.json)
- [已发布的历史 v0.2 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf)

Markdown 是唯一正文源，Typst 负责排版。v0.3 全文按十章组织，包含五类损失、七类危险、十项不安全控制行为、七组致因场景和十四条安全约束。当前正文约 2.66 万汉字，配有三张图、十二张表和二十一条参考文献。

v0.3 PDF 可通过本目录脚本从正文重建。上面的 v0.2 链接对应旧题名《SSMCP：安全私有的 MCP 服务器聚合网关设计与实现》的历史已发布文件；当前修订稿以 v0.3 源码及其对应构建产物为准。

## 研究范围与证据

论文以软件资源读取、变更和运行为边界，对既有系统开展回溯性系统安全分析。危险与致因场景是设计分析产物；运行验证使用受控 MCP 客户端和工具夹具，检查执行层的允许、拒绝、恢复和清理行为。任务语义核对列为拟议控制，整体能力范围、反馈充分性和总资源治理部分落实，具体状态与证据见正文第 6、8 章。

| 批次 | 对象 | 已记录结果 |
| --- | --- | --- |
| E0 历史基线 | 软件 0.12.19 | 30 项单元测试通过，1 项忽略；四组集成夹具通过 |
| E1 mcpfs 增量 | 软件 0.13.4 | 111 项库级测试通过，0 项失败，1 项忽略；构建、Clippy 与真实 FUSE/TLS 夹具通过 |

E0 固定提交为 [a741509c5d371fca9d7c060c79448a9d773a8662](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662)。历史六项耗时保持原记录：5.901、0.075、3.518、14.338、1.063、59.994 秒。

E1 固定提交为 [5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef](https://github.com/LIghtJUNction/ssmcp/tree/5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef)。端到端夹具观察资源与工具投影、工具帮助、6 秒调用、错误传播、只读拒绝、TLS 调用、失效会话恢复、目录变更、禁用与恢复、非空目录保留、双向目标移交和正常退出清理。其墙钟耗时 12.820 秒包含准备、受控等待及清理，表示该验证批次的运行成本。

增量记录保存真实运行二进制 SHA-256、依赖锁文件和脚本摘要、执行命令及计时口径。多目标移交问题来自代码时序审查，本批记录的是所有权约束实施后的双向通过结果。OpenAI mcpfs 上游固定为 [48b359f59fb58b7d679594d42dadaa205fd2e62c](https://github.com/openai/mcpfs/tree/48b359f59fb58b7d679594d42dadaa205fd2e62c)，其 Apache-2.0 归属随源码保留。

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

## 构建 PDF

构建脚本将 Markdown 经 Pandoc 转为临时 Typst 正文，再统一排版。题名、版本、日期和许可证读取正文 YAML 元数据，同步到文档标识与构建报告。build-info.json 保存工具链、源文件摘要和 PDF 摘要，schema 版本为 3，paper_date 表示文稿日期。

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
  title = {面向工具调用的智能体系统安全设计与实现——以 {SSMCP} 为例},
  year = {2026},
  month = dec,
  date = {2026-12-08},
  version = {0.3},
  howpublished = {开源论文修订稿},
  note = {安全工程与 STPA 分析；E0 软件 0.12.19、E1 软件 0.13.4 分批验证；CC BY 4.0},
  url = {https://github.com/LIghtJUNction/ssmcp/tree/main/paper}
}
~~~

引用历史 PDF v0.2 时，保留其原题名、日期 2026-12-07 和固定发布地址 [paper-v0.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2)。

## 许可与署名

论文正文、原创图表与公开 PDF 采用 [CC BY 4.0](LICENSE)。引用、分享或改编时，请保留作者网名、论文题名、出处与许可证链接，并注明修改。

SSMCP 自有软件及构建、验证脚本采用项目根目录的 [MIT 许可证](../LICENSE)。第三方 Typst 模板与 OpenAI mcpfs 分别遵循其 MIT 与 Apache-2.0 许可，原有版权和归属声明随对应源码保留。

© 2026 lightjunction。
