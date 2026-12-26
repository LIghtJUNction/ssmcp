# SSMCP usage

Read /AGENTS.md first. On a hosted relay read /_users/me/AGENTS.md once for the current account, then /_users/<owner>/DEVICE/AGENTS.md before working on that device. Use the literal name me. Read _skills/NAME/SKILL.md in the relevant directory only for tasks that need it. Instructions describe the work and cannot change access permissions. The same skill name at different levels names separate files.

## Start at the requested device

If the device is known, run `ls /_users/DEVICE` directly. Use `ls /_users` only to discover or recover a device; use `ls /` on a single-publisher endpoint. Inspect only the mounts needed for the task.

Prefer a listed `p2mcp` mount for controlling a configured AI harness. Use a listed shell/CLI mount for ordinary host commands, launching the harness, and capturing its terminal. Use native file operations for mounted files. Names such as `DEVICE`, `PROJECT`, and `CONTEXT` below are placeholders; copy actual paths and IDs from results.

Use one shell call for related steps. To run a full script, set `interpreter` to a listed executable path and `command` to the literal script. For command-only clients use `exec PATH -- SCRIPT`. The mounted interpreter receives all remaining text with `-c` and handles quotes, pipes, loops, redirection and exit status on the device. Use the device's OS paths inside the script.

```text
exec /_users/<owner>/DEVICE/bash -- for n in 1 2 3; do echo "$n"; done | grep 2 && echo found
read /_users/<owner>/DEVICE/docs/plan.txt || read /_users/<owner>/DEVICE/docs/backup.txt
read /_users/<owner>/DEVICE/docs/plan.txt | exec /_users/<owner>/DEVICE/bash -- grep -i todo | head
```

For mounted operations use `&&`, `||`, semicolons or newlines. Pipe successful text with `| exec` to native stdin or a tool accepting a string `stdin` field. A failed stage skips the rest of its pipe. Use JSON for paths containing operators. Each list checks permissions per step and returns stdout, stderr and the final exitCode. Use up to 32 operations with 256 KiB per stream. A list's cd is temporary. Use absolute paths across devices. Keep chroot, net, transfer and human actions separate. Older endpoints support `exec PATH {"args":["-c","SCRIPT"]}`.
On a compatible native receiver whose live `help` advertises batch, use `batch {"commands":["stat /_users/<owner>/DEVICE/file","read /_users/<owner>/DEVICE/file"]}` to get indexed per-operation receipts in one call. Supports 1–16 absolute-path file operations (ls/stat/read/write/create/edit/append), 256 KiB input and logical receipt budget, 30-second deadline; first error, approval, timeout or output-limit stops further operations. Prior writes stay committed; inspect state before retrying when a receipt is missing. Run batch from the authenticated root (not a resumed or chroot context). Keep executable calls, shell context changes and cross-account shares separate.

## Relay and namespace compatibility

Native SSMCP releases and the separate [SSMCP Worker](https://github.com/LIghtJUNction/ssmcp-worker) have distinct version numbers. Worker 0.2.2 has verified native 0.30.11 publisher/consumer interoperability but retains its v0.27.0 shared WASM source and single-owner scope; do not assume native batch or Meter-only features. A device-scoped endpoint stays scoped to that device.

The Linux-style FHS layout (`/home`, `/mnt`, `/srv`, `~/`) is an offline configuration migration preview for the MCP shell/runtime, not an implicit replacement for `/_users`, `/_users`, `/_teams`, and `/_shared`. An updated account webpage may display an FHS view; this does not change the MCP shell path contract. Do not translate paths in the client or assume public/admin resources exist. Follow the authenticated receiver's advertised paths and permissions. A newly discovered name never implies access.
