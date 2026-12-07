# SSMCP：安全私有的 MCP 服务器聚合网关设计与实现

**作者：lightjunction**

**开源论文基础版 v0.2 · 2026-12-07**

本文从 SSH 控制设备时的工具发现、状态和权限管理需求出发，说明 SSMCP 的聚合架构、安全机制、实现边界及已有验证结果。正文、图表、排版入口和复现脚本一同公开，供阅读、引用与后续修订。

## 阅读与源码

- [v0.2 论文 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf)
- [可编辑 Markdown 正文](ssmcp-paper.md)
- [Typst 排版入口](ssmcp-paper.typ)
- [历史验证记录](validation.json)
- [本轮文稿与证据复核](review.md)
- [机器可读引用信息](../CITATION.cff)
- [BibTeX 文件](citation.bib)

论文分析的运行代码基线为 [a741509c5d371fca9d7c060c79448a9d773a8662](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662)，软件包版本为 **0.12.19**。文稿版本 **v0.2** 记录论文修订；实现结论与实验结果仍对应上述固定基线。

## Citation

建议引用：

> lightjunction. SSMCP：安全私有的 MCP 服务器聚合网关设计与实现. 开源论文基础版 v0.2，2026-12-07. https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2.

以下条目与 [citation.bib](citation.bib) 一致：

```bibtex
@misc{lightjunction2026ssmcp,
  author = {{lightjunction}},
  title = {{SSMCP}：安全私有的 {MCP} 服务器聚合网关设计与实现},
  year = {2026},
  month = dec,
  date = {2026-12-07},
  version = {0.2},
  howpublished = {开源论文基础版},
  note = {开源论文基础版 v0.2；CC BY 4.0},
  url = {https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2}
}
```

引用特定修订时，请保留版本、日期及对应发布地址。软件与论文采用各自的许可。

## 安全设计与验证范围

论文逐项说明发布端 TLS 与 SPKI 信任、HMAC Bearer 的用途和资源绑定、局域网账户、账户与会话隔离、文件及技能路径、命令权限、上游凭据、消息限额与清理。

网关会终止 TLS 并看到相应请求和响应；CLI 继承发布进程的系统权限；局域网令牌与 OAuth 令牌的授权粒度不同。论文把这些边界与保护机制一起说明。

固定基线的历史 Linux 验证记录为 **30 项 Rust 单元测试通过、1 项忽略、4 组集成夹具通过**。执行环境、返回码、耗时、源码和二进制摘要见 [validation.json](validation.json)。这些记录覆盖本地功能与指定拒绝路径，没有包含真实 Meter / OAuth 提供商集成、生产操作或 SSH 性能比较。本轮 v0.2 更新文稿和排版，未重新运行应用测试。

## 复现应用验证

需要 Rust / Cargo、Python 3、OpenSSL，以及项目已有测试所需的本地工具。在记录基线对应的仓库环境中运行：

```sh
python3 paper/verify.py --target-dir target
```

如果 Cargo 依赖已经缓存，可加 `--offline`。脚本对目标目录加锁，核验运行源码与记录基线的关系，清除测试子进程继承的 `SSMCP_ENV_LOADED` 标记，执行本地验证批次，并写入 `paper/validation.json`。临时诊断日志保存在忽略目录中。

## 构建 PDF

Markdown 是唯一正文源。`build_pdf.py` 将 [ssmcp-paper.md](ssmcp-paper.md) 经 Pandoc 转换成临时 Typst 正文，再由 [ssmcp-paper.typ](ssmcp-paper.typ) 统一排版。

| 依赖 | 本轮使用或要求 |
| --- | --- |
| Python | Python 3，仅使用标准库 |
| Pandoc | 本轮使用 3.1.11.1 |
| Typst | 需要 0.14 或更新版本；本轮使用 0.15.1 |
| 字体 | Noto CJK 与 Liberation 字体家族 |

安装上述系统工具与字体后，在仓库根目录运行：

```sh
python3 paper/build_pdf.py
```

模板副本来自 [daskol/typst-templates](https://github.com/daskol/typst-templates/tree/174844bda981e48334bf8c02c906abaab61d8ac1)，固定上游提交为 `174844bda981e48334bf8c02c906abaab61d8ac1`，采用 **bloated-neurips 0.8.0 / neurips2026** 版式。排版使用中性的预印本页脚，作者区仅署名 **lightjunction**。模板来源与 MIT 许可随副本保留。

生成的 PDF 和临时文件位于忽略目录。字体或工具链变化可能影响分页和输出字节；阅读与复建时请同时记录正文版本、模板提交和工具链版本。

## PDF 分发

v0.2 的发布标签为 [`paper-v0.2`](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v0.2)，PDF 附件名为 `ssmcp-paper.pdf`：

[下载地址](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf)

Git 保存 Markdown、Typst、脚本、SVG 图表及引用信息等可审查源文件。生成的 PDF 通过 Release 附件分发。

## 许可与署名

论文正文、原创图表与公开 PDF 采用 [Creative Commons Attribution 4.0 International（CC BY 4.0）](LICENSE) 许可。引用、分享或改编时，请保留作者网名、论文标题、出处和许可证链接，并注明修改。

SSMCP 软件及构建、验证脚本继续采用项目根目录的 [MIT 许可证](../LICENSE)。第三方 Typst 模板采用其独立的 MIT 许可；模板作者 Daniel Bershatsky 的版权声明属于模板来源记录。

© 2026 lightjunction。本文以网名 lightjunction 署名发布。
