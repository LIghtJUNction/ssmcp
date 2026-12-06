# SSMCP：安全私有的 MCP 服务器聚合网关设计与实现

**作者：lightjunction**

**作者单位：郑州大学**

本目录用于公开论文正文、原创图表和 PDF。当前仓库尚未收录论文正文与 PDF；本页明确公开署名、使用许可和引用规则。

## 公开署名

论文以网名 **lightjunction** 署名，作者单位为 **郑州大学**。公开稿的封面、正文、尾注、文件名及 PDF 元数据统一使用这一署名。

## 许可与引用

论文正文及原创图表采用 [Creative Commons Attribution 4.0 International（CC BY 4.0）](LICENSE) 许可。欢迎引用、分享、转载与改编，也允许商业使用；请保留作者署名、论文标题、出处和许可证链接，并注明修改。另行标注的第三方材料遵循各自的许可。

SSMCP 软件代码继续采用项目根目录的 [MIT 许可证](../LICENSE)。引用软件可使用 [CITATION.cff](../CITATION.cff)；论文正文发布后，将随公开稿提供对应版本的引用信息。

## 论文尾注

> © 2026 lightjunction。作者单位：郑州大学。本文以网名 lightjunction 署名发布。除另有标注的第三方材料外，论文正文与原创图表采用 Creative Commons Attribution 4.0 International（CC BY 4.0）许可。欢迎引用、分享、转载与改编；请保留作者署名、论文标题、出处及许可证链接，并说明修改。许可证：https://creativecommons.org/licenses/by/4.0/ 。论文对应软件按项目代码许可证使用。

## PDF 与 Git LFS

论文公开 PDF 使用 `paper/ssmcp-thesis.pdf` 这一稳定路径，论文目录内的 PDF 由 [Git LFS](https://git-lfs.com/) 跟踪。正文的可编辑源文件以文本形式保存，编译缓存和未脱敏材料不提交。

PDF 发布后，可在安装 Git LFS 的仓库副本中下载：

```sh
git lfs install --local
git lfs pull --include="paper/*.pdf"
```

LFS 在普通 Git 历史中保存指针，PDF 内容存放在 LFS 对象存储。不同 PDF 版本仍会占用 LFS 存储空间，因此只提交需要发布的内容变更。
