# Files first: a separate, minimal configuration

[中文](file-first.zh-CN.md)

Start with ordinary files in a directory you select locally. The [file-first example](../examples/file-first.toml) declares only `/files` and no commands, MCP resources, imports, automatic publisher connections or background services. Leave the optional inbox commented out until you want a separate writable destination.

**Read-only boundary:** current publisher configuration does not support a recursive `read_only` switch. The template is a file-oriented directory declaration, not a guaranteed read-only subtree. Explicitly select ordinary non-executable, natively read-only files; use the receiver’s existing read-only authorization or negotiated read-only projection for remote read-only access.

1. Create a **new** local directory, not the directory containing your existing SSMCP configuration. Copy the example there as `config.toml`, create a sibling `shared` directory, and place one harmless test file in it. Keep your existing configuration and fragments unchanged. Do not share your whole home, system directories or credentials. Use ordinary non-executable files; for read-only files, ensure their native permissions allow reading but not writing or execution. The directory mode `0500` controls the directory node, not every descendant's file mode.
2. With the terminal in that new directory, check the configuration and local file tree:
   ```sh
   ssmcp -F ./config.toml --check-config
   ssmcp -F ./config.toml mount show /files
   ssmcp -F ./config.toml shell 'ls /files'
   ```
   These checks do not connect to a relay, start a publisher or sign in. The first checks declaration syntax and selected files; the second shows the declared mount; the third opens the local ordinary file directory. None establishes remote account access.
3. For an optional separate inbox, create an empty sibling `inbox` directory and uncomment only the `/inbox` declaration. This is an explicit writable directory request, not a public drop box. Existing local and relay authorization still governs access. Keep incoming files separate from shared files and review them before use.

## Diagnose before publishing

| What you see | What to check |
| --- | --- |
| Configuration file missing | Check the new file path and `-F`; do not replace the old configuration. |
| Invalid mount path | Use a leading-slash device key, such as `/files`, not `~/files` or the consumer `/mnt/device/files` address. |
| Duplicate declarations | Check the main file and its `.d` fragments; `layout-check TARGET` spots duplicate canonical keys for a selected target. Prefer `mount add` for new mount entries: it checks conflicting shared and per-host scopes before saving. |
| Syntax passes but listing fails | Check that `shared` exists beside the example, is the intended directory and is locally readable. |
| No device appears on the relay | A local syntax check does not publish anything. Check the selected account/device connection and its established status in the manager. |
| Permission denied | Verify the owner-selected resource, its native permissions and receiver grant. A visible path or displayed mode is not an access grant. |

After separately choosing an account and relay, use `config layout-check TARGET` with that configured target to preview names. The preview never establishes a connection. The registered device appears under the existing legacy namespace; the read-only FHS projection is available only when the compatible receiver actually advertises it. Personal `~/` aliases remain preview-only. Do not change working mount keys or device identities to move them between layouts.

On the Android Manager's existing Publisher configuration sheet, the same file-oriented declaration uses the app-managed `shared` directory and the supported `0500` mode. Review any existing saved configuration rather than replacing it. The app accepts only its fixed local directories and validated modes; choosing and starting an account connection is a separate step.
