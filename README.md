# SSMCP

SSMCP mounts and forwards MCP services. It ships two independent commands.

- `ssmcp` reads local resources and publishes them directly to the selected host over HTTPS.
- `ssmcpd` runs on the receiving host, where it serves the account homepage and mounted MCP endpoints.

English · [简体中文](README.zh-CN.md)

```sh
cargo install --path . --locked
```

[GitHub Releases](https://github.com/LIghtJUNction/ssmcp/releases/latest) provides Linux, macOS, and Windows binaries, client installers, Arch package recipes, and the configuration-only Magisk ZIP for arm64 Android. Arch Linux users can install `ssmcp` from source through the AUR, or use `ssmcp-bin` for the official binaries. [Magisk setup](packaging/magisk/README.md)

Create `~/.config/ssmcp/config.toml` or use `ssmcp -F FILE`. If `XDG_CONFIG_HOME` is set, SSMCP looks for `ssmcp/config.toml` there.

```toml
# Optional: uncomment to register resources from Codex and Claude Code.
# [[imports]]
# path = "~/.codex/config.toml"
# prefix = "/codex"
#
# [[imports]]
# path = "~/projects/demo/.mcp.json"
# prefix = "/cc"

# Define a loopback HTTP MCP server named /local/notes.
[resources."/local/notes"]
url = "http://127.0.0.1:4100/mcp"

# A stdio server starts when an MCP client initializes a session.
# [resources."/local/tools"]
# command = "python3"
# args = ["notes_server.py"]
# cwd = "./tools"

# Left side: path under the account’s MCP root. /notes is served at /mcp/notes.
# Right side: publishing machine’s resource, written as resource:<name>.
# Use "/" on the left to mount directly at /mcp.
[mounts]
"/notes" = "resource:/local/notes"
# "/search" = "resource:/cc/search"

[hosts."alice@localhost"]
# Command alias: ssmcp dev selects this profile.
alias = "dev"
# Optional. Defaults to 443. Set this only if the receiving daemon uses another HTTPS port.
# server_port = 8443
# Environment variable in the shell running ssmcp with Alice’s account token.
token_env = "SSMCP_ALICE_TOKEN"
# For a private CA, use a PEM file relative to this config file.
# ca_file = "certs/dev-ca.pem"

# Optional host routes. Matching paths override shared routes for this host.
# [hosts."alice@localhost".mounts]
# "/notes" = "resource:/codex/notes"
```

Set `SSMCP_ALICE_TOKEN` and any imported resource variables in the shell that runs `ssmcp`. Use `ssmcp alice@localhost` or its alias `ssmcp dev` to publish to the same host. To publish to another machine, use its hostname in the profile and command. The resources always come from the machine running `ssmcp`.

While the publish session is active, use `https://localhost/mcp/notes` in your MCP client and provide Alice’s token as `Authorization: Bearer <token>`. The same URL resolves to a different mount when authenticated as another account. Sign in at `https://localhost/` to see your own mount directory.

On connection, the publisher shows its hostname, the local resource and the receiving endpoint.

```text
laptop resource /local/notes -> https://localhost/mcp/notes (alice)
```

Existing mount values such as `"/local/notes"` also work.

Imports and definitions register resources. For example, a server called `notes` imported with the `/codex` prefix becomes `/codex/notes`. Reference a resource from `[mounts]` or a host's `mounts` to expose it.

Imports read the TOML `mcp_servers` table or the JSON `mcpServers` and `servers` objects. Relative import paths resolve from the SSMCP config. Later imports replace resources with the same name, and explicitly defined resources take precedence. A host's mounts take precedence over shared mounts at the same path.

Loopback Streamable HTTP services run independently. Stdio subprocesses start per MCP session and are cleaned up when the session ends or `ssmcp` stops. Disconnected idle sessions expire after five minutes. Relative working directories resolve from the resource's source file, and the default is that file's directory.

## Run the server

Use systemd to run `ssmcpd` on the receiving host. To install from source, build as your regular user, then install the binaries and the unit.

```sh
make build
sudo make install-built install-systemd
```

If a package already installed the binary under `/usr/bin` and did not include a unit, run `sudo make install-systemd PREFIX=/usr` from the source checkout.

Write the following to `/etc/ssmcpd/tunnel.toml` and place the TLS files where the configuration points.

```sh
sudo mkdir -p /etc/ssmcpd
sudoedit /etc/ssmcpd/tunnel.toml
```

```toml
[server]
# One HTTPS listener for the homepage, MCP requests, and tunnels.
listen = "0.0.0.0:443"
# PEM files for the TLS certificate chain and private key.
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# Server-only key used to sign and verify account tokens.
token_key_env = "SSMCP_TOKEN_KEY"
```

Create the server signing key once. Systemd reads it from the root-only `/etc/ssmcpd/ssmcpd.env` file. This command preserves an existing file.

```sh
sudo sh -c 'umask 077; set -C; key=$(openssl rand -hex 32) && printf "SSMCP_TOKEN_KEY=%s\n" "$key" > /etc/ssmcpd/ssmcpd.env'
```

Enable the service and start it.

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now ssmcpd.service
systemctl status ssmcpd.service
```

Use `journalctl -u ssmcpd.service -f` to follow the logs. After editing the configuration or environment file, run `sudo systemctl restart ssmcpd.service` to apply the changes.

### Sign in with GitHub

For `ssmcp.lmm.best`, register a GitHub OAuth App with these URLs. [GitHub OAuth App setup](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app)

| GitHub OAuth App field | Value |
| --- | --- |
| Homepage URL | `https://ssmcp.lmm.best/` |
| Authorization callback URL | `https://ssmcp.lmm.best/oauth/github/callback` |

Append this section to the server configuration.

```toml
[oauth.github]
# Client ID from the GitHub OAuth App.
client_id = "YOUR_GITHUB_CLIENT_ID"
# Put the GitHub Client Secret in this environment variable on the server.
client_secret_env = "SSMCP_GITHUB_CLIENT_SECRET"
# Use the same callback URL in GitHub and ssmcpd.
redirect_uri = "https://ssmcp.lmm.best/oauth/github/callback"
# Optional sign-in restriction. Omit it to allow any GitHub account.
# allowed_user_ids = [12345678]
```

Set `SSMCP_GITHUB_CLIENT_SECRET` in `/etc/ssmcpd/ssmcpd.env` and restart `ssmcpd.service`. Open the homepage, choose **Sign in with GitHub**, then **Get SSMCP token**. The homepage shows your SSMCP account, such as `github-12345678`. Use that account in your publisher profile, for example `ssmcp github-12345678@ssmcp.lmm.best`. Put the issued SSMCP token in the configured `token_env` in the shell running `ssmcp` and supply the same token as the MCP client’s Bearer credential. The token is valid for 30 days.

GitHub accounts keep their mounts if their GitHub handle changes. SSMCP uses GitHub’s stable numeric user ID to identify them. [GitHub’s OAuth best practices](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/best-practices-for-creating-an-oauth-app#use-the-durable-unique-id-to-store-the-user)

### Issue a token manually

On the receiving host, load the service’s signing key and issue a 30-day SSMCP credential for Alice.

```sh
sudo sh -c 'set -a; . /etc/ssmcpd/ssmcpd.env; set +a; exec ssmcpd token alice'
```

Alice can use it to sign in to the homepage, authenticate the publisher, and connect her MCP client to her own mounts.

The tunnel uses WebSocket over TLS. The publisher validates the certificate and hostname, including `localhost`. Use `ca_file` in the host profile for a private CA in PEM format.

## Development

Run `cargo test --locked` for the Rust tests. `make test` also exercises both binaries end to end with real TLS using Python and OpenSSL test fixtures.

[SSHarness](https://github.com/LIghtJUNction/ssharness) is the separate project for terminal and development tools. It can be run as an upstream MCP service.

[MIT license](LICENSE)
