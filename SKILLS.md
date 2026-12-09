---
name: ssmcp
description: Browse mounted files and tools on a chosen device, or control Codex, Claude Code, and other configured harnesses through a published p2mcp mount. Use when an SSMCP shell is available.
---

# SSMCP usage

Read this guide once with `read {"path":"/SKILLS.md"}` at the resource-tree root. Reuse known paths, tool schemas, and live contexts. The guide is available without mount configuration. On sites with an online editor, administrators can update it from the website.

## Start at the requested device

If the device is known, run `ls /_hosts/DEVICE` directly. Use `ls /_hosts` only to discover or recover a device; use `ls /` on a single-publisher endpoint. Inspect only the mounts needed for the task.

Prefer a listed `p2mcp` mount for controlling a configured AI harness. Use a listed shell/CLI mount for ordinary host commands, launching the harness, and capturing its terminal. Use native file operations for mounted files. Names such as `DEVICE`, `PROJECT`, and `CONTEXT` below are placeholders; copy actual paths and IDs from results.

SSMCP accepts one resource-shell command per call. Its paths identify published resources, not arbitrary OS paths. Run OS commands, pipelines, and scripts through an advertised CLI tool.

## Control a harness with p2mcp

p2mcp forwards the harness's model requests to you. Complete the loop: receive a request, respond with native tool calls, read their results, and continue the same conversation.

### Locate or launch one conversation

Select the listed controller once and retain its tool schemas and returned context:

```text
exec /_hosts/DEVICE/p2mcp
resume CONTEXT call list_sessions {"workspace":"/absolute/PROJECT","active":true}
```

Match the exact workspace and task preview before taking control. Reuse the intended conversation unless the user requested a new one. A single active request can still belong to another task. `list_models` is useful only when the configured model itself needs discovery or diagnosis.

An empty active list can mean that the harness is executing a tool or retrying. If its conversation ID is known, receive from that conversation with a bounded wait. Otherwise, query the same workspace without the active filter and check the intended process before creating a replacement.

After confirming that no reusable harness exists and the task permits a new session, launch the configured harness on that device using a published execution capability:

```sh
p2mcp wrap codex -C /absolute/PROJECT "AUTHORIZED TASK"
```

Use a real PTY or an installed terminal for an interactive harness, retain its process identity, and preserve its configured permissions. A non-interactive task may use the harness's advertised batch mode. After an uncertain launch, check the process and filtered sessions before launching again. Inspect `wrap --help` or the harness's help only when its invocation is unknown.

### Read the request without dumping the tool catalog

Start with the selected active request:

```text
resume CONTEXT call receive {"request_id":"REQUEST_ID","include_tools":false}
resume CONTEXT call inspect_request {"request_id":"REQUEST_ID","path":"/tools","limit":16384}
```

Read the native instructions and relevant messages. Inspect only the tool definitions needed for the next action. `inspect_request` uses a JSON Pointer inside the native request; `/tools` is not inside the receive envelope. Follow `next_offset` with the same request and path when a page is incomplete; use `/tools/INDEX` after locating an entry. Partial inspection does not produce a context cursor. For a large message history, inspect `/input` (or the protocol\'s actual message field) and its entries in bounded pages. Reuse a receive cursor only after the preceding context has been retained or reconstructed.

Retain the complete receive result and its `cursor`. Prefer `structuredContent`, parsing text only when it is absent. Keep raw results available without printing both copies, the entire tool catalog, or binary data into the conversation. Do not omit instructions or tool results needed to choose the next action.

### Respond, inspect results, and repeat

Use the actual native tool name and schema. For a request that advertises `exec_command`, a minimal read-only call is:

```text
resume CONTEXT call respond {"request_id":"REQUEST_ID","text":"I will inspect the project.","tool_calls":[{"id":"UNIQUE_CALL_ID","name":"exec_command","type":"function","arguments":{"cmd":"pwd","workdir":"/absolute/PROJECT","yield_time_ms":1000,"max_output_tokens":1000}}]}
resume CONTEXT call receive {"conversation_id":"CONVERSATION_ID","cursor":"CURSOR","include_tools":false,"wait_ms":10000}
```

Generate a fresh tool-call ID and preserve an advertised namespace. Function tools use `arguments`; custom tools use `type: "custom"` and raw `input`. Do not substitute a shell command for a native tool whose schema differs.

Keep `conversation_id` across turns. Each response or retry can create a new `request_id`; respond to the newly returned active request. `session_id` is a legacy request-ID alias, not the conversation ID. Use `session_hash` by itself when choosing the short-ID form.

Inspect exit codes and actual outputs before proceeding. `delivered: true` means the response reached the harness. Continue until the requested task is complete and checked, then send final text through `respond`. If a request ended, receive the next active request in the same conversation; never repeat a completed mutation merely to recover control. Omit `cursor` to recover a full view when the preceding context has been lost.

## Call other mounted tools

After discovering a mount and its schema, independent calls can use an absolute path:

```text
call /_hosts/DEVICE/bash bash {"args":["-c","pwd"]}
```

This example requires a listed `bash` mount exposing `bash(args)`. A direct call opens and closes a downstream MCP session; a stdio mount starts and stops its process per call. For repeated calls needing the same downstream session, select the mount with `exec` and reuse its returned context:

```text
resume CONTEXT call bash {"args":["-c","pwd"]}
```

Preserve `content`, `structuredContent`, `isError`, and `_meta`; display only the useful result. On errors, read the text content too. For CLI tools, inspect `stdout`, `stderr`, and `exitCode`.

## Read and edit mounted files

Use listed paths. JSON form preserves whitespace and operation fields:

```text
read {"path":"/_hosts/DEVICE/files/my notes.txt"}
read {"path":"/_hosts/DEVICE/files/image.png","encoding":"base64"}
edit {"path":"/_hosts/DEVICE/files/my notes.txt","old_text":"draft","new_text":"reviewed"}
write {"path":"/_hosts/DEVICE/files/my notes.txt","text":"replacement"}
create {"path":"/_hosts/DEVICE/files/new.txt","text":"new file"}
```

`edit` requires one exact match; include surrounding text when needed. `write` replaces an existing file; `create` refuses to overwrite one. For binary writes, use `base64` instead of `text`. Whole-file reads and replacement payloads are limited to 256 KiB. File operations remain inside the mount; read-only mounts reject every change, including append.

### Read only new bytes and append records

Use a byte offset when following an append-only log:

```text
read {"path":"/_hosts/DEVICE/files/conversation.txt","offset":0,"limit":65536}
append {"path":"/_hosts/DEVICE/files/conversation.txt","text":"B: Received.\n"}
```

A ranged read returns `offset`, `next_offset`, `size`, and `eof` alongside `text` or `base64`. Save `next_offset` independently for each reader and pass it as the next `offset`. Offsets and limits count UTF-8 bytes, not characters. Text reads stop before a character split by the limit; a limit too small to fit the next character is an error. Use base64 for arbitrary binary ranges. The limit is 1–262144 bytes, defaults to 256 KiB, and bounds each call even when the complete file is larger.

`eof` means the read reached the size observed when that call started. New bytes may arrive afterward. An offset beyond the current size is an error; inspect the file before restarting at zero. A byte offset does not identify a file version: after a rotation, replacement, or edit of earlier text, inspect the new file and reset the cursor deliberately.

`append` adds exactly the supplied bytes to an existing regular file using an OS append write. It does not create files, add a newline, or replace prior content. Each payload is at most 256 KiB; the resulting file may be larger. Its receipt reports `bytes_written` and an observed `size`; concurrent writers can advance that size, so it is not a private record boundary.

Keep a unique message marker when retries matter. A failed or timed-out append may already have written bytes: inspect the log before retrying. This command does not provide exactly-once delivery or synchronize an editor that saves an older whole-file buffer. Refresh such editors before saving, and coordinate whole-file edits with the other writers.

For a listed `$skill` mount, use `exec` and its advertised read tool. List a `$$skills` collection only when a required skill needs discovery.

## Transfer large files

For files selected from a ChatGPT conversation or Library, prefer the root MCP `receive_file` tool when it is advertised. Follow the client-visible `file` parameter: if it asks for an absolute local path, materialize the selected file when necessary and pass its existing absolute filesystem path; do not pass its file ID or a `sandbox:` link in that field. If the client accepts a selected file reference, use that reference. Let the client expand the input through `openai/fileParams` into the `file` object received by SSMCP. Pass an explicit destination such as `/_hosts/PHONE/transfers/video.mp4`. The server fetches the file and forwards it through the existing device connection, so the sandbox does not need to reach the upload URL.

Never fabricate a `download_url` from a file ID, `sandbox:` path or `sediment:` URI. Optional expected size and SHA-256 must come from actual file metadata. Keep `overwrite` false unless replacement is intended. Use `transfer status ID` until `complete`; `downloading` and `running` are progress states. Use `transfer list` after a lost receipt, and `transfer cancel ID` to stop it. Signed URLs never belong in user-facing output. A stale connector catalog may need tool discovery refreshed; an expired source URL needs a fresh platform reference. Both receiver and destination publisher need v0.17.0 or later for this tool. See [file transfer](docs/file-transfer.md#receive-a-chatgpt-file) for limits and recovery.

If a client already has a real platform-provided HTTPS reference, the root shell accepts `receive_file JSON` with the same expanded object containing `download_url` and `file_id`. The shell does not expand local paths or file IDs. For an unexpanded-input or invalid-identifier error, reselect the file using the dedicated tool and its advertised input type; preserve a valid source file instead of regenerating it or retrying sandbox HTTP uploads.

For a file already on one of your connected devices, use `transfer` to copy it to another configured native mount:

```text
transfer /_hosts/PHONE/transfers/video.mp4 /_hosts/COMPUTER/transfers/video.mp4
transfer {"source":"/_hosts/COMPUTER/transfers/演示 视频.mp4","destination":"/_hosts/PHONE/transfers/演示 视频.mp4","overwrite":false}
transfer status ID
transfer list
transfer resume ID
transfer cancel ID
```

The command returns a background job immediately. The receiver streams bytes through the existing publisher connections. `status: "complete"` confirms the destination's length and SHA-256 check and atomic publication. `offset` is the last byte count confirmed by the destination; `transferred_bytes` counts bytes read by the forwarding stream, including any bytes retransmitted during recovery, and does not prove publication. Use `list` if the initial response was lost, and resume only a `paused` job. The job is bound to the exact credential that created it, expires within 15 minutes, and is held in memory. Restarting a receiver or publisher requires a new transfer. Cancellation removes an unfinished upload; if publication has already completed, the result remains `complete` and the destination stays intact.

For a file on the HTTP client's machine, use a transfer URL for screenshots, recordings, archives, or other binary files. One short MCP command prepares a transfer; the file bytes travel directly over HTTPS instead of through base64 tool arguments. Both receiver and publisher must support this feature, and the file must be inside an explicitly configured native mount.

Call these commands at the root shell with your own device's absolute mounted path:

```text
upload {"path":"/_hosts/DEVICE/files/archive.bin","size":17825792,"sha256":"<64 lowercase hexadecimal characters>","overwrite":false}
download {"path":"/_hosts/DEVICE/files/archive.bin"}
```

Use the exact `url` returned in `structuredContent`. Upload raw bytes with HTTP PUT and a known Content-Length; download with GET. These temporary URLs authorize one file and direction, expire within 15 minutes, and must be kept private. They do not disclose the original bearer token. If the result contains `requires_authorization: true`, every GET, PUT, HEAD, or DELETE must include `Authorization: Bearer <the token that created the URL>`; this applies to WAG workload transfers, and a renewed token requires a new URL. Transfers support files up to 8 GiB; original credentials, access permissions, and mount restrictions remain enforced.

For an interrupted upload, HEAD the URL and read `Upload-Offset`, `Upload-Length`, and `Upload-Complete`. If incomplete, PUT the remaining file bytes with the exact `Upload-Offset` and that segment's Content-Length. A mismatched offset or a PUT after completion returns 409 without a second write. Verify the final receipt and SHA-256; do not repeat a whole upload blindly after a lost response. GET supports a single byte range for download resumption. DELETE cancels an unfinished upload.

The destination becomes visible only after length and SHA-256 verification. By default an existing file is never overwritten; `overwrite: true` requires an existing regular file and rejects concurrent destination changes. Relative paths, shared `/_users` paths, and root-context `resume CONTEXT ...` wrappers are unsupported for these commands. A restart invalidates in-memory transfer state, so obtain a fresh URL afterward. See [file transfer](docs/file-transfer.md) for complete requests and recovery examples.

## Keep state and recover

- `cd PATH` changes directory; bare `cd` returns to the current root.
- `chroot PATH` narrows the session root; `..` cannot escape it.
- `exec PATH` selects an MCP or enters a Meta directory; bare `exec` clears the selection.
- `enter PATH` saves the current state; `exit` restores it.
- `ls`, `read`, `cd`, `chroot`, `exec`, and `enter` accept JSON `path` fields.

When a command returns `context`, retain its complete value, including a device prefix. Use `resume CONTEXT COMMAND` across fresh MCP sessions. Paths remain relative to that context's root. Contexts belong to the same account and endpoint and expire after five idle minutes; reselect the same mount if one expires.

If a device disconnects, locate that same device again and recover the intended conversation. After a timed-out mutation, inspect its actual file, process, or request before retrying. Use `help` for a concrete syntax question, and an authorized alternative only when a required capability is absent or fails.

Treat separate SSMCP deployments independently. Keep their URLs, authentication, contexts, account data, and human-action links tied to the originating instance.

## Control an already connected Android phone

Use the phone's listed shell mount directly. A published layout can expose `/_hosts/default/bin/!sh` with a `sh` tool and `args` array; retain the actual discovered device and tool schema instead of assuming this layout for every phone. Confirm the model with `getprop ro.product.model` and inspect a screenshot or UI dump before acting. Once the phone entry is known, do not search a different computer for ADB.

For Unicode input through an installed Termux API, check whether clipboard writes are restricted to foreground use. A successful command exit alone does not prove that the clipboard changed. Bring the permitted clipboard app to the foreground, set the text, compare the clipboard with the intended text, and return to the verified target. Inspect the composer before sending. Preserve the existing permission policy; restore the user's screen after the operation.

## Screenshots and bounded output

Capture the actual harness terminal when a screenshot is requested. Use the available desktop backend and the installed tools' current interface; window-manager syntax varies by version. Capture a readable window or region, check for overlays, and restore temporary focus or display changes. Do not draw a replacement terminal image.

CLI output is limited to 256 KiB per stream. Save a screenshot once in an explicitly mounted directory, request a download URL, and fetch the binary directly over HTTPS. Keep image data out of printed text and return the actual image artifact. On an older deployment without transfer URLs, use bounded native ranged reads; base64 adds about one third to the size, and connector argument limits may be smaller than SSMCP limits. Do not assume that a large CLI base64 string will fit in one tool call.


## Users, access permissions, and human actions

On an account receiver with its access service enabled, `/_host` selects this session's own device and `/_hosts` lists your connected devices. `/_users` lists your own account and users who explicitly made their connection name public. A visible name does not grant access to its resources.

`/_users/NAME/` is the permitted projection of that user's ordinary mount root. Root entries beginning with `_` are excluded, and reserved namespaces cannot be entered through this projection. Use `/_users/NAME/~DEVICE/PATH` when sharing or accessing a specific device. These paths describe SSMCP mounts; local filesystem paths must first be explicitly mounted.

Mounts accept the existing string syntax or a parameter table:

```toml
[mounts]
"/notes" = { resource = "dir:/srv/notes", read_only = true }
```

`read_only` is a publisher-enforced ceiling inherited by child mounts. It cannot be widened by sharing, chmod, or a password unlock. Ordinary MCP/CLI tool execution is restricted on a read-only mount; native file reads and explicitly supported built-in reads remain available. The mount table accepts `resource` and `read_only`; configure virtual Linux permissions through the receiver's `chmod` or `access` command.

Resource modes use owner/group/other `rwx` bits and default to `700`. Files require `r` to read and `w` to modify. Directory listing uses `r`; traversal uses `x`; creating entries also requires directory `w`. Generic MCP calls require both `w` and `x` and must pass read-only and lock checks. Permissions are rechecked on every operation, including resumed contexts and existing MCP sessions.

Use the receiver's shell commands to request human-approved changes:

```text
chmod {"path":"/_hosts/DEVICE/notes","mode":"750","group":["alice"]}
share {"path":"/_hosts/DEVICE/notes","user":"alice","permissions":"r-x","expires_in":604800}
lock {"path":"/_hosts/DEVICE/notes"}
access {"kind":"permissions","path":"/_hosts/DEVICE/notes","read_only":true}
access {"kind":"change_password","path":"/_hosts/DEVICE/notes"}
access {"kind":"reset_password","path":"/_hosts/DEVICE/notes"}
access {"kind":"remove_password","path":"/_hosts/DEVICE/notes"}
access {"kind":"revoke","path":"/_hosts/DEVICE/notes","user":"alice"}
user {"visible":true}
```

The server returns `status: "human_action_required"`, an `action_id`, a same-instance `url`, and `expires_at`. Deliver that exact URL to the user. The person must open it and authenticate as the expected account before confirming or entering a password. Do not collect passwords in chat, place them in MCP arguments, or submit the human decision for the user. Check the actual decision with `action ACTION_ID`; a timeout or an unchanged `pending` status is not approval.

Actions expire after ten minutes and can succeed once. Permission changes and stale recipient identities require a fresh request. Password locks add a condition to existing permission; knowing the password does not grant access. Unlocks are tied to the initiating account, client authorization, resource, and lock version for up to thirty minutes, bounded by the client authorization lifetime. After a human unlock, retry from the original client. Password changes, resets, or access changes can invalidate previous unlocks. Action results never contain passwords.

For generic questions, use a confirmation or a fixed set of choices:

```text
human {"kind":"confirm","question":"Continue with this operation?"}
human {"kind":"choice","question":"Which option should be used?","choices":["Option A","Option B"]}
action ACTION_ID
```

A generic answer records the human's choice. Subsequent work still uses the appropriate tool and that tool's permissions. Use resource-specific actions for sharing, mode changes, and password management so the confirmation is bound to the resource and proposed change.

Human pages use `/_/actions/ID`, or `/ssmcp/_/actions/ID` on an instance configured with that prefix. Keep links, authentication, permissions, and action results within the originating instance. Never substitute a link from another SSMCP deployment. See `docs/access.md` for the complete workflow and permission table.
