## Execute a file

A path identifies the executable directly. Programs use an argument array; MCP tool files use the schema returned by read/stat:

```text
exec /_users/<owner>/DEVICE/bash {"args":["-lc","pwd"]}
read /_users/<owner>/DEVICE/p2mcp/list_sessions
exec /_users/<owner>/DEVICE/p2mcp/list_sessions {"workspace":"/absolute/PROJECT"}
```

Only files and directories are exposed. A directory is entered with cd and enumerated with ls. A file with x can be executed without w. MCP/stdio/HTTP are source transports, not additional node kinds. Upstream tool names with path separators are encoded into literal filenames; reuse the returned path without URL-decoding it.

Preserve content, structuredContent, isError, and _meta; display the useful result once. On errors, read text content too. Native executable results contain stdout, stderr, and exitCode. Execution is never automatically replayed after a timeout or disconnected session. Inspect the actual result before explicitly retrying a mutation.

## Read and edit mounted files

Use listed paths. JSON form preserves whitespace and operation fields:

```text
read {"path":"/_users/<owner>/DEVICE/files/my notes.txt"}
read {"path":"/_users/<owner>/DEVICE/files/image.png","encoding":"base64"}
edit {"path":"/_users/<owner>/DEVICE/files/my notes.txt","old_text":"draft","new_text":"reviewed"}
write {"path":"/_users/<owner>/DEVICE/files/my notes.txt","text":"replacement"}
create {"path":"/_users/<owner>/DEVICE/files/new.txt","text":"new file"}
```

`edit` requires one exact match; include surrounding text when needed. `write` replaces an existing file; `create` refuses to overwrite one. For binary writes, use `base64` instead of `text`. Whole-file reads and replacement payloads are limited to 256 KiB. File operations remain inside the mount; read-only mounts reject every change, including append.

### Read only new bytes and append records

Use a byte offset when following an append-only log:

```text
read {"path":"/_users/<owner>/DEVICE/files/conversation.txt","offset":0,"limit":65536}
append {"path":"/_users/<owner>/DEVICE/files/conversation.txt","text":"B: Received.\n"}
```

A ranged read returns `offset`, `next_offset`, `size`, and `eof` alongside `text` or `base64`. Save `next_offset` independently for each reader and pass it as the next `offset`. Offsets and limits count UTF-8 bytes, not characters. Text reads stop before a character split by the limit; a limit too small to fit the next character is an error. Use base64 for arbitrary binary ranges. The limit is 1–262144 bytes, defaults to 256 KiB, and bounds each call even when the complete file is larger.

`eof` means the read reached the size observed when that call started. New bytes may arrive afterward. An offset beyond the current size is an error; inspect the file before restarting at zero. A byte offset does not identify a file version: after a rotation, replacement, or edit of earlier text, inspect the new file and reset the cursor deliberately.

`append` adds exactly the supplied bytes to an existing regular file using an OS append write. It does not create files, add a newline, or replace prior content. Each payload is at most 256 KiB; the resulting file may be larger. Its receipt reports `bytes_written` and an observed `size`; concurrent writers can advance that size, so it is not a private record boundary.

Keep a unique message marker when retries matter. A failed or timed-out append may already have written bytes: inspect the log before retrying. This command does not provide exactly-once delivery or synchronize an editor that saves an older whole-file buffer. Refresh such editors before saving, and coordinate whole-file edits with the other writers.

A skill is an ordinary directory: read its SKILL.md using the listed path. Other files in the package use the same read/ls commands.
