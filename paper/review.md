# [开源论文 v1.1](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1) 复核记录

2026-12-17 · lightjunction · CC BY 4.0

[论文 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1/ssmcp-paper.pdf) · [源码及复算命令](README.md) · [构建清单](build-info.json)

## 版本范围

论文沿用 v1.0 归档的 E0 至 E4，新增 E5 至 E7。论文版本独立于软件版本。分组、软件版本与检查内容见表 2.1。各项软件和脚本基准见对应的 JSON 和复现说明。

## 核验方法

- E4 对照 24 个合并结果，按初始字节、原请求去向和补发动作复算每个文件的 SHA-256。72 次执行来自归档中的三轮说明，不能逐轮还原。
- E5 检查 60 次执行的事件次序和文件摘要。两种补读规则均得到 15 份单条文件，条件补读减少 3 次读取。缺失暂缓规则的 6 次暂缓中有 3 次最终仍无记录。
- E6 检查 45 次处置。只查编号和联合核对的 15 对最终文件逐字节相同，6 对决定不同，均来自 J4 和 J5。
- E7 检查 180 次退出状态和返回标记，复算表 8.12 的分位数。六次预热排除在外，命令时间包含进程启动。
- 核对 17 幅图、27 张表、34 条参考文献及表 8.7 的 14 条约束。计数按各组分别报告，不推算生产环境的可靠性。

## 构建

Pandoc 3.1.11.1 与 typst-py 0.15.2，45 页。发布 PDF 的 SHA-256 为 `5f72e5839e8cd533ab29dbe310bdda8c3cdf1845d4f9a2f995752d949e22a2c8`。文献、证据和图表的检查入口为 [check_release.py](check_release.py)。
