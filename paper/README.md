# SSMCP：安全私有的 MCP 服务器聚合网关设计与实现

**作者：lightjunction**
**邮箱：lightjunction.me@gmail.com**
**作者单位：郑州大学**

公开初稿 **v0.1 · 2026-12-07**。本文从 SSH 控制设备时的工具发现、状态和权限管理成本出发，说明 SSMCP 的聚合架构、安全设计、实现边界和实际验证结果。公开版本不表示已完成校内定稿、答辩或评审。

## 阅读与引用

- [公开论文 PDF](ssmcp-thesis.pdf)
- [可编辑 Markdown 正文](ssmcp-thesis.md)
- [真实验证结果](validation.json)
- [源码与写作复核说明](review.md)
- [机器可读引用信息](../CITATION.cff)
- [BibTeX 引用](citation.bib)

论文分析的运行代码基线为 [a741509c5d371fca9d7c060c79448a9d773a8662](https://github.com/LIghtJUNction/ssmcp/tree/a741509c5d371fca9d7c060c79448a9d773a8662)，软件包版本为 0.12.19。文稿与 PDF 的提交可能晚于这一基线；源码结论和实验结果均注明其对应版本。

建议引用：

> lightjunction. SSMCP：安全私有的 MCP 服务器聚合网关设计与实现[R/OL]. 公开初稿 v0.1，2026. https://github.com/LIghtJUNction/ssmcp/tree/main/paper.

引用某次公开稿时，建议同时保留所使用的 Git 提交号或 PDF 的 SHA-256，以区分后续修订。

## 安全设计与验证范围

论文逐项说明发布端 TLS 与 SPKI 信任、HMAC Bearer 的用途和资源绑定、局域网账户、账户与会话隔离、文件及技能路径、命令权限、上游凭据、消息限额与清理。

网关会终止 TLS 并看到相应请求和响应；CLI 继承发布进程的系统权限；局域网令牌与 OAuth 令牌的授权粒度不同。论文把这些边界与保护机制一起说明。

本次 Linux 本地验证为 **30 项 Rust 单元测试通过、1 项忽略、4 组集成夹具通过**。没有执行真实 Meter / OAuth 提供商集成、生产环境操作或 SSH 性能对比。执行环境、返回码、耗时、源码和二进制摘要见 [validation.json](validation.json)。

## 复现验证

需要 Rust / Cargo、Python 3、OpenSSL，以及项目已有测试所需的本地工具。在仓库根目录运行：

```sh
python3 paper/verify.py --target-dir target
```

如果 Cargo 依赖已经缓存，可加 `--offline`。脚本对目标目录加锁，核验运行源码未发生未记录修改，清除测试子进程继承的 `SSMCP_ENV_LOADED` 标记，运行完整的本地验证批次，并写入 `paper/validation.json`。临时诊断日志保存在被忽略的临时目录中，不属于论文公开材料。

## 构建 PDF

系统依赖：Pandoc、LibreOffice Writer（`soffice`）和 Noto Serif / Sans CJK SC 字体。Python 依赖版本记录在 [requirements-pdf.txt](requirements-pdf.txt)。

在安装所需依赖的环境中运行：

```sh
python3 -m pip install -r paper/requirements-pdf.txt
python3 paper/build_pdf.py paper/ssmcp-thesis.md --output paper/ssmcp-thesis.pdf
```

构建过程生成临时 DOCX 和图像，再转换为带可点击目录与书签的 PDF。中间文件不提交。脚本固定公开署名和发布日期，清理 PDF 附件、XMP 与本地文件链接；相同输入、字体和工具链下可复现构建，其他工具链版本可能改变分页或输出字节。

## 许可与公开署名

论文正文、原创图表及公开 PDF 采用 [Creative Commons Attribution 4.0 International（CC BY 4.0）](LICENSE) 许可。欢迎引用、分享、转载和改编，也允许商业使用；请保留作者署名、论文标题、出处及许可证链接，并注明修改。另行标注的第三方材料遵循各自许可。

SSMCP 软件及本目录中的构建、验证脚本继续采用项目根目录的 [MIT 许可证](../LICENSE)。论文许可不替换软件许可。

封面、尾注与 PDF 元数据使用网名 lightjunction；邮箱和作者单位按上述公开署名使用。公开材料不包含学号、导师信息、签名、私人机器路径或运行凭据。

## 论文尾注

> © 2026 lightjunction。作者邮箱：lightjunction.me@gmail.com。作者单位：郑州大学。本文以网名 lightjunction 署名发布。除另有标注的第三方材料外，论文正文与原创图表采用 Creative Commons Attribution 4.0 International（CC BY 4.0）许可。欢迎引用、分享、转载与改编；请保留作者署名、论文标题、出处及许可证链接，并说明修改。许可证：https://creativecommons.org/licenses/by/4.0/ 。论文对应软件按项目代码许可证使用。

## PDF 与 Git LFS

稳定路径为 `paper/ssmcp-thesis.pdf`，由已有 `paper/*.pdf` LFS 规则跟踪。安装 Git LFS 后可获取 PDF：

```sh
git lfs install --local
git lfs pull --include="paper/*.pdf"
```

普通 Git 历史保存 LFS 指针，PDF 内容保存在 LFS 对象存储。不同 PDF 版本仍会占用 LFS 存储空间，因此只提交需要公开的内容变更。编辑源文件与 SVG 图保留为文本。
