# Modular configuration with `.d` directories

SSMCP loads the selected TOML file together with the `.d` directory beside it. Keep connection settings in the main file and put each module's resources, mounts, or imports in a separate fragment. Existing single-file configurations continue to work.

## Paths and loading order

The directory name replaces the main file's extension with `.d`; it is not appended to the full filename.

| Main file | Fragment directory |
| --- | --- |
| `~/.config/ssmcp/config.toml` | `~/.config/ssmcp/config.d/` |
| `./work.toml` selected with `-F` | `./work.d/` |
| `/etc/ssmcp/config.toml` | `/etc/ssmcp/config.d/` |
| `/data/adb/ssmcp/config.toml` | `/data/adb/ssmcp/config.d/` |

On Windows, the default is `%USERPROFILE%\.config\ssmcp\config.toml`; a nonempty `XDG_CONFIG_HOME` overrides the user configuration root. Use `ssmcp config path`, `ssmcp -F FILE config path`, or `ssmcp config path --system` to print the selected path. A running service can use another file; check its launch arguments.

The table is for the **publisher**. The native **receiver** (`ssmcpd`) uses `/etc/ssmcpd/tunnel.toml` by default or the file selected by its own `-F`; it does not load publisher fragments. The Android manager’s non-root service extension does not use the root-only `/data/adb/ssmcp/` tree. See the [Android manager](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) and the [Magisk module](../packaging/magisk/README.md).

The main file loads first. SSMCP then reads non-hidden, regular `*.toml` files directly inside the directory, sorted by filename. Subdirectories, symbolic-link entries, hidden files, and other suffixes are ignored. Numbered names such as `10-tools.toml` and `20-files.toml` make the order explicit. Rename `10-tools.toml` to `10-tools.toml.disabled` to disable it.

The [plugin manager](plugins.md) uses this same loader. Managed plugins are stored as `plugin-<id>.toml` or `plugin-<id>.toml.disabled`, with a versioned manifest comment. Use `ssmcp plugin inspect/list/enable/disable/update/remove` to manage them; files with these names but without the expected manifest are never overwritten. Ordinary fragments remain independently editable.

Every relative native source path and working directory resolves from the main file's directory, including paths declared in fragments. Mount keys are different: `/docs` starts at the publisher's own virtual root and remains independent of its registered device name or relay. For example, `cwd = "./tools"` in `config.d/10-tools.toml` refers to the `tools` directory beside `config.toml`.

## Preview virtual mount names

`ssmcp config layout-check TARGET` inspects declared mount keys from the same
configuration snapshot. It neither opens resource sources nor authorizes
new mounts. See the [current layout contract](layout-protocol-contract.md)
for the negotiated read-only runtime and the [publication prefix migration](path-prefix-migration.md)
for the proposed user-chosen presentation model. The [historical layout design](virtual-layout-migration.md)
retains prior compatibility notes. Keep mount keys device-root-relative: a key `/docs` on device `phk110` appears at `/_hosts/phk110/docs` in legacy and `/mnt/phk110/docs` in negotiated FHS. The latter is a consumer path, not a configuration key; the native source is unaffected. Leave `publisher_name` untouched on existing installations;
new configurations use the exact `${HOSTNAME}` placeholder or an explicitly
chosen device name.

Optional local display-name rehearsal: `ssmcp config layout-migrate TARGET --dry-run --prefix /work` proposes names for direct native path declarations only, skips resource/temporary/empty/root mounts, and binds the proposed prefix into `--expect REV`. It does not open files, resolve a registered identity, verify server conflicts, or publish aliases. Existing mount keys and the configuration remain unchanged.

## Define a module

Main file, `config.toml`:

```toml
publisher_name = "${HOSTNAME}"

[background]
target = "alice@receiver.example"
```

Fragment, `config.d/10-tools.toml`:

```toml
[resources."/local/tools"]
type = "streamable-http"
url = "http://127.0.0.1:4100/mcp"

[mounts]
"/tools" = "resource:/local/tools"
```

Set the receiving account and local MCP endpoint for your installation. Modules use the existing `resources`, `mounts`, and `imports` declarations. Loading a fragment adds configuration; it does not run an installation hook or a startup script.

The repository includes this arrangement as [modular.toml](../examples/modular.toml) and [modular.d/10-tools.toml](../examples/modular.d/10-tools.toml).

## Conflicts

Each explicit setting has one source. Defining it again in another file produces an error naming both files; later filenames do not override earlier values.

| Declaration | Across files |
| --- | --- |
| Top-level setting such as `publisher_name` | Define once. The exact `${HOSTNAME}` placeholder resolves at publish time; explicit per-host names override it. |
| A mount path in `[mounts]` | Define once in that mount table. |
| A named resource in `[resources]` | Define the complete resource in one file. |
| A host in `[hosts."name@host"]` | Different fields may be split across files; repeating a field is an error. |
| `[[imports]]` | Entries append in source order. |

The existing configuration constraints still apply after combination. For example, `[background]` accepts `target` or `targets`, with one selected form.

## Check before applying

```sh
ssmcp -F examples/modular.toml --check-config
ssmcp --check-config
```

`--check-config` checks TOML and configuration structure and prints the selected source files. It does not execute resources, connect to receivers, or sign in. A configuration error returns a nonzero exit code and identifies the relevant source.

Editors validate the candidate main file together with its current fragments. Saving the main file leaves fragments in their own files.

## File transfers

The [transfer example](../examples/modular.d/30-transfer.toml) shows publisher defaults. Multiple fragments may supply different `[transfer]` keys. Each key must have one owner. See [transfer configuration](file-transfer.md#configure-transfers) for relay options and restart requirements.

## Automatic relay selection

The optional `[routing]` table controls the local `ssmcp route` and `ssmcp transfer` commands. See [`40-routing.toml`](../examples/modular.d/40-routing.toml) and the [routing guide](routing.md). Different files may define different keys, but duplicate keys fail validation. The default is to prefer an existing, trusted LAN receiver. This does not open P2P listeners or modify the background publishing configuration.

## Apply changes

Ordinary publishers and the Magisk module sample configuration every 500 ms and apply mount changes after two matching observations. Adding, removing, renaming, or editing a fragment participates in that check. Invalid fragments or conflicts leave the last valid mounts active and produce a reload diagnostic. Fix the file to retry.

Restart the publisher after changing its receiving account, connection options, or device name. Each background receiver keeps its existing connection until restart.

The packaged system-level systemd services use `DynamicUser` and a private runtime snapshot of the main file and fragments. They read a fresh snapshot when the service starts; restart the relevant service after editing either source. Configuration files can remain private. User-level systemd publishers use the ordinary reload behavior.

System snapshots support fragment-only configurations without `/etc/ssmcp/config.toml`. The read-only commands `config list --system`, `config get KEY --system`, and `config validate --system` also accept fragment-only configurations. They report absence if neither the main file nor an enabled direct TOML fragment exists; an empty main file or empty enabled TOML fragment counts as an explicitly configured source. This check does not change service snapshot preparation or implicit-default startup.

The [Magisk guide](../packaging/magisk/README.md#configuration-fragments) covers the Android state directory and Action menu.


### Temporary file references

On Unix, `ssmcp -F config.toml config share-files` accepts a JSON array
of 1–32 objects on stdin with `source` (absolute local file path), `device`
and `inode` from the user-selected readable file descriptor. It atomically
creates a managed `config.d/ssmcp-share-<id>.toml` fragment containing
read-only `/shared-files/...` mounts. The response contains agent paths
and the 24-hour expiration (Unix seconds). This does not copy any file.
The publisher refuses new reads when the expiry or file identity no longer
matches, omits unavailable files from new listings, and removes expired
managed fragments during reload maintenance. Ordinary permanent mounts
and original files are unchanged. Temporary mounts are not public-export
sources. Already downloaded data cannot be revoked.


### Versioned layout migration preview

The existing main TOML and .d files keep their device-relative mount keys and
native source paths. The optional adjacent client-layout.toml is separate, so
older clients continue to read the same configuration. Use schema 2, with
layout = "fhs", to validate explicit personal-mount declarations locally:

~~~toml
schema = 2
layout = "fhs"

[[aliases]]
target = "~/documents"
source = "/mnt/${HOSTNAME}/docs"
~~~

The source must refer to an already declared mount on the selected configured
publisher. No filesystem source is opened by the preview. The home destination
is a literal virtual intent, not the native operating-system home directory.
A home alias remains pending until the server verifies the registered owner
and resource identity and checks for collisions with existing personal aliases
and compatibility routes. No runtime alias binding is provided by this preview.

~~~sh
ssmcp config layout-check TARGET
ssmcp config layout-migrate TARGET --dry-run
ssmcp config layout-migrate TARGET --dry-run --expect REV
~~~

The second command emits a revision of the exact selected account/relay, configuration snapshot and
sidecar; the third fails on a changed snapshot. Both are read-only. They
preserve all native sources, existing mount keys and authorization settings,
and neither imports external files nor contacts a server. An explicit
read-only FHS mount must separately negotiate the actual receiver projection
schema. Existing transfer operations and normal publisher config use their
legacy canonical paths.
