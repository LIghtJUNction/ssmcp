# Files, directories, permissions

[简体中文](filesystem.zh-CN.md) · [Login and configuration](cli-management.md) · [Local mounts](mcpfs.md)

SSMCP places local paths and MCP connections in one filesystem. Nodes are files or directories; `rwx` permissions determine which operations are allowed. A skill is an ordinary directory containing instructions. An MCP connection is an ordinary directory containing executable files and resource files. The online entry point exposes one `shell` tool.

**Separation plan (not yet implemented).** The shell frontend currently ships
with SSMCP and uses its shared filesystem operations. The planned independent
Shell package will have its own build, version, tests and release process;
the Core remains responsible for resource identity, authentication,
authorization and relay behavior. Begin by separating packaging, documentation
and dependencies, then verify compatibility with existing client/relay
versions and the current command and error contracts. A separately released
frontend does not create an additional execution endpoint, broaden access,
or replace the existing authorization checks.

## 1. Configure paths

```toml
[mounts]
"/docs" = { source = "~/Documents", mode = "0700" }
"/skills" = "~/.agents/skills"
"/bin/bash" = { source = "/usr/bin/bash", mode = "0500" }
"/empty" = { mode = "0555" }
"/notes" = "resource:/local/notes"

[resources."/local/notes"]
url = "http://127.0.0.1:3000/mcp"
```

Replace the sources with existing paths. The last entry requires a running MCP server; remove `/notes` and its resource definition to use local files only.

`source` is a local path or a `resource:` reference. The system determines whether a local path is a file or a directory. Relative paths resolve from the configuration directory, and `~/` means the running account's home directory. Omitting `source` creates an empty virtual directory. Parent directories arise from the configured paths. HTTP and stdio connection settings stay in resource definitions.

`mode` is an octal string that limits the mounted node's permissions without changing the source's operating system permissions. The source and consumer authorization can restrict access further. A directory's mode does not recursively replace its descendants' modes; restrict the underlying files and receiver authorization when limiting an entire tree.

Keep the namespaces separate: `./notes` is a native source on the publisher; `/notes` is a key rooted inside that device’s SSMCP tree. The canonical relay path is `/_users/<owner>/laptop/notes` (legacy `/_users/<owner>/laptop/notes` is deprecated); the negotiated read-only FHS view projects the same authorized resource at `/mnt/laptop/notes`. Configure only the device-local key. Discover the registered device and its mounts using the relay’s actual listing; the read-only projection never adds write or execution permission.

## 2. Try the local tree

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'ls /'
ssmcp -F ./config.toml shell 'stat /docs'
ssmcp -F ./config.toml shell 'ls /skills'
ssmcp -F ./config.toml shell 'exec /bin/bash {"args":["-lc","pwd"]}'
```

Local `shell` requires no login and starts no publisher connection. Each CLI invocation runs a command, list or script and exits. Use full paths between invocations. Native file execution currently supports Linux and Android. Other supported platforms can still publish files and MCP connections.

## 3. Log in and publish

```sh
ssmcp login alice@receiver.example
ssmcp auth list --json
ssmcp -F ./config.toml alice@receiver.example
```

`login` obtains or reuses authorization, saves it, then exits. Running `ssmcp user@server` logs in when needed and continues publishing. `auth list` enumerates locally saved identities and logout history; it does not query other devices or online status.

```sh
ssmcp logout alice@receiver.example
ssmcp auth forget alice@receiver.example
```

Logout atomically clears the matching local credential and preserves history. Publishers running this version close connections using that credential. `auth forget` removes history after logout. Neither operation revokes other devices' authorization or deletes mounts. See [login and configuration](cli-management.md) for device codes, aliases, target selection, and batch operations.

## 4. Operate the online tree through one shell

Add `https://receiver.example/mcp` to an MCP client and authorize its consumer connection. The `shell` tool accepts a `command` string. Start by listing the root directory.

```json
{"command":"ls /"}
```

Locate an authorized device or shared path at the root, then operate on full paths. These examples assume `/notes`, `/docs`, and `/bin/bash` exist in the current tree. Use `/_users/<owner>/light` (legacy `/_users/<owner>/light` is deprecated).

| Command | Effect |
| --- | --- |
| `ls /notes` | List files and directories. |
| `stat /notes/search` | Read type, mode, and available attributes. |
| `read /notes/search` | Read the MCP executable's description and input definition. |
| `exec /notes/search {"query":"release plan"}` | Execute that file with the supplied tool arguments. |
| `read /docs/plan.txt` | Read native file content. |
| `write {"path":"/docs/plan.txt","text":"Updated plan\n"}` | Atomically replace an existing file. |
| `create {"path":"/docs/new.txt","text":"New plan\n","mode":"0600"}` | Create a file, failing if it already exists. |
| `append {"path":"/docs/plan.txt","text":"One more line\n"}` | Append content. |
| `exec /bin/bash {"args":["-lc","pwd"]}` | Run a program on the device publishing that file. |

Use structured execution for paths containing spaces:

```json
{"command":"exec {\"path\":\"/notes service/search\",\"args\":{\"query\":\"release plan\"}}"}
```

Reading a file never executes it. MCP executable content describes its inputs; native files return their own bytes. `stat` and `ls` report metadata and do not reveal an executable's schema or description; reading those contents requires `r`. There are no additional `tools/` or `skills/` category directories and no MCP selection step before execution.

### Working directory and root

Within one online shell session, `cd /docs` changes the working directory, `pwd` shows the location, and relative paths resolve from that directory. `chroot /docs` confines the session root to that directory; `/` then means the former `/docs`.

Use `resume CONTEXT COMMAND` with a context returned by `cd` or `chroot` to run that command at the saved directory and root. Subsequent ordinary commands on the current connection retain its own location. Resuming can preserve or narrow the current root, but cannot restore a broader root after confinement. Start a new session when a broader root is required. No separate enter-MCP or exit-MCP state exists.

### Run scripts or chain mounted operations in one call

Set `interpreter` to a mounted Bash or sh executable and put the entire script in `command`. The device runs the script with `-c`. The interpreter handles pipes, variables, redirection, loops and exit status. Paths inside the script refer to the device OS. The usual `exec` checks apply. Granting execution of an interpreter allows commands to run as the publisher account.

```json
{"interpreter":"/bin/bash","command":"set -o pipefail; for n in 1 2 3; do echo $n; done | grep 2 && echo found"}
```

For the CLI or clients that accept only `command`, use `exec PATH -- SCRIPT`. The first whitespace after `--` separates the script. All remaining text belongs to the interpreter. To follow a script with another mounted operation, use the existing `exec PATH {"args":["-c","..."]}` form.

```text
exec /bin/bash -- if test -f README.md; then head README.md; fi
read /docs/plan.txt || read /docs/backup.txt
read /docs/plan.txt | exec /bin/bash -- grep -i todo | sort -u
```

Chain `ls`, `stat`, `read`, `pwd`, `cd`, `create`, `write`, `edit`, `append` and `exec`. Use `&&` after success, `||` after failure, and a semicolon or newline to continue unconditionally. Each step checks permissions independently. Prior writes stay committed. Quote paths containing operators with JSON, e.g. `read {"path":"/docs/a;b"}`. A list's `cd` lasts for that call only. Use full paths across devices. Run `chroot` separately. Prefix the entire list with `resume CONTEXT` to reuse a saved directory.

`| exec` passes successful text output to the next step. Native executables receive standard input. MCP tools must accept a string argument named `stdin`. A failed source skips the downstream pipe stages and can trigger `||`. A list has at most 32 steps. Each pipe, cumulative stdout and cumulative stderr are limited to 256 KiB each. Lists return `stdout`, `stderr` and the last executed step's `exitCode`. For streaming or large intermediate data, put the whole pipeline inside the device script.

**Structured batch.** One tool call can return separate ordered receipts instead of concatenated streams:

```text
batch {"commands":["stat /_users/<owner>/pc/docs/plan.txt","read /_users/<owner>/pc/docs/plan.txt","ls /_users/<owner>/phone/downloads"]}
```

Use 1–16 absolute-path file operations (`ls`, `stat`, `read`, `write`, `create`, `edit`, `append`); JSON-quote file arguments containing operators. Run from the authenticated root shell (not a chroot or resumed context). Shared/virtual account paths and invalid deterministic arguments (including malformed base64, invalid path segments, empty edit match text and out-of-range read limits) are rejected before dispatch. File existence, actual permissions, match uniqueness, and other filesystem-state checks occur at each operation. The existing per-operation checks and account/session routing still apply. The batch has a 256 KiB input and logical receipt budget, and an overall 30-second deadline. The response gives `total`, `attempted`, `remaining`, `stop_reason` and indexed `results`: a successful earlier write remains committed, and an error, approval requirement, timeout or output-limit event prevents subsequent operations. A timeout or lost/truncated receipt describes an unknown outcome; inspect existing state before retrying, especially an append. This is not a transaction, rollback mechanism or a cross-account approval. For mounted executable calls use the ordinary shell command or list syntax. Each `create` is already no-overwrite and `write`/`edit` use existing per-file atomic replacement, not a multi-file transaction. Three operations above take one tool call instead of three; the number of underlying filesystem operations and payload size need not decrease.

## 5. Interpret permissions

| Object and operation | Requirement |
| --- | --- |
| Read a file | File `r`. |
| Modify or append a file | File `w`, plus backend support for the operation. |
| Execute a file | File `x`. Online execution itself does not require file `r` or `w`. |
| Traverse a directory to a known path | Directory `x`. |
| List a directory | Directory `r+x`. |
| Create or atomically replace an entry | Parent directory `w+x`, plus the target checks for that operation. |

SSMCP checks receiver authorization and publisher source restrictions separately. Whether an interface displays a node cannot replace an access check. Native operations also remain subject to the publisher's operating system account permissions.

Older explicit shares and policies did not authorize executable files. Their existing `x` does not automatically grant the new execution capability; authorize it explicitly under the new semantics. Upgrading does not turn an old read grant into permission to execute.

Native access on Linux and Android is checked by the kernel against a fixed file descriptor, including ACLs and capabilities. The configured mode remains an additional limit. Linux requires kernel 5.8 or newer. Android uses its supported access interface after verifying that real, effective and filesystem credentials agree; if that cannot be established, it reports an explicit error. A root publisher cannot execute a regular file with no execute bits. Directory search on macOS requires macOS 12 or newer.

## 6. Use the same paths through different entrances

| Access | Command | Location |
| --- | --- | --- |
| Local shell | `ssmcp -F ./config.toml shell 'ls /'` | Current device and local configuration. |
| Online shell | `ssmcp shell --remote https://receiver.example/mcp --token-env SSMCP_MCP_TOKEN 'ls /'` | Published tree reached through the receiver. |
| Mount a local tree | `ssmcp -F ./config.toml mount "$HOME/MCP"` | Linux FUSE presents the local configured tree. |
| Mount a remote tree | `ssmcp mount "$HOME/RemoteMCP" --remote https://receiver.example/mcp --token-env SSMCP_MCP_TOKEN` | Linux FUSE presents the remote tree. |

Remote CLI access and FUSE currently require Linux. Set `SSMCP_MCP_TOKEN` to an access token authorized to consume the MCP endpoint. Publisher login credentials are not reused as consumer tokens. The CLI does not initiate consumer OAuth or automatically refresh this token.

Each local or remote CLI invocation starts its own shell session. A `cd` in one invocation does not set the working directory of the next; use full paths, or keep one MCP client session when working with relative paths.

Mounts retain the directory structure: remote `/notes/search` appears as `notes/search` beneath the local mount directory. MCP executable files use the integrated mcpfs argument parser and ioctl channel to call the same execution backend; run them directly or use `--help`. FUSE generates that wrapper only after an authorized `read` of the file's descriptor.

Native executables expose their original bytes through FUSE. Running them directly uses the mounting computer's kernel, requires readable program bytes, and needs a compatible environment. An execute-only file can run through online `exec` without exposing its bytes, but cannot use this read-dependent FUSE route. Use online shell `exec` to run on the publishing device. See [local mounts](mcpfs.md) for examples, platform requirements, and write limits.

### Windows terminal: foreground, direct owner access

On a standard interactive Windows desktop, select CMD or Windows PowerShell
for a foreground publisher on an updated **native OAuth** SSMCP relay:

```powershell
ssmcp --windows-shells-capabilities
ssmcp --windows-shell cmd --windows-shell powershell --device-code github-123@receiver.example
```

The capability probe checks the local Windows process and shell binaries only.
It does not contact or certify the relay. The publisher requires the native
relay to acknowledge owner-terminal support on the authenticated tunnel.
This option is unavailable with older relays, Meter/Worker relay modes,
LAN tokens, target aliases, background services, and elevated Windows processes.

From the controlling device, log in separately using the same OAuth account
and pass the exact device name (use `default` for the unnamed first publisher):

```sh
ssmcp route login github-123@receiver.example --device-code
ssmcp route terminal github-123@receiver.example default cmd 'echo ready'
ssmcp route terminal github-123@receiver.example default powershell '$PSVersionTable.PSVersion.ToString()'
```

A terminal is not a shared mount. Grants, aliases, ordinary `exec`, external
accounts, and workload credentials cannot invoke it. Commands run only in an
explicitly selected shell, as the publishing Windows user, with bounded
runtime and output. This is not a Windows filesystem or network sandbox.
Stop the foreground publisher to close its terminal access.

## 7. Change configuration atomically

```sh
ssmcp config path
ssmcp config add /mounts/~1docs \
  '{ source = "~/Documents", mode = "0700" }' --fragment 20-docs.toml
ssmcp config set /mounts/~1docs/mode 0500 --string
ssmcp config validate
ssmcp config unset /mounts/~1docs
```

Configuration keys use JSON pointer syntax: `/` inside a key is written as `~1`. Each mutation locks and reads current configuration, validates the main file together with its `.d` fragments, and atomically replaces the target file. Invalid candidates never replace active content. See [configuration commands](cli-management.md) for array and multi-file table constraints.

Discovery and candidate generation are separate operations:

```sh
ssmcp config scan
ssmcp config generate --source codex --mount --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp -F ./candidate.toml shell 'ls /'
```

Scanning does not start upstream programs. Generation writes import references; an explicit later run or publication connects them. Native replacement and creation commit complete files. Appends, sequences of file operations, and logout across multiple identities are not one global transaction. Failed execution is never automatically replayed because the upstream may already have performed the operation.

## Convert old configurations

This version adopts the new model directly. The normal configuration parser does not retain the old type syntax.

| Previous form | New form |
| --- | --- |
| `!bash` or a CLI mount | A native executable path, such as `{ source = "/usr/bin/bash", mode = "0500" }`. |
| `file:/path` or `dir:/path` | `source = "/path"`; the system identifies its type. |
| Skill or skill directory | An ordinary file or directory, such as `source = "~/.agents/skills"`. |
| Empty Meta MCP | An ordinary virtual directory with no `source`. |
| Select an MCP, then call a tool | `exec /full/path/tool {arguments}`. |
| `read_only` | Set the required file and directory permissions deliberately; do not substitute a recursive permission rule. |

For example, mode `0555` on a directory restricts creation and replacement of entries, but does not make every file beneath it unappendable. During migration, inspect the source files' permissions and receiver grants, then run `config validate`.

## Meter-owned public and administrator resources

On a compatible authenticated Meter relay, `ls /_users` includes the system-owned `public` directory. `read /_users/public/announcement` reads the current server notice and `exec /_users/public/health {}` returns only a fixed service/version/availability summary. File and ACL mutation, arbitrary commands, network and publisher access through this namespace are refused. A historical account with the same name prevents the virtual public resource from being enabled; it is never reassigned.

An explicitly configured administrator may discover `/_admin` and use `exec /_admin/manage {}` to open the authorized management entry. The same command can preview an announcement, ban or quota_adjust request with typed JSON (no mutation is performed by the MCP bearer). Actual changes use the existing independently authorized account-management token or browser administrator session; the Meter rechecks role and policy. Quota is local monthly bytes only (Quota/Prepaid mode); no LMM wallet or model credits are involved.

With the same authenticated remote FUSE mount, read `_users/public/announcement` and invoke `_users/public/health {}` under the mount directory. Administrators also see `_admin/manage`, which returns only an action preview and the separately authorized management entry. The executable descriptors support the ordinary ranged-read and script contracts; the FUSE kernel and server both enforce access and read-only modes.

The system namespace is disabled by default. A standalone operator must deploy
a compatible reader-first Meter, complete its offline collision/journal
preflight and explicitly enable both Meter's top-level
`system_resources_v1 = true` and the receiver's
`[meter].system_resources_v1 = true`. The receiver checks version and enabled
state through the authenticated Meter channel. The legacy user catalogue and
mount ACL remain authoritative when this feature is not negotiated. Rollback
uses a compatible journal reader with the complete current ledger, never a
pre-reader binary or a restored stale quota snapshot.
