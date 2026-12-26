# Network Fabric

[简体中文](network-fabric.zh-CN.md)

Network Fabric publishes a device's network access as the `/network` resource. An agent selects the execution device and exit explicitly, opens a bounded lease, and closes it when finished. The commands below run in the authenticated **root MCP resource shell**, through its existing `shell` tool. They are not operating-system shell commands.

## Enable an exit

Network sharing is off without an explicitly enabled resource. Add a fragment beside the normal configuration, for example `config.d/network.toml`:

```toml
[resources."/network"]
type = "network"
enabled = true
hosts = ["github.com", "*.githubusercontent.com", "example.com"]
ports = [80, 443]
devices = ["example-device"]
max_bytes = 67108864
max_connections = 8
ttl_secs = 300
idle_secs = 60
allow_private = false
allow_run = false

[mounts]
"/network" = "resource:/network"
```

Replace the example device name with the exact authorized device name and review the destinations. The `devices` list contains literal names, not `${HOSTNAME}` placeholders. An explicit `hosts = ["*"]` permits public destinations within the listed ports and other limits. Wildcard suffixes such as `*.example.com` cover subdomains, not the apex. The publisher reloads the fragment automatically. Any mount-policy reload cancels existing network leases on that publisher.

To allow command execution on the source device while keeping its exit disabled, configure:

```toml
[resources."/network"]
type = "network"
enabled = false
allow_run = true

[mounts]
"/network" = "resource:/network"
```

SOCKS5 and native TCP adapters require an explicitly mounted network resource on the source, with exit sharing allowed to remain disabled. Command execution additionally requires `allow_run`, which authorizes child commands with the publisher's operating-system privileges; enable it only for principals trusted to execute commands on that device. Removing the owner execute bit with a mount `mode = "0644"` denies network operations; write permission alone does not authorize execution.

## Atomic commands

JSON inputs reject unknown fields. The option form accepts quoted arguments; `--` separates the child command. Results use MCP `structuredContent`, and failures set `isError`.

| Command | Operation |
| --- | --- |
| `net list` | Discover connected devices, protocol support, policy and enabled exits. |
| `net info --via arch-dmit` | Inspect one device's network capabilities and limits. |
| `net dns --host light --via arch-dmit --target example.com:443` | Resolve at the exit and validate every returned address. |
| `net test --host light --via arch-dmit --target example.com:443` | Measure DNS plus TCP connect latency at the exit. |
| `net open --host light --via arch-dmit` | Create an authenticated SOCKS5 CONNECT listener on the source loopback interface. |
| `net run --host light --via arch-dmit -- git pull` | Run a child command on the source with a temporary proxy lease. |
| `net fetch --via arch-dmit --url https://example.com/` | Fetch HTTP/HTTPS directly at the exit. |
| `net status ID` | Read lease state, active connections and directional payload counters. |
| `net close ID` | Close the temporary channel, listener and connections. |
| `net revoke ID` | Revoke the temporary grant and close the same resources immediately. |
| `net help` | Discover commands, syntax, defaults and execution boundaries. |

An explicit lease can narrow the publisher's preauthorization:

```text
net open {"host":"light","via":"arch-dmit","hosts":["example.com"],"ports":[443],"ttl":120,"idle":30,"max_bytes":8388608,"connections":2,"session":"research"}
```

`host` is the device where the local adapter or child process runs. `via` is the exit. For exit-side `fetch`, `dns` and `test`, omitting `host` identifies the exit itself as the source; the exit's device allowlist must include that name. Both devices must belong to the authenticated account in this first release.

The receipt contains a lease ID, the actual loopback port, expiry and a `socks5h://` URL with a random username/password pair. Treat that URL as a temporary credential. `socks5h` keeps DNS resolution at the exit. Store the receipt, avoid logging its credentials, and use the returned ID for status and closure.

For an application that needs a fixed TCP socket:

```text
net open {"host":"light","via":"arch-dmit","mode":"tcp","target":"example.com:443","ttl":120}
```

The fixed listener accepts connections only on `127.0.0.1` and always connects to that target. Its local TCP interface has no application authentication; use the authenticated SOCKS5 adapter on a shared local machine.

`net close {"session":"research"}` closes the caller's leases with that explicit label. `net revoke {"via":"arch-dmit"}` revokes the caller's current leases using that exit. These commands revoke temporary grants. Disable the configured resource to withdraw the standing device preauthorization.

## Command and process scope

`net run` sets proxy variables only in the child process. It clears both spellings of `NO_PROXY`, supplies an authenticated SOCKS5 URL and terminates the child when its lease ends. The system proxy and the publisher's own environment remain untouched.

`curl` receives explicit proxy and HTTP(S)-protocol options; external curl configuration and multiple option groups are rejected. Git receives a command-scoped HTTP proxy, overrides URL-specific and per-remote proxy settings in the child, and permits HTTPS transport. Config and repository-location overrides in command arguments are rejected; select the repository through `cwd`. Use a checked repository directory when needed:

```text
net run {"host":"light","via":"arch-dmit","cwd":"/home/user/project","command":["git","pull"],"ttl":300}
```

Replace `cwd` with an existing absolute directory on the source device (`host`), not a relay path such as `/_users/<owner>/light/...` (legacy `/_users/<owner>/light/...`).

This interface controls proxy-aware applications. It does not place an arbitrary process in an operating-system network sandbox. Other executables require `"proxy_aware":true` after their proxy behavior has been checked. Applications, Git hooks and helpers that implement their own networking require separate review; use native `net fetch` when an enforced destination policy is needed for resource retrieval.

Do not retry `net run` merely because its response was lost: the command may have executed. Inspect its effects first. TCP requests are never replayed after a disconnect. An unavailable exit produces an error; SSMCP does not retry through the source's ordinary network.

## Downloads and file transfer

Fetch small resources as text or base64, up to 32 KiB. For larger resources, stream directly into a native writable mount on the exit:

```text
net fetch {"via":"arch-dmit","url":"https://example.com/archive.tar.gz","output":"/transfers/archive.tar.gz","ttl":300,"max_bytes":67108864}
transfer /_users/<owner>/arch-dmit/transfers/archive.tar.gz /_users/<owner>/light/transfers/archive.tar.gz
transfer status JOB_ID
```

The output path belongs to the exit's mount tree. Existing files are protected unless `overwrite=true` is explicit; native filesystem boundaries, parent write permissions and WAG permissions also apply. Publication uses the existing staged-file implementation and returns the completed file's size and SHA-256. A failed download removes its temporary file.

Redirects return an error with the HTTP status. Check the new destination and issue a separately authorized fetch. Credentials in URLs, fragments and non-HTTP schemes are rejected. HTTPS validates the origin certificate and hostname with the existing Rust TLS stack.

For archives and builds, run extraction/build tools on the resource-rich exit through its ordinary MCP tool mount, then transfer the needed output. Device-to-device `transfer` streams through the existing receiver and never passes file bodies through the agent conversation. UDP, direct P2P, shared caches, delta transfer and automatic scheduling are advertised as unavailable extension capabilities.

## Authorization and lifecycle

The receiver reuses OAuth or WAG authentication and checks `read`/inspection for discovery and `exec` permission on both devices' `/network` resources for use. The publisher independently enforces its local policy. Effective authorization is the intersection of caller permissions, the publisher's preauthorization and the temporary grant.

Each lease is bound to its issuing bearer, workload/client identity, source and exit publisher instances. A reconnected publisher has a new identity and cannot inherit an old lease. Renewed credentials create new leases. An explicit session label groups leases without widening identity or target permissions.

The receiver checks the original credential and live ACL/WAG policy before a connection and every five seconds while a lease exists. Explicit `net revoke` cancels the relay immediately and closes the source/exit resources; external ACL or WAG revocation is detected within the next policy-check interval, plus access-service response time. Timeouts, expiry, idle deadlines, configuration reload and publisher shutdown also cancel resources. No polling loop runs per byte.

Default ports are 80 and 443. Private, loopback, link-local, multicast, metadata, documentation and address-transition ranges are rejected. Administrators can explicitly permit ordinary private addresses with `allow_private=true`; cloud metadata and dangerous transition ranges remain blocked. DNS names are normalized, all answers are checked, and connections use the validated socket addresses directly.

## Transport, bounds and audit

Both source and exit need an explicitly mounted `/network` resource. Its owner execute bit authorizes network operations; `info` requires the read bit. Download publication checks the mounted destination and parent permissions. The source uses the receiver's existing HTTPS listener at `/tunnel/_network/`. Temporary capability credentials travel in headers, so ordinary URL access logs do not record them. The receiver obtains a stream from the existing publisher channel pool and upgrades an internal HTTP request to `ssmcp-network-v1`. The existing `bridge()` carries bounded binary frames and empty-frame TCP FIN markers. No public proxy listener or traffic-obfuscation protocol is added.

Control requests reuse the existing HTTP pool. Each native connection keeps its streams open for its lifetime; TLS configuration and session resumption are reused. Bidirectional transfer preserves backpressure and half-close, using 16 KiB chunks. Default grants allow eight connections and 64 MiB combined payload traffic; hard limits are 64 connections, one hour and 8 GiB per grant. Device-level concurrency is capped at 64, with bounded lease and adapter registries.

`net status` reports ingress, exit and relay counters using the source-to-exit direction as `sent_bytes` and the reverse direction as `received_bytes`. They measure TCP payload accepted at each boundary, including application TLS bytes. Tunnel framing, outer TLS records, DNS packets and retransmissions are outside these counters; differences can remain after a cancelled or failed write.

Audit events record operation, identity, lease, destination, resolved address, completion and payload totals. They omit bearer tokens, adapter passwords, URL paths, command output and communication bodies.

## Version transition

Network Fabric is an optional capability on the existing tunnel; an older peer is reported as unavailable for network operations. The separate filesystem change included in v0.20 uses a new mount grammar and catalog. It requires paired publisher/receiver upgrades: mixed versions retain device discovery, but a new receiver rejects an old publisher's catalog for qualified file operations. An old receiver with a new publisher retains basic file reads/writes. This release does **not** claim full v0.19 file API compatibility. Migrate configurations and update both receivers, their access services and device publishers together. Interrupted operations are not retried.

## Verification

Run the committed tests against the built binaries:

```sh
cargo test --locked
cargo build --locked --bins
python3 tests/network-fabric.py --bin-dir /path/to/debug
python3 tests/network-access.py --bin-dir /path/to/debug --meter /path/to/meter
python3 tests/network-compat.py --bin-dir /path/to/debug --old-client /path/to/old/ssmcp --old-daemon /path/to/old/ssmcpd
```

The fixtures use isolated real TLS listeners and synthetic credentials. They cover native TCP and SOCKS5, half-close, counters, quotas, concurrent connection bounds, revocation, policy reload, reconnect without replay, HTTP downloads, WAG/ACL isolation and old/new protocol combinations. The network fixture also reports direct, native-tunnel and SOCKS5 timings for the same 2 MiB echo workload. Those loopback timings are a reproducible regression baseline; WAN throughput depends on the selected devices and network path.
