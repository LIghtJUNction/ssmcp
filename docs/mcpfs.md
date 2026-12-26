# One file tree: shell and FUSE

[简体中文](mcpfs.zh-CN.md) · [Getting started](getting-started.md)

SSMCP 0.20.0 exposes files, directories, and permission bits. The online MCP endpoint has one `shell` tool. Linux can mount the same paths with the integrated OpenAI mcpfs helper and FUSE adapter. `/team/notes/search` stays `/team/notes/search`; mounting it does not add category directories or replace slashes with colons.

## Architecture: one proxy, two views

`mcpfs` neither publishes a FUSE directory to the relay nor mounts FUSE before publishing. When a publisher starts, `config.toml` and `config.d/*.toml` (including enabled plugin fragments) build one in-process `PublisherProxy`, and both outputs consume that same proxy in parallel:

```text
config.toml + config.d/*.toml (including plugin fragments)
                 │
                 ▼
          PublisherProxy (virtual tree + shared file/MCP operation layer)
            ├── tunnel::Client ──▶ HTTPS tunnel ──▶ ssmcpd ──▶ remote MCP `shell`
            └── mcpfs::Service ──▶ Linux FUSE   ──▶ local directory (e.g. ~/MCP, optional)
```

- **Publishing does not depend on FUSE**: the relay and remote agents talk directly to `PublisherProxy`. If `[mcpfs]` is omitted, fails to mount, or is manually unmounted, remote publishing continues unaffected.
- **The local mount is a live projection**: reading, writing, or invoking tools under the local mount calls the same `PublisherProxy` operation layer ([src/client/mcpfs.rs](../src/client/mcpfs.rs)). Reloading configuration or toggling plugins updates both the remote `shell` and the local directory together.
- **Two distinct mount directions**:
  - **Publisher-side local mount** (`[mcpfs]` or `ssmcp mount ~/MCP`): projects the publisher's own tree as a local Linux directory.
  - **Consumer-side remote mount** (`ssmcp mount ~/RemoteMCP --remote https://.../mcp --token-env ...`): projects an already published remote `shell` tree onto another Linux machine.
- **Path conventions**: SSMCP has **no hard-coded default mount directory**. Automatic mounting is off unless `[mcpfs]` is configured, and `directory` is required when enabled. Documentation recommends `~/MCP` for the local publishing tree and `~/RemoteMCP` for a remote consumer tree; `[mcpfs]` can live in `~/.config/ssmcp/config.toml` or a sibling fragment such as `~/.config/ssmcp/config.d/50-mcpfs.toml`.
- **Disk usage and retention boundary**: a FUSE mount does not duplicate backing data on disk; it projects the real backing folder (for example, `"/transfers"`). SSMCP only reaps expired/incomplete transfer staging tickets and **never silently deletes completed ordinary files** in mounted directories. For high-churn transfer directories, pair them with host-side age/size retention tooling (trash-first, skipping open or pinned files).

## Configure the tree

Local paths are inspected to determine whether they are files or directories. An empty source creates a virtual directory. A directory containing `SKILL.md` is an ordinary directory.

```toml
[mounts]
"/notes" = { source = "./notes", mode = "0755" }
"/guide.txt" = { source = "./guide.txt", mode = "0444" }
"/skills" = "./skills"
"/empty" = { mode = "0555" }
```

Create the sources beside `config.toml` before mounting:

```sh
mkdir -p notes skills
printf 'A note\n' > notes/today.txt
printf 'Shared guide\n' > guide.txt
```

`source` is relative to the configuration file unless it is absolute. `mode` limits the permissions of that mounted node; it does not change the source's OS permissions. A directory's mode is not a recursive permission mask for its children. For example, removing directory `w` prevents creating or atomically replacing entries, while an existing child file's `w` still controls appending to that file.

An MCP connection is also a directory. Register its connection and use an explicit `resource:` source reference:

```toml
[resources."/services/notes"]
url = "http://127.0.0.1:3000/mcp"

[mounts]
"/notes-service" = "resource:/services/notes"
```

Merge the entries into an existing `[mounts]` table. `resource:` identifies a configured connection; an absolute local path remains a local path. The HTTP service must already be running. A stdio connection instead uses its normal `command` and `args` resource definition. A `search` tool becomes `/notes-service/search`, an executable file. Advertised resource files appear beside it. A native executable can be mounted by its ordinary local path.

## Use the local shell without logging in

```sh
ssmcp -F ./config.toml shell 'ls /'
ssmcp -F ./config.toml shell 'stat /notes/today.txt'
ssmcp -F ./config.toml shell 'read /notes/today.txt'
ssmcp -F ./config.toml shell 'write {"path":"/notes/today.txt","text":"Updated note\n"}'
```

These commands use local configuration and exit after one operation. They do not start a publisher or require a receiver. Add `--target ALIAS` after `shell` when you need that destination's configured mount set. Quote the whole command so the operating-system shell does not interpret its JSON.

## Mount locally on Linux

The runtime needs `/dev/fuse`, FUSE 3's `fusermount3`, and Bash. The packages are `fuse3` and `bash` on Arch Linux, Debian, and Ubuntu. The `ssmcp` executable contains the filesystem adapter and the mcpfs invocation helper.

```sh
ssmcp -F ./config.toml mount "$HOME/MCP"
```

Leave this foreground process running. In another terminal:

```sh
ls "$HOME/MCP/notes"
cat "$HOME/MCP/notes/today.txt"
printf 'Edited through FUSE\n' > "$HOME/MCP/notes/today.txt"
cat "$HOME/MCP/skills/SKILL.md"
```

The last command applies if that ordinary file exists. No login or network connection is needed for local sources. An MCP backend still needs its own connection. `ssmcp -F ./config.toml mount "$HOME/MCP" --target work` selects host-specific mounts without connecting to the publishing receiver.

The mount directory is created when missing. It must be empty, must not already be a mount, and must not be a final-component symlink. A CLI directory argument is resolved from the terminal's working directory. Stop the process with Ctrl-C to unmount, or run `fusermount3 -u -- "$HOME/MCP"`.

## Use the online shell

Publish the configured tree with `ssmcp -F ./config.toml your-name@mcp.example.com`. Add `https://mcp.example.com/mcp` to an MCP client and authorize a consumer connection. Call its single `shell` tool:

```json
{"command":"ls /notes-service"}
```

```json
{"command":"read /notes-service/search"}
```

```json
{"command":"exec /notes-service/search {\"query\":\"project notes\"}"}
```

`cd`, `pwd`, and `chroot` operate on directories in that shell session. Execution addresses the file directly; there is no selected-MCP step. For paths containing spaces, use `exec {"path":"/a directory/search","args":{"query":"notes"}}`. Raw child MCP endpoints are not part of the public interface.

On Linux, the CLI can use the same remote shell with an explicit consumer token:

```sh
read -rs -p 'MCP access token: ' SSMCP_MCP_TOKEN
printf '\n'
export SSMCP_MCP_TOKEN
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'ls /'
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'exec /notes-service/search {"query":"project notes"}'
```

The token must authorize consumption of that MCP endpoint. Publisher login records are not used as consumer credentials. The CLI reads the named process environment variable; it does not start an OAuth authorization flow or refresh that token.

## Opt-in FHS read-only layout

The compatible client provides an explicit remote mount mode when a receiver
advertises the required read-only capability. Availability is per receiver:

```sh
ssmcp mount "$HOME/RemoteMCP" --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN --layout fhs --read-only
```

The mount requires a receiver that positively negotiates the versioned
read-only mount capability. An older or disabled receiver is rejected before
mount creation; it will never silently substitute the old tree.
Only synthetic `/home`, `/mnt` and their authorized ordinary device resources
are available. The receiver resolves existing canonical identities and
access checks, and binary reads use bounded ranges. The mount is read-only,
noexec, nodev and nosuid. FHS data handles use direct I/O and fresh
server-authorized reads rather than the kernel page cache; metadata TTL remains
zero. Previously delivered bytes cannot be recalled, and an in-flight read
may finish before revocation is observed. It does not generate tool invocation scripts,
enable writes/execution, activate public/admin resources, migrate account
home aliases, or change existing local or legacy mounts. Do not infer availability
from a release version or website layout; check the authenticated capability.

## Mount the remote tree locally

Using the same consumer token:

```sh
ssmcp mount "$HOME/RemoteMCP" \
  --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN
```

In another terminal, `/notes-service/search` is now the file `$HOME/RemoteMCP/notes-service/search`:

```sh
ls "$HOME/RemoteMCP/notes-service"
"$HOME/RemoteMCP/notes-service/search" --help
"$HOME/RemoteMCP/notes-service/search" --query 'project notes'
cat "$HOME/RemoteMCP/notes/today.txt"
```

The remote adapter calls the existing `shell` endpoint for directory listings, metadata, reads, writes, and execution. It does not discover the shell as a single tool and create a second `tools/shell` tree. The publishing computer and receiver must remain available. A closed or expired consumer session produces an error; remount with a valid token instead of assuming a failed write or execution was not performed.

Remote CLI shell access and FUSE mounting currently require Linux. Other supported platforms can publish their local trees and use the online `shell` through an MCP client.

## Reads, execution, and permission bits

| File | Online or local `ssmcp shell` | Linux FUSE |
| --- | --- | --- |
| Native data file | `read` returns its bytes; `write`, `create`, or `append` changes its backing file | Normal reads and supported writes access the same backing file |
| Native executable | `exec` runs it on the computer serving that namespace | Its original bytes are exposed; `./program` runs through the mounting computer's kernel |
| MCP executable file | `read` returns its JSON descriptor; `exec` calls the tool | Reads expose an mcpfs invocation script; running it sends `exec` to the same backend |
| MCP resource file | `read` fetches the advertised resource | Normal streaming reads fetch the same bytes; an unknown advertised size can appear as zero in `stat` |
| Directory | `ls`, `cd`, and `stat` operate on the directory | Ordinary directory lookup and listing |

To run a native executable on the remote publishing computer, use `ssmcp shell --remote … 'exec /path {"args":["argument"]}'`. Executing its bytes from a remote FUSE mount runs locally and requires a compatible executable, interpreter, and libraries on the mounting computer.

The online executable-file operation checks `x` without requiring `w` or `r`. FUSE must read a native program's bytes before local execution, so a source with only `x` and no `r` cannot use that local execution route. The native file-execution backend is implemented on Linux and Android.

MCP invocation scripts reuse mcpfs's `--help`, typed `--name VALUE` options, JSON-object arguments, and stdin input. Their schemas are available as `user.mcp.input_schema` and, when present, `user.mcp.output_schema` extended attributes. The script and descriptor are two representations of the same executable file; its invocation uses the shared backend. The integrated ioctl protocol binds each invocation to an open file and does not execute a tool merely because someone reads it.

`stat` and `ls` expose metadata and an executable-content MIME marker, not the schema or description. FUSE obtains the descriptor through a separate `read` that must pass `r` checks. A metadata-only or execute-only grant does not reveal the schema. The adapter limits the descriptor it loads to 1 MiB.

Files need `r` for reading, `w` for writing, and `x` for execution. Directory traversal needs `x`, listing needs `r+x`, and creating or atomically replacing an entry needs its parent directory's `w+x`. The mounting user's kernel checks the displayed mode, and the shared operation layer also enforces source restrictions and remote authorization.

## Writing and atomicity

Replacement and creation use the shared native-file implementation's atomic operations. FUSE buffers a writable file and submits its replacement on `flush` or `fsync`. `O_APPEND` submits an append buffer once; repeated flushes do not append the same bytes again. The backing operation syncs its file before reporting success.

Replacement buffers are limited to 256 KiB, matching `write` and `create`. Each append buffer is also limited to 256 KiB. Larger updates return `EFBIG`; reads use bounded ranges and can read larger files. `fsync` is the point at which an application can observe the result of a buffered update.

A sequence of file operations is not one transaction. Opening with truncation can empty the file before subsequent buffered writes. If an append or sync fails, some bytes may already have reached the source. That error remains on the open handle, and later `flush`, `fsync`, or close does not replay the uncertain operation. Inspect the source before deciding to repeat it.

The adapter implements lookup, directory listing, reads, executable-file invocation, file creation, buffered replacement, append, truncation, and flush/sync. It does not implement the full POSIX mutation API: directory creation/removal, rename, hard links, and arbitrary timestamp or ownership changes are not provided. A file opened for an untruncated partial update needs its existing contents to be readable, because replacement must preserve the untouched bytes. Permission changes are subject to the shell backend's supported operations; a displayed `w` bit does not promise every POSIX syscall.

## Mount automatically while publishing

Add a top-level `[mcpfs]` table to `~/.config/ssmcp/config.toml` or a sibling fragment such as `~/.config/ssmcp/config.d/50-mcpfs.toml`. Automatic mounting is off by default with no hard-coded mount directory; `~/MCP` is the documented convention:

```toml
[mcpfs]
directory = "~/MCP"
```

This mounts the publishing tree when that publisher starts. In this table, relative paths resolve beside the main configuration file and `~/` resolves under the publishing account's home. When publishing to several `[background].targets` destinations, `[mcpfs].target` is **required** so validation knows which destination's route set to project locally:

```toml
[background]
targets = ["work", "personal"]

[mcpfs]
directory = "~/MCP"
target = "work"

[hosts."your-name@mcp.example.com"]
alias = "work"

[hosts."your-name@other.example.com"]
alias = "personal"
```

Saving the main configuration or a `.d` fragment automatically reloads and refreshes the mount in a running publisher without restarting the service. Changing `directory` moves the automatic FUSE mount; changing `target` waits for the previous owner to unmount; removing `[mcpfs]` unmounts it. A mounting error is logged while publishing continues. A nonempty requested directory is preserved. Normal publisher shutdown unmounts the filesystem.

The standalone local `mount` command watches configuration changes through the same publisher proxy. Its mountpoint remains the directory passed on the command line. A manual unmount of an automatic publisher mount is logged; reload the configuration or restart the publisher to mount it again.

Directory discovery can reconnect a retired backend for a later operation. Failed tool execution is not automatically repeated. Remote authentication remains the responsibility of the supplied consumer token and session.

## Implementation and verification

The common behavior is defined by [filesystem operations](../src/proxy/filesystem.rs), the [shell parser](../src/proxy/shell.rs), and [native file operations](../src/config/native.rs). The [FUSE adapter](../src/client/mcpfs/fuse.rs) calls that operation layer through the [local/remote namespace adapter](../src/client/mcpfs.rs).

OpenAI [mcpfs](https://github.com/openai/mcpfs) is vendored at commit `48b359f59fb58b7d679594d42dadaa205fd2e62c`. SSMCP reuses its executable-script generator, parameter parser, ioctl state machine, and MCP HTTP transport. The Apache-2.0 license, notice, and adaptation record are in [vendor/mcpfs](../vendor/mcpfs/README.ssmcp.md).

The [integration test](../tests/mcpfs.py) exercises real FUSE mounts, offline use, an isolated TLS receiver, remote original-tree mounting, consumer versus publisher credentials, native bytes and ELF execution, MCP schemas and errors, write limits, fsync, provider retirement, configuration changes, target handoff, and shutdown:

```sh
cargo test --locked --lib
cargo build --locked --bins
python3 tests/mcpfs.py --bin-dir /path/to/cargo/debug
```
