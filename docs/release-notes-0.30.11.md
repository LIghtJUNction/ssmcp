# SSMCP v0.30.11

## 中文
- 修复 Windows 原生发布门禁中的真实中继测试清理竞态（#241）：显式等待测试连接释放资源。v0.30.10 候选未通过双 Windows 门禁，保持原标签且未发布，本版本重新进行全部平台验收。
- 新增受授权云沙箱文件上传助手（#238）：标准库 Python 流式上传、源文件校验、明确目标和完成回执，使用既有 HTTPS 传输票据及访问权限；断线按确认偏移恢复，默认保留已有文件。
- 新增有界结构化文件批处理（#240）：一次调用按顺序返回独立文件操作结果，保留逐项权限/账号会话和既有文件安全检查；遇错误、审批、超时或输出上限停止，保留已完成操作的真实结果。
- 中英文贡献说明与问题/PR 模板帮助贡献者提供可复现证据。
- 核心与 Magisk 0.30.11、Android Manager 0.2.22 (34)、非 Root Companion 0.30.11.1 (16) 同步构建；保留上一版设备流量统计和配置。

## English
- Fix the actual Windows-native relay test cleanup race (#241) by joining the test connections before scratch cleanup. The v0.30.10 candidate failed both Windows gates and was never published; its source tag is preserved while this version undergoes all platform gates anew.
- Authorized cloud-sandbox file upload helper (#238): Python standard-library streaming, explicit destination, integrity checks and completion receipts using existing authenticated HTTPS transfer tickets; interrupted transfer resumes the acknowledged offset, with existing destination files preserved by default.
- Bounded structured file batches (#240): ordered per-file operation receipts preserve per-operation authorization, account/session isolation and existing file safeguards. Errors, approval requirements, timeouts and output limits stop subsequent operations, with actual earlier outcomes retained.
- Bilingual contribution guidance, issue and PR templates support reproducible contributions.
- Core and Magisk 0.30.11, Android Manager 0.2.22 (34), and non-root Companion 0.30.11.1 (16) are rebuilt together; device traffic metering and existing configuration remain supported.
