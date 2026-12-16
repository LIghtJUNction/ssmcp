# 面向智能体的 MCP 安全网关设计与实现

**lightjunction　·　开源论文正式版 v1.0　·　2026-12-16　·　37 页**

[阅读 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.0/ssmcp-paper.pdf) · [固定版本](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.0) · [正文源码](ssmcp-paper.md) · [复核记录](review.md) · [BibTeX](citation.bib) · [CC BY 4.0](LICENSE)

智能体向巡检台账追加一条记录，回执丢失。换一个入口重读，台账里没有新记录。现在补写会不会重复？

第 5.8 节给出两种读起来完全相同的情况。原请求可能已经被丢弃，也可能仍在排队。第 8.6 节用真实的 SSMCP 本地命令重现这一区别。实验将文件里最终有几条记录，与调用方当时能否确认结果分开统计。

![两种投递顺序与补写结果](figures/append-recovery.svg)

## 阅读路线

| 想了解的问题 | 位置 |
| --- | --- |
| 怎样从任务后果推导网关约束 | 第 3 至 5 章，5 类损失、7 类危险、10 项不安全控制行为和 7 组致因场景 |
| 哪些责任由网关、调用方和工具承担 | 第 6 至 7 章，含各软件版本的适用范围 |
| 为什么读回后仍会写重 | 第 5.8、7.8、8.6 节与图 5 |
| 十四条安全约束分别有哪些证据 | 第 8.7 节，10 条在限定范围内已实现，3 条部分落实，1 条拟议 |
| 备用入口什么时候能用于核对 | 第 9.6 节和附录 |

论文采用系统理论过程分析（STPA）回顾 SSMCP 执行链。所有运行实验均使用受控输入。覆盖范围不包括真实模型的自主决策、跨站点可用率或任意业务操作的恰好一次执行。本文由项目作者公开发布，论文版本和软件版本独立。

## 五批证据

| 批次 | 对象 | 已记录的观察 |
| --- | --- | --- |
| [E0](validation.json) | [0.12.19](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662) | 30 项单元测试通过，1 项忽略，4 组集成夹具通过 |
| [E1](../docs/validation/mcpfs-2026-12-08.json) | [0.13.4](https://github.com/LIghtJUNction/ssmcp/tree/5e67c3b4a1bbe310560fbfec2b3b7100a953c7ef) | 111 项库级测试通过，1 项忽略。真实 FUSE/TLS 检查包括会话恢复、双向移交和退出清理 |
| [E2](../docs/validation/wag-2026-12-09.json) | [SSMCP 0.14.1](https://github.com/LIghtJUNction/ssmcp/tree/b803f54e04dd9e8a75b5a538bca3042a5ccf48e9) 与 [Meter 0.1.0](https://github.com/LIghtJUNction/meter/tree/f1132f4fc063e3f76a7fb50007fa5055ac16bbb1) | WAG -02 隔离联动 16 组、资源访问 14 组通过。未接入真实平台凭据 |
| [E3](relay-validation.json) | 0.20.1 与 0.20.2 候选构建 | 三个回环中继中，首个离线或停机时其余两个可完成新调用。没有迁移在途操作 |
| [E4](append-validation.json) | [0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2) | 4 项 FUSE 适配器单测通过。另用 6 个场景、4 种调用方策略各重复 3 次，共 72 次文件实验 |

E0 至 E3 是保留的历史运行记录，E4 在 v1.0 发布前执行。批次之间的测试数量不能相加作为某版软件的通过总数。

## 复现 E4

在 Linux 安装 [SSMCP 0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2)，在 [paper-v1.0 源码](https://github.com/LIghtJUNction/ssmcp/tree/paper-v1.0)根目录运行。脚本仅依赖 Python 标准库，逐次建立独立临时文件和挂载配置，执行离线 `shell` 命令。无需启动服务、登录或连接实际设备。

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
  date        = {2026-12-16},
  version     = {1.0},
  note        = {开源论文正式版 v1.0, CC BY 4.0},
  url         = {https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.0}
}
~~~

[机器可读引用](../CITATION.cff) · 历史版本 [v0.5](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.5)、[v0.4](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.4)、[v0.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2)。

© 2026 lightjunction。论文、原创图表与 PDF 采用 [CC BY 4.0](LICENSE)，转载或改编请保留署名、题名、出处及许可链接，说明修改。项目自有软件与构建、验证脚本采用 [MIT](../LICENSE)。第三方模板和 mcpfs 分别保留其 MIT 与 Apache-2.0 许可。
