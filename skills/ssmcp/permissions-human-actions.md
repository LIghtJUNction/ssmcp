## Users, access permissions, and human actions

On an account receiver with its access service enabled, `/_host` selects this session's own device and `/_users` lists your connected devices. `/_users` lists your own account and users who explicitly made their connection name public. A visible name does not grant access to its resources.

`/_users/NAME/` is the permitted projection of that user's ordinary mount root. Root entries beginning with `_` are excluded, and reserved namespaces cannot be entered through this projection. Use `/_users/NAME/~DEVICE/PATH` when sharing or accessing a specific device. These paths describe SSMCP mounts; local filesystem paths must first be explicitly mounted.

Mount local files/directories or a configured provider using a source and optional octal mode:

```toml
[mounts]
"/notes" = { source = "/srv/notes", mode = "0750" }
"/skills" = "~/.agents/skills"
"/bash" = { source = "/usr/bin/bash", mode = "0500" }
```

Mode applies to that node. Directory x permits lookup; it does not grant x to every child. File reads require r, writes require w, and execution requires x. Listing needs directory r+x. Atomic creation/replacement also checks source-parent w+x. Native source permissions remain a ceiling; receiver chmod changes virtual authorization, never the source machine's OS mode.

The receiver uses owner/group/other permissions, explicit shares, lock conditions and workload scopes. Every operation checks current authorization. Legacy explicit policies/shares do not silently gain executable-file access from old traversal bits; an authorized human can grant the new file permission explicitly. See docs/access.md for migration and effective-mode calculation.

Use human-confirmed permission commands:

```text
chmod {"path":"/_users/<owner>/DEVICE/notes","mode":"0750","group":["alice"]}
share {"path":"/_users/<owner>/DEVICE/notes","user":"alice","permissions":"r-x","expires_in":604800}
lock {"path":"/_users/<owner>/DEVICE/notes"}
access {"kind":"change_password","path":"/_users/<owner>/DEVICE/notes"}
access {"kind":"reset_password","path":"/_users/<owner>/DEVICE/notes"}
access {"kind":"remove_password","path":"/_users/<owner>/DEVICE/notes"}
access {"kind":"revoke","path":"/_users/<owner>/DEVICE/notes","user":"alice"}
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

### Requests, invitations and teams

On a multi-user receiver with Meter, run `inbox` to see collaboration requests. `request` asks a public user for access. Give a full path, provide up to 12 device-relative candidates in `paths`, or set `select` to let the owner choose. `invite` requires the owner's confirmation and then the recipient's acceptance. Only the intended human may approve each step. Use `action ID` to retrieve the approved paths. Use `cancel ID` while pending. Once granted, owners can revoke a share and recipients can release it.

```text
request {"path":"/_users/alice","select":true,"permissions":"r--"}
request {"path":"/_users/alice/~light","paths":["/docs/a.txt","/docs/b.txt"],"permissions":"r--"}
invite {"path":"/_users/<owner>/light/docs/a.txt","user":"bob","permissions":"r--","expires_in":600}
access {"kind":"release","path":"/_users/alice/~light/docs/a.txt"}
team {"kind":"create","team":"studio"}
team {"kind":"add","team":"studio","user":"bob","role":"writer"}
append {"path":"/_teams/studio/chat.log","text":"Ready"}
team {"kind":"remove","team":"studio","user":"bob"}
```

Team folders support nested UTF-8 files and directories. Readers can browse and read. Writers can also use mkdir, create, write and append. The server attributes each append to chat.log. Test accounts @demo and @guest have isolated, temporary grants. Try `ls /_users/@demo`, then request hello.txt or bin/echo. A test invitation allows only a metadata probe of its exact path unless the owner explicitly chooses a one-byte read check. See docs/access.md for commands and limits.
