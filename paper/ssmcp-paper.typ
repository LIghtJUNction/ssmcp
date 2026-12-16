#import "vendor/daskol/neurips2026.typ": neurips2026

#let paper-date = sys.inputs.at("paper-date").split("-").map(int)
#let paper-title = sys.inputs.at("paper-title")
#let title-parts = paper-title.split("——")
#let display-title = if title-parts.len() == 2 {
  [#(title-parts.at(0))\ #text(size: 16pt)[——#(title-parts.at(1))]]
} else {
  [#paper-title]
}

#show regex("^Abstract$"): [摘要]
#show: neurips2026.with(
  title: display-title,
  authors: (((name: "lightjunction", affl: ()),), (:)),
  date: datetime(year: paper-date.at(0), month: paper-date.at(1), day: paper-date.at(2)),
  keywords: ("SSMCP", "agent safety", "system safety", "STPA", "execution control"),
  abstract: { set par(leading: 0.73em); include sys.inputs.at("paper-abstract") },
  accepted: none,
  font-config: (
    family: (serif: ("Liberation Serif", "Noto Serif CJK SC")),
    size: (normal: 10.5pt, small: 9pt, title: 18pt, section: 12pt),
  ),
  aux: (
    get-notice: _ => [#(sys.inputs.at("paper-label")) · #(sys.inputs.at("paper-date")) · #(sys.inputs.at("paper-license"))],
  ),
)

#set text(lang: "zh", region: "CN")
#set par(leading: 0.65em)
#set heading(numbering: none)
#show link: set text(fill: rgb("#18547f"))
#show heading: it => block(
  above: 1em, below: 0.6em, sticky: true,
  text(font: ("Liberation Sans", "Noto Sans CJK SC"), weight: "bold",
       size: if it.level == 1 { 12pt } else { 10.5pt }, it.body),
)
#show raw: set text(font: ("DejaVu Sans Mono", "Noto Sans Mono CJK SC"), size: 8.2pt)
#show raw.where(block: true): set block(inset: 7pt, fill: luma(96%), radius: 2pt)
#show table: set text(size: 9pt)
#show table: set par(leading: 0.53em, justify: false)
#show figure.caption: set text(size: 9.2pt, fill: rgb("#34485a"))
#show figure.caption: set par(leading: 0.60em, justify: false)
#set table(stroke: (x, y) => (
  top: if y == 0 { 0.7pt } else if y == 1 { 0.5pt } else { 0.3pt + luma(75%) },
  bottom: 0.3pt + luma(75%),
))
#show table.cell.where(y: 0): set text(weight: "bold", fill: rgb("#193e5b"))
#set figure(numbering: none, supplement: none)
#set figure.caption(separator: [])
#set table(fill: (_, y) => if y == 0 { rgb("#dfedf2") } else if calc.even(y) { rgb("#f5f8fa") })
#include sys.inputs.at("paper-body")
