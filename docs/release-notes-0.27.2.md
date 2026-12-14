# SSMCP 0.27.2

## 中文

Android 模块现在为每条 sudo 命令分配独立的临时目录。请在提权后的命令中使用 `$TMPDIR`。命令结束后目录自动清理。服务意外中断时，下一次 sudo 会回收已失去锁的临时目录。

跨服务重启的手动更新可以使用 [单个更新目录](https://github.com/LIghtJUNction/ssmcp/blob/v0.27.2/packaging/magisk/README.md#maintenance-files)。确认新版本正常运行或回滚成功后，再释放目录。未完成的更新会保留恢复文件，并阻止重复创建。安装程序不会扫描删除 `/data/adb` 下来源不明的旧备份。

Windows 安装器会在下次成功安装时，重试清理此前被占用且内容未变的已替换程序。未标记的备份和失败回滚文件会保留。

Android 管理应用仍为 0.2.9。刷入新模块并重启后，新的临时目录规则生效。

## English

Android sudo requests now get separate temporary directories. Use `$TMPDIR` inside the privileged command. SSMCP removes the directory on exit and reclaims abandoned directories on the next sudo request.

[Manual updates](https://github.com/LIghtJUNction/ssmcp/blob/v0.27.2/packaging/magisk/README.md#maintenance-files) that span a publisher restart have one staging slot. Release it after checking the new installation or completing recovery. Unfinished updates keep their rollback files. Older unrecognized backups are left alone.

The Windows installer retries cleanup of retired, unchanged binaries after a successful installation. Unmarked backups and failed rollback files are preserved.

The Android manager remains at 0.2.9. Install the updated module and reboot to activate the changes.

[Checksums](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2/SHA256SUMS) · [Build manifest](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2/RELEASE-MANIFEST.json)
