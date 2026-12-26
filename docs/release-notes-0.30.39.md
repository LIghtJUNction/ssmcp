# SSMCP v0.30.39

- **Foreground Rescue Mode (`ssmcp rescue <relay>`)**: One-line foreground-only rescue mode requiring only the target relay address, with zero config file required and automatic cross-platform shell discovery and mounting (Unix `bash`/`zsh`/`sh`/`fish`/`dash`/`ash`/`ksh`/`pwsh`, Windows `pwsh.exe`/`powershell.exe`/`cmd.exe`/Git Bash). Supports `--init` / `--save` to initialize `config.toml`.
- **Terminal QR Code + Link + Code**: Built-in zero-dependency ISO/IEC 18004 QR code encoder renders scannable UTF-8 QR codes alongside the verification link and device authorization code during terminal login.
- **Optional Username**: Bare relay addresses (`ssmcp <server>`, `ssmcp login <server>`, `ssmcp rescue <server>`) now work without a username prefix, using `/tunnel` discovery and transport; `user@server` remains supported when signing into multiple accounts on the same relay simultaneously.
- **Portal Guides**: Updated bilingual web guides (`website/guide-zh.html`, `website/guide-en.html`) for Rescue Mode, optional usernames, and Android QR authorization.
