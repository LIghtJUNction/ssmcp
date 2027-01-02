# ssmcp v0.30.81

## Improvements

- **SSH-style remote execution & forwarding**: Added `ssh [-s SHELL] HOST [--] CMD`, `ssh OWNER@HOST CMD`, `ssh -L [BIND:]LPORT:RHOST:RPORT [-H SRC] VIA`, and `ssh -D [BIND:]LPORT [-H SRC] VIA` directly mapped to existing device execution and `net` forwarding/SOCKS5 primitives, with automatic shell detection (`bash`/`sh`/`pwsh`/`cmd`).
- **SCP/CP file transfer shorthand**: Added `scp [-f] SRC DST` and `cp [-f] SRC DST` aliases for `transfer`, supporting `DEVICE:/MOUNT/file` and `OWNER@DEVICE:/MOUNT/file` shorthand alongside `/_users/OWNER/DEVICE/MOUNT/file`.
- **POSIX CLI alignment**: Unified `ls [-la]`, `mkdir [-p]`, `mv FROM TO`, `rm [-rf]`, `touch`, `chmod MODE PATH`, `whoami`, `agent name/send`, and `-h`/`--help` across local and relay shells while preserving full backwards compatibility with JSON syntax.
- **Layered `help` output**: Condensed top-level `help` into grouped quick-reference sections with topic drill-down (`help files`, `help ssh`, `help share`) and refreshed the MCP `shell` tool description.
