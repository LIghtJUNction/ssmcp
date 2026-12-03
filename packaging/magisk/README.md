# SSMCP for KernelSU and Magisk

Install `ssmcp-magisk-arm64.zip` on an arm64 Android 8+ device. The module shows a text guide on the first installation and keeps it at `/data/adb/ssmcp/FIRST-RUN.txt`.

As root, edit `/data/adb/ssmcp/config.toml` to define your resources and mounts. Edit `/data/adb/ssmcp/start.sh` to set the token and connection command, then reboot.

```sh
export SSMCP_TOKEN='your-ssmcp-token'
set -- ssmcp -F "$SSMCP_STATE/config.toml" alice@ssmcp.lmm.best
```

The module runs the configured command at boot. The client reads resources on the Android device and connects directly to the selected receiving daemon. It retries failed connections and writes the connection output to `/data/adb/ssmcp/service.log`. The startup command is empty until you edit it. Updates preserve the startup script, TOML configuration, guide, and any older `ssmcp.rc` in that directory.

Build with `kam build --release packaging/magisk` and set `ANDROID_NDK_HOME` to an installed NDK.
