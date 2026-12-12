# Automatic relay selection

SSMCP can choose among the receivers you have already configured. `ssmcp route` compares their availability, while `ssmcp transfer` starts a normal, verified file-copy job on the selected receiver. Nothing is auto-enrolled or publicly exposed.

**Receiver selection and file delivery are separate.** The devices must use the selected receiver for authorization and job control. From v0.25.1, compatible devices may then [transfer file bytes directly over a private IPv4 subnet](file-transfer.md#copy-between-connected-devices); the receiver handles the fallback. Older versions send the payload through the selected receiver.

## Configure

Both devices must publish to the same candidate receiver using their existing permissions. On the computer running the CLI:

```toml
[background]
targets = ["alice@myreceiver.local", "alice@public.example"]

[routing]
prefer_lan = true
```

The routing setting defaults to `true`. It can live in `config.d/40-routing.toml` ([example](../examples/modular.d/40-routing.toml)). Set it to `false` to choose solely by the measured probe time.

A LAN receiver must already be installed and explicitly configured with its `.local` hostname, private `lan_token_file`, CA certificate and an exact trusted server identity. Do not automatically trust DNS discoveries or publish the token. For LAN account provisioning see the [native example](../tests/lan-tunnel.py) and the [server instructions](../README.ai.md#run-the-server).

## Separate authorization

Publishing a device uses `publish` authorization. Controlling files on the receiver uses `mcp` authorization. The two are distinct; SSMCP never substitutes the publisher token for a file operation.

For an OAuth receiver, authorize the CLI with:

```sh
ssmcp route login alice@public.example
```

The normal command offers device-code login where available, otherwise browser authorization. You may explicitly specify `--device-code` or `--browser`. The receiver must grant access to the relevant device names and file mounts. LAN receivers use the existing separately provisioned account token.

## Select or start a copy

```sh
ssmcp route /_hosts/laptop/files/demo.mp4 /_hosts/phone/files/demo.mp4
ssmcp transfer /_hosts/laptop/files/demo.mp4 /_hosts/phone/files/demo.mp4
```

`route` is read-only. Each candidate reports eligibility, route type and latency. `transfer` submits exactly one job and prints its ID and selected relay. This is **not** proof of completion. On that receiver's root MCP shell use `transfer status JOB_ID` or `transfer list`; only `complete` confirms SHA-256, length and atomic publication.

The CLI checks each configured receiver's TLS identity, MCP consumer authorization and visible `/_hosts` entries. Both source and destination must be online there. If `prefer_lan` is true, an explicitly configured `.local` receiver with an actual private/local peer IP wins; otherwise the shortest successful authenticated probe wins. Ties are deterministic. Unavailable or unauthorized candidates are omitted. Each invocation checks at most 12 targets.

If a receiver fails after a transfer may have started, **do not blindly replay the command** on another receiver. Query the original receiver's job list first. Authorization, overwrite restrictions, path permissions and quotas are checked again at delivery.

## Scope and limits

- Receiver selection determines which service authorizes the job. After selection, compatible publishers can [transfer file data over the LAN](file-transfer.md#copy-between-connected-devices) even when the receiver is public. No NAT traversal or account discovery is involved.
- A mobile-data phone may be unable to reach a laptop LAN receiver. A configured public receiver is eligible if it sees both devices.
- The CLI is separate from the root MCP shell's existing `transfer` tool; that tool remains bound to its current receiver.
- Probe timing includes TLS and the authenticated directory listing; it is not a measured large-file throughput.
- The receiver may deny a copy after selection, for example if a destination directory is read-only.
- Only a complete receiver receipt plus file verification proves a transfer succeeded.

## Evidence

`tests/route-select.py` exercises two independent loopback LAN receivers and a third OAuth/public receiver with isolated accounts. It verifies source and destination availability, a real byte-for-byte file copy with SHA-256, LAN failover, public fallback, separate consumer versus publisher authorization and fail-closed behavior for a missing device. These are controlled network tests, **not** real-world P2P or cellular throughput benchmarks.
