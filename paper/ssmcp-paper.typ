#import "vendor/daskol/neurips2026.typ": neurips2026

#show regex("^Abstract$"): [摘要]
#show: neurips2026.with(
  title: [SSMCP：安全私有的 MCP\ 服务器聚合网关设计与实现],
  authors: (((name: "lightjunction", affl: ()),), (:)),
  date: datetime(year: 2026, month: 12, day: 7),
  keywords: ("SSMCP", "MCP", "private gateway", "session isolation"),
  abstract: include sys.inputs.at("paper-abstract"),
  accepted: none,
  font-config: (
    family: (serif: ("Liberation Serif", "Noto Serif CJK SC")),
    size: (normal: 10.5pt, small: 9pt, title: 18pt, section: 12pt),
  ),
  aux: (
    get-notice: _ => [开源论文基础版 v0.2 · 2026-12-07 · CC BY 4.0],
  ),
)

#set text(lang: "zh", region: "CN")
#set heading(numbering: none)
#show heading: it => block(
  above: 1em, below: 0.6em, sticky: true,
  text(font: ("Liberation Sans", "Noto Sans CJK SC"), weight: "bold",
       size: if it.level == 1 { 12pt } else { 10.5pt }, it.body),
)
#show raw: set text(font: ("DejaVu Sans Mono", "Noto Sans Mono CJK SC"), size: 8.2pt)
#show raw.where(block: true): set block(inset: 7pt, fill: luma(96%), radius: 2pt)
#show table: set text(size: 8.8pt)
#set table(inset: 4pt)
#set figure(numbering: none, supplement: none)
#set figure.caption(separator: [])
#include sys.inputs.at("paper-body")
