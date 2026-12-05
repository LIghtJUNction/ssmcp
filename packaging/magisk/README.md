# SSMCP for KernelSU and Magisk

Install `ssmcp-magisk-arm64.zip` on an arm64 Android 8+ device. The module keeps the first-run guide at `/data/adb/ssmcp/FIRST-RUN.txt`.

## Configure the publisher

1. Open **Action → Edit configuration**. Uncomment `[background]` and `target`, then set `target` to your connection name and receiver in `name@host` form. Save the configuration.
2. Select **Start service**. On first use, approve the GitHub authorization in your browser. The receiver binds the connection name to your account and the service starts automatically. Check the connection status and recent logs. The publisher also starts at boot unless paused from the menu.

The bundled config mounts `/mcp/bin/!sh` using Android's `/system/bin/sh`. This shell runs with the module user's root privileges. An upgrade refreshes stock configs and removes obsolete manual-login fields from customized configs while preserving their mounts, environment, and startup commands.

## Action menu

Action opens a local browser menu with the GitHub guide, service controls, and **重新初始化** (Reinitialize). Run `action.sh` in an interactive root terminal for the same choices without a browser. The module description shows the connected receiver when its tunnel is online, the connecting state while it retries, and a red ❌ when stopped.

The action menu supports English and Simplified Chinese. The browser follows its preferred language and has a language selector. The terminal menu and setup guide follow Android's language. Set `SSMCP_LANG=en` or `SSMCP_LANG=zh-CN` to override the language when running `action.sh` from a terminal.

Reinitializing stops the publisher and clears the contents of `/data/adb/ssmcp`, including custom configuration, saved OAuth sign-in, and logs. It restores `config.toml`, `start.sh`, `ssmcp.env`, and `FIRST-RUN.txt` from the installed module. The service stays stopped until you configure it, select **Start service**, and authorize the connection again.

The service log is `/data/adb/ssmcp/service.log`. The current file and two rotated copies are each capped at 256 KiB. Use `service.log.1` for the most recent previous portion. The local Action menu shows recent logs and refreshes them while the menu is open.

## Build

Set `ANDROID_NDK_HOME` to the installed NDK, then run `kam build packaging/magisk`. The build produces `packaging/magisk/dist/ssmcp-magisk-arm64.zip`.
