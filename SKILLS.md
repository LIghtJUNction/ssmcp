---
name: ssmcp
description: Browse resources published by SSMCP, read mounted files, and call MCP or CLI tools on a chosen device. Use when a connected SSMCP shell is available.
---

# SSMCP usage

Read this guide once at the resource-tree root with `read /SKILLS.md`. Reuse the discovered paths and tool schemas while they remain valid. This file is built in and read-only; it needs no mount configuration.

## Discover only the target

1. Run `ls /_hosts` to find connected devices when using an account-level receiver. Run `ls` to see the current publisher's mounts.
2. Run `ls /_hosts/light` to inspect a listed device named `light`. Replace example names with the exact names returned by the shell.
3. Read a listed file with `read /_hosts/light/notes.txt`. Inspect an MCP with `exec /_hosts/light/bash` and retain its tool definitions and any returned `context`.
4. Call the required tool using its advertised name and JSON schema. Inspect additional directories or tools only when the task needs them.

The shell accepts one SSMCP command per call. Its paths describe published resources. Use a mounted CLI tool for operating-system commands, pipelines, or scripts.

## Call a tool

For independent calls with a known schema, use an absolute mount path:

```text
call /_hosts/light/bash bash {"args":["-c","pwd"]}
```

This example requires a listed `bash` mount exposing a tool named `bash`. Each direct call opens and closes a downstream MCP session; a stdio mount starts and stops its process per call. The current shell directory and selection stay unchanged.

For a sequence that needs the same downstream session, select the mount with `exec` and retain the returned context. If the caller opens a fresh MCP session for each tool call, use:

```text
resume CONTEXT call bash {"args":["-c","pwd"]}
```

Replace `CONTEXT` with the exact returned value, including a device prefix such as `light:`. Do not guess IDs. In a persistent MCP session, `call bash {"args":["-c","pwd"]}` uses the current selection.

Preserve the entire tool result, including `content`, `structuredContent`, `isError`, and `_meta`. For CLI tools, inspect `stdout`, `stderr`, and `exitCode`; a successful delivery does not mean the program succeeded.

## Read and edit files

Use paths returned by `ls`. JSON paths support spaces and preserve additional operation fields:

```text
read {"path":"/_hosts/light/files/my notes.txt"}
read {"path":"/_hosts/light/files/image.png","encoding":"base64"}
edit {"path":"/_hosts/light/files/my notes.txt","old_text":"draft","new_text":"reviewed"}
write {"path":"/_hosts/light/files/my notes.txt","text":"replacement"}
create {"path":"/_hosts/light/files/new.txt","text":"new file"}
```

`edit` requires exactly one match; include surrounding text when needed. `write` replaces an existing file, and `create` refuses to overwrite one. Use `base64` instead of `text` for binary writes. File operations are limited to 256 KiB and remain inside their configured mount; read-only mounts reject changes.

## Keep directory state

- `cd PATH` changes the working directory; `cd` returns to the current root.
- `chroot PATH` sets a narrower root. Absolute paths then start there, and `..` stays within it.
- `exec PATH` selects an MCP or enters a Meta directory; bare `exec` clears the MCP selection.
- `enter PATH` saves the current state; `exit` restores it.
- `ls`, `read`, `cd`, `chroot`, `exec`, and `enter` accept a JSON `path` field.

When a state-changing command returns `context`, keep it and use `resume CONTEXT COMMAND` across fresh MCP sessions. Paths in resumed shell results remain relative to that context's root. Contexts belong to the same authenticated account and endpoint and expire after five minutes of inactivity.

## Read mounted skills

A mount named `$skill` exposes a skill through its advertised tools. Run `exec` on its listed path, then use the returned read tool. A `$$skills` directory contains discovered skill mounts; list only the needed collection.

## Recover a connection

If a context expires, reselect the same mount and use the new context. If a device disconnects, refresh `ls /_hosts` and locate the same device before continuing. After a timed-out mutation, inspect the affected file, process, or request before retrying.

A mounted harness controller may provide conversation, workspace, request, and cursor selectors. Use the tool schemas returned by `exec`: select the existing conversation and workspace, read its current request, retain its cursor, and respond to the actual request ID. An ended request requires locating the next request in that same conversation.

Use `help` for syntax details. When a capability or mount is absent, report the observed error and use an authorized available route.
