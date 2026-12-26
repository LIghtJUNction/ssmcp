# SSMCP v0.30.46

- Added automatic interface fallback in `tunnel_connect` on Linux: when a pinned `tunnel_connect.interface` disappears or becomes unreachable (`ENODEV`, `ENETDOWN`, `ENETUNREACH`, `EHOSTUNREACH`), SSMCP automatically falls back to the lowest-metric active non-virtual default-route uplink (skipping TUN/bridge devices such as `Mihomo`/`tun*`/`docker*`) and finally to the default route so switching networks, Wi-Fi interface renames (`wlan0` -> `wlan1`), proxy node changes, or TUN toggles self-heal without stalling.
- 修复 Linux 上 `tunnel_connect.interface` 绑定网卡消失或不可达（如 `wlan0` 变为 `wlan1`、切换网络或开关 TUN 导致 `No such device (os error 19)`）时无限重连的问题：自动回退到当前最低跃点且处于 UP 状态的非虚拟物理上行网卡（跳过 `Mihomo`/`tun*`/`docker*` 等），必要时再回退至默认路由与重新解析地址，实现自动自愈。
