## Use an authorized network exit

Use Network Fabric through direct root-shell commands. Do not send `net` to a device's Bash mount or wrap it in `resume`. Run `net list` once, select an explicitly enabled exit, and inspect `net info --via EXIT` when the required capability or policy is unknown. Never enable sharing or widen destination/device permissions without authorization.

```text
net test --host SOURCE --via EXIT --target example.com:443
net run {"host":"SOURCE","via":"EXIT","cwd":"/absolute/project","command":["git","pull"],"ttl":300}
net fetch {"via":"EXIT","url":"https://example.com/archive.tar.gz","output":"/transfers/archive.tar.gz"}
net open {"host":"SOURCE","via":"EXIT","hosts":["example.com"],"ports":[443],"ttl":120,"max_bytes":8388608,"session":"task"}
net status ID
net close ID
net revoke ID
```

Replace device names and IDs with returned values. `host` runs the adapter/command; `via` opens the destination connection. Fetch downloads on the exit; transfer only the needed result with the existing device-to-device `transfer` command. For `fetch`, `dns` and `test`, an omitted `host` uses the exit's own device identity, which must be authorized by its policy.

Keep the lease receipt and close it when the task ends. The SOCKS5 URL contains a temporary password; omit it from logs and reports. `socks5h` resolves names at the exit. A session label supports grouped closure, such as `net close {"session":"task"}`. Reconnection requires a new lease; interrupted TCP requests are never replayed. On an unavailable exit, stop and report the failure; do not switch to the source device's own network.

`net run` applies a child-only proxy environment. curl and HTTPS Git are supported; another executable requires `proxy_aware=true` after verifying its behavior. It does not isolate arbitrary processes, hooks or helpers from the OS network. Prefer native `net fetch` for destination-enforced retrieval. Do not repeat a command after a lost receipt without checking whether it executed.

Responses larger than 32 KiB need an exit-side mounted `output` file. Redirects require a separately authorized fetch. Default policy denies private/metadata addresses and unlisted ports. Live external ACL/WAG revocation is checked every five seconds; explicit lease revocation cancels immediately. Consult [Network Fabric](docs/network-fabric.md) for policy fields, bounds, payload-counter semantics and supported extension capabilities.
