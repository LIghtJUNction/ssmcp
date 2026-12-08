# SSMCP：配置成为可见的连接

这支 36 秒影片把 `ssmcp`、`ssmcpd` 和 MCP 客户端放进同一个可追踪的空间。电脑、手机、服务器分别拥有本地资源；配置里的一个 `/notes` 键变成网关中的挂载接口，随后一次指定电脑的调用返回 `SSMCP`。设备模型与网关框架是为说明软件关系创作的三维模型。

## 片中表达的关系

`ssmcp` 在设备上发布已配置的资源，`ssmcpd` 接收发布并提供 MCP 网关入口。影片用三条各自接入挂载槽的蓝线表示 HTTPS 发布连接，用右侧一条连接表示客户端的 `/mcp` 入口。设备身份始终附着在各自的实体上。

| 片中对象 | 配置或地址 | 对应含义 |
| --- | --- | --- |
| 电脑 `light` | `"/bash" = "!bash"` | 发布本机 Bash 挂载 |
| 服务器 `server` | `[resources."/local/notes"]` 与 `url` | 注册一个本地 MCP 服务资源 |
| 服务器 `/notes` 接口 | `"/notes" = "resource:/local/notes"` | 将已注册资源挂载为可访问路径 |
| 手机 `phone` | `"/files" = "dir:/sdcard/Download/SSMCP"` | 示例中的有限目录挂载；屏幕软换行展示完整值 |
| 选中的网关槽 | `/_hosts/light/bash` | 指定设备 `light` 的 Bash 路径 |
| 执行与返回 | `$ printf SSMCP` → `SSMCP` | 演示一次目标明确的调用和返回 |

服务器配置镜头使用以下片段。认证信息和服务器选择不属于这段镜头的阅读任务，因此它不是一份完整的部署配置。

```toml
publisher_name = "server"

[resources."/local/notes"]
url = "http://127.0.0.1:4100/mcp"

[mounts]
"/notes" = "resource:/local/notes"
```

这一区分来自项目的实际配置约定：注册资源与挂载资源是两步；一份服务器配置不会被画成来自三台设备。设备名 `light`、`phone`、`server` 是影片中的示例身份。结构依据 [SSMCP README](https://github.com/LIghtJUNction/ssmcp/blob/825b8ef7de8884a5afa80df135b364d093ac70e0/README.md)、[示例配置](https://github.com/LIghtJUNction/ssmcp/blob/825b8ef7de8884a5afa80df135b364d093ac70e0/examples/quickstart.toml) 和 [接收端说明](https://github.com/LIghtJUNction/ssmcp/blob/825b8ef7de8884a5afa80df135b364d093ac70e0/docs/commercial.md)。影片不包含速度、稳定性或安全性的测量承诺。

## 时间线

| 时间 | 画面发生的事 |
| --- | --- |
| 0–6.8 秒 | 从电脑上的真实挂载语法退后，露出三台运行 `ssmcp` 的设备和 `ssmcpd` 网关 |
| 6.8–15.8 秒 | 服务器配置的资源引用连到 `/notes`，键名挤出成接口并落入 `server/notes` 槽位 |
| 15.8–21 秒 | 三条独立发布连接向同一个网关送入信号 |
| 21–28.5 秒 | 选择 `/_hosts/light/bash`，电脑切换到 Bash 终端并显示结果 |
| 28.5–36 秒 | 结果经网关返回 MCP 客户端，以完整设备关系结束 |

## 构建

源文件包含原生三维建模、字体几何、镜头编排、原创声音和编码检查。Blender 生成 glTF；Three.js 在 1920×1080 的实际帧缓冲中逐帧渲染。这里使用软件图形渲染器，不要求或声称使用了 GPU。生成的模型、视频、GIF、声音和检查图片都写入 `output/`。

已使用 Blender 4.3.2、Node.js、FFmpeg、Python 3、Three.js 0.180.0 和 Playwright 1.56.1。系统需有 DejaVu Sans / Sans Mono 字体；字体路径列在 `scene.py` 中。Python 依赖见 `requirements.txt`。

```bash
npm ci
npx playwright install chromium
python3 -m pip install -r requirements.txt
python3 produce.py
```

只生成模型与少量静帧：

```bash
blender --background --python scene.py -- --export
node render.mjs --stills 0.5,6,8.6,12.8,14.5,17,23,26.8,35 --width 1280 --output output/proof/proof.mp4
```

已有 `picture.mp4`、`readme-preview.mp4` 和 `score.wav` 时，可运行 `python3 produce.py --finish` 完成封装、GIF、海报和编码检查。完整重建耗时取决于软件渲染器的吞吐。

## 交付与检查

正式媒体为 `output/ssmcp-config-to-infrastructure-v3.mp4`、`output/ssmcp-config-to-infrastructure-v3.gif` 和 `output/ssmcp-config-to-infrastructure-v3.png`。GIF 使用 1024×576、16 fps 的 10 秒独立短编排，同时保留配置变接口和完整多设备关系。它的首尾使用相同相机与已连接的配置状态，循环端点的实际解码比较保存在 gif-report.json；这不代替整圈正常速度观看。`media-manifest.json` 记录媒体字节数和 SHA-256，`inspection/` 保存最终编码文件的取帧、时间线联系表与检查报告。

`score.py` 从绝对事件时钟合成音乐和动作音效，没有下载音频、外部采样或配音。`mix-report.json` 记录 WAV 和 AAC 的响度、峰值、结尾余音及单声道折叠测量。听音和全片正常速度观看的状态单独记录在 `curation.json`；数值测量不会被写成已经听过。

媒体和 glTF 均为生成产物，应放在 Release 等媒体存储中。Git 只需要本目录的文本源文件。主 README 的展示链接由发布流程填写；此构建脚本不执行上传、提交或发布。

## 制作依据

本版按 Motion Skills `680edf2` 的表达审查执行：画面中的文字承担软件身份、配置或路径的真实含义；镜头无常驻编号、解释字幕或通用口号。最新标准在 [Motion Skills](https://github.com/LIghtJUNction/motion-skills) 的 `skills/motion-skills/references/expression-review.md` 中。文档采用 [Research-Paper-Writing-Skills](https://github.com/Master-cai/Research-Paper-Writing-Skills/tree/main/research-paper-writing) 的单段单意、术语一致与主张对应证据原则。

## 替换记录

`promo-follow-command-v2` 整支影片被用户否定，本次制作将它作为负例。用户原话是：“你都没有体现ssmcpd，ssmcp，多设备，mcp网关。不够形象，我觉得最好是能够把枯燥的配置文件用一种酷炫的方式做出来。”旧资产只保留历史，不再作为推荐作品或本版的正面参考。

本版发布标识为 `promo-config-to-infrastructure-v3`，媒体文件统一使用 `ssmcp-config-to-infrastructure-v3` 前缀。源代码与检查记录均归属于这份新作品。制作代理和复核代理完成的检查不等同于用户验收；新作目前仍是尚未获得用户验收的候选作品。主 README 的旧展示位置由发布流程替换。
