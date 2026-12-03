# SSMCP for KernelSU and Magisk

Install `ssmcp-magisk-arm64.zip` on an arm64 Android 8+ device. The module keeps the first-run guide at `/data/adb/ssmcp/FIRST-RUN.txt`.

## Configure the publisher

1. As root, edit `/data/adb/ssmcp/start.sh`. Uncomment the `set --` line and replace the example account and hostname.
2. Put a receiver-issued token in `/data/adb/ssmcp/ssmcp.env`, then enable the matching profile's `token_env` in `config.toml`. For OAuth, leave `token_env` commented and authorize the publisher first.
3. Open the module's **Action** button and select **启动服务**. The same publisher runs at boot unless you stopped it from the menu.

The default `config.toml` publishes `/mcp/bin/!sh` using Android's `/system/bin/sh`. This shell has the module user's root privileges on the device. To add resources or change paths, edit `/data/adb/ssmcp/config.toml`. Updates preserve your existing configuration, environment, and startup script.

## Action menu

Action opens a local browser menu with four choices: the GitHub guide, start, stop, and service status. Run `action.sh` in an interactive root terminal for the same choices without a browser. The module description shows the connected receiver when its tunnel is online, the connecting state while it retries, and a red ❌ when stopped.

The service log is `/data/adb/ssmcp/service.log`. The current file and two rotated copies are each capped at 256 KiB. Use `service.log.1` for the most recent previous portion. The module does not expose log contents through its browser menu.

## Build

Set `ANDROID_NDK_HOME` to the installed NDK, then run `kam build packaging/magisk`. The build produces `packaging/magisk/dist/ssmcp-magisk-arm64.zip`.
