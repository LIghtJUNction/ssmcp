# Contributing to SSMCP

[简体中文](CONTRIBUTING.zh-CN.md)

Thanks for helping make cross-device access to explicitly shared files, commands and MCP services easier to use. SSMCP is MIT-licensed on both client and relay sides. A small, focused fix, a reliable regression test or a clearer explanation is valuable. You do not need a server account, a rooted phone or a paid AI subscription to begin.

## 1. Find a task

Check [open issues](https://github.com/LIghtJUNction/ssmcp/issues) and [open pull requests](https://github.com/LIghtJUNction/ssmcp/pulls). Pick a scoped issue, reproduce it, and leave a short comment describing your intended change if you want to coordinate. A claim is optional; no private contact information is required. Ask a question on the issue if the expected behavior is unclear.

## 2. Set up your development environment

Install Git and [rustup](https://rustup.rs/). The repository pins **Rust 1.100.0**, rustfmt and Clippy in `rust-toolchain.toml`. Use a C compiler and libc headers on Linux (e.g. build-essential on Ubuntu), Xcode Command Line Tools on macOS, or MSVC C++ build tools and Windows SDK on Windows. Python 3 (3.11+ recommended) runs integration fixtures; Node.js runs optional Android/Omarchy JavaScript tests. GNU Make is convenient on Linux/macOS but individual Cargo/Python commands are sufficient on Windows.

Fork on GitHub, then:

```sh
git clone https://github.com/YOUR-NAME/ssmcp.git
cd ssmcp
git remote add upstream https://github.com/LIghtJUNction/ssmcp.git
git fetch upstream main
git switch -c fix/short-description upstream/main
rustup show active-toolchain
cargo metadata --locked --no-deps --format-version 1
cargo build --locked --bins
```

The debug executables are `target/debug/ssmcp` and `target/debug/ssmcpd` (append .exe on Windows). No system install or root privileges are necessary. The first build downloads crates and can take several minutes. Prefer `--locked`; discuss dependency updates separately. On subsequent builds, `--offline` is useful once all dependencies are cached.

## 3. First local smoke test

Run in a temporary directory. This example explicitly authorizes just one read-only synthetic file and uses an isolated config; there is no relay login. Linux/macOS:

```sh
bin="$(pwd)/target/debug/ssmcp"
(
  demo="$(mktemp -d)"
  trap 'rm -rf -- "$demo"' EXIT
  export HOME="$demo" XDG_CONFIG_HOME="$demo/config" XDG_STATE_HOME="$demo/state"
  printf 'Hello, SSMCP!\n' > "$demo/note.txt"
  cat > "$demo/config.toml" <<'EOF'
publisher_name = "demo"
[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
EOF
  "$bin" --version
  "$bin" -F "$demo/config.toml" config validate
  "$bin" -F "$demo/config.toml" shell 'read /hello.txt'
)
```

Expected: valid configuration and text "Hello, SSMCP!". On Windows, use a temporary directory and the equivalent explicit `-F config.toml` commands with the .exe. See [getting started](docs/getting-started.md#try-the-file-tree-locally) or the root README's read-only example for the configuration format.

## 4. Test before opening a PR

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --bins
python3 tests/filesystem-help.py --binary target/debug/ssmcp
```

On a resource-limited host, add `-j 2` to Cargo build/test/Clippy. Target a relevant Rust unit test with `cargo test --locked --lib FILTER`. The Makefile also offers `make check`, `make test-cli`, `make test-config`, `make test`, and Linux-host `make test-magisk`; the latter gates may run local services, fixtures and platform-specific tests. Follow the existing workflow in [rust.yml](.github/workflows/rust.yml). Windows users may use `python` and .exe paths.

Choose targeted tests for your change:

| Area | Command (repository root) |
|---|---|
| Configuration, mounts, plugins | `make test-config` |
| Cloud file uploader | `python3 tests/upload-file.py` |
| Offline installer | `python3 tests/install-offline.py` |
| Android read-only update planning | `python3 tests/android-update-plan.py` |
| Website/registry | `python3 -m unittest discover -s website` |
| Magisk menu | `node tests/magisk-menu.js` |
| Omarchy completion and plugin manager | `node tests/omarchy-completion.mjs`; `node tests/omarchy-plugins.mjs "$(pwd)/target/debug/ssmcp"` |
| End-to-end transfers | `python3 tests/file-transfer.py --bin-dir target/debug` (isolated local TLS fixture); `python3 tests/receive-file.py --bin-dir target/debug` additionally needs public HTTPS access to a pinned fixture. |

The CI/workflow and platform matrix are not interchangeable: Linux-only tests and release signing/device smoke tests are maintainer-side. Report any checks you could not run. Do not use an installed older CLI in a test intended to validate your checkout. Use `python3 tests/readme-parity.py` for documentation changes, and report any pre-existing failures with exact output.

## 5. Where to make changes

- `src/bin/`: native CLI and relay entry points; `src/config/`: configuration, mounts and plugin lifecycle.
- `src/client/`, `src/proxy/`, `src/network/`, `src/tunnel/`: client, relay, routing and transport.
- `scripts/`, `tests/`: installer, cloud uploader, release helpers and integration fixtures.
- `plugins/` and [docs/plugins.md](docs/plugins.md): reviewed plugin registry and manifest schema.
- `website/`, `packaging/omarchy/`, `apps/ssmcp-android/`, `packaging/magisk/`: UI and platform integrations. The core source build does not require these platforms.

Prefer minimal changes and a regression test. Preserve permission boundaries, explicit approvals, TLS verification, backwards-compatible configuration and rollback behavior. Use temporary directories and synthetic fixtures. Do not add real credentials, account tokens, device identifiers, private screenshots, compiled binaries, or generated media to Git. Report security-sensitive issues privately through the maintainer's GitHub contact rather than posting exploit details.

## 6. Submit your contribution

Read [AGENTS.md](AGENTS.md) for maintainer workflows. Main is the active upstream development branch; the direct-to-main instructions are for authorized maintainers. External contributors should keep changes on their own fork branch and open a PR targeting upstream main. Do not require upstream write permission from new contributors.

```sh
git diff --check
git status --short
git add path/to/changed-file path/to/test
git commit -m "Fix: short description"
git push -u origin HEAD
```

Use signed commits if your own Git setup supports them; do not share private signing keys. Describe the problem, reproduction, change, exact test commands/results, limitations and any compatibility notes in the PR. Link the relevant issue. Keep unrelated formatting, dependency bumps and generated assets out. Preserve test and review gates; changes are reviewed before merging.

We value authentic external contributions and collaboration. Credit remains with the contributor; you're welcome to ask for guidance or propose a smaller fix first.
