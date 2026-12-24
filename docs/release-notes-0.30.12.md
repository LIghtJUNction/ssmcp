# SSMCP v0.30.12

## 中文
- Android 管理应用采用文件优先入口，浏览全部挂载、当前目录即时搜索、面包屑导航与文件夹优先排序，保留设备、授权审批以及原有访问权限（#248）。
- Omarchy 挂载管理采用平铺双栏、紧凑的接收端选择器、明确的新增操作、真实资源类型和权限显示，新增键盘导航及窄屏布局；仅调整 SSMCP 自身界面，不修改系统主题（#250）。
- Android 原生预览 JPG/JPEG、PNG、WebP，限制 8 MiB 输入、解码像素和输出边长，保留原文件下载。切换账号/页面或退到后台会取消预览，现有访问权限与存储授权保持不变（#253）。PDF 等未支持的格式继续使用下载方式。
- 统一默认配置、设备名说明、Linux 式虚拟布局预览及文件传输指南；既有设备相对挂载和运行时路径保持不变。旧版完整说明与按需技能目录保持一致（#251、#252、#258）。
- 标准 MCP 初始化元数据增加 SSMCP 品牌标题与图标（#257），旧协议保持原有兼容结构，客户端决定是否使用图标。
- 核心/Magisk 0.30.12、Android Manager 0.2.23 (35)、非 Root Companion 0.30.12.1 (17) 同源重建，保留原有配置与设备权限。

## English
- Android Manager prioritizes files with an all-mounts entry, instant current-folder search, breadcrumbs, and folder-first name ordering. Devices, approvals, and existing access permissions are preserved (#248).
- Omarchy mount management uses a flat dual-pane layout, compact receiver selection, clear add actions, real resource-type and mode labels, keyboard navigation, and compact layouts. Only the SSMCP interface changes; the shell theme stays intact (#250).
- Native Android previews for JPG/JPEG, PNG, and WebP limit input to 8 MiB and bound image decoding and dimensions, with the original download available. Account/page changes and backgrounding cancel the preview, preserving existing access/storage permissions (#253). PDF and other unsupported formats retain the download workflow.
- Configuration defaults, host-name guidance, Linux-style name preview, and transfer instructions are consistent; device-relative mounts and legacy runtime paths remain unchanged. The complete legacy guide and on-demand skill topics are synchronized (#251, #252, #258).
- Standard MCP initialization metadata advertises SSMCP's title and icon (#257); older protocol revisions keep their compatibility shape, while the host decides whether to render icons.
- Core/Magisk 0.30.12, Android Manager 0.2.23 (35), and non-root Companion 0.30.12.1 (17) are rebuilt together from the same source; existing configuration and device permissions remain intact.
