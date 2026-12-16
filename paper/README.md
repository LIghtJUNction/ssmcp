# 面向智能体的 MCP 安全网关设计与实现

**lightjunction　·　开源论文正式版 v1.1　·　2026-12-17　·　45 页**

[阅读 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1/ssmcp-paper.pdf) · [固定版本](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1) · [正文源码](ssmcp-paper.md) · [复核记录](review.md) · [BibTeX](citation.bib) · [CC BY 4.0](LICENSE)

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

## 离线复算 E4 至 E7

在源码包根目录使用 Python 3 运行以下命令，无须连接设备。可将输出与[发行附件](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1)中的九份 CSV 比对。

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
