# Platform verification

[English setup](getting-started.md) · [中文入门](getting-started.zh-CN.md)

The [native workflow](../.github/workflows/release.yml) builds and runs both executables on six host architectures.

| Target | Native runner |
| --- | --- |
| x86_64-unknown-linux-gnu | Ubuntu 22.04 |
| aarch64-unknown-linux-gnu | Ubuntu 22.04 ARM |
| x86_64-apple-darwin | macOS 15 Intel |
| aarch64-apple-darwin | macOS 15 Apple Silicon |
| x86_64-pc-windows-msvc | Windows Server 2025 |
| aarch64-pc-windows-msvc | Windows 11 ARM |

These runner versions describe the validation environment. They are not a claim about the oldest supported operating system.

## Native protocol checks

[portable-smoke.py](../tests/portable-smoke.py) starts the real publisher and receiver with a temporary TLS certificate and account credentials on loopback. It uses Python's standard library and OpenSSL for the test certificate; the shipped executables do not require a Python or OpenSSL installation.

| Area | What the check exercises |
| --- | --- |
| Executables | Both versions match Cargo.toml; both help commands exit successfully |
| Configuration | Default home directory, explicit `-F`, saved credentials, and `ssmcp.env` |
| Tutorial | The exact [quickstart configuration](../examples/quickstart.toml), file readback, directory contents, empty Meta directory, and read-only enforcement |
| MCP transports | HTTP and stdio initialization, tool discovery, and real tool calls |
| CLI2MCP | Argument arrays including spaces, Unicode, shell punctuation and an empty argument; stdout, stderr and nonzero exit status |
| Local resources | File read/create/edit/write, Unicode filenames, home paths, skills and skill collections |
| Sessions | A fresh MCP client resumes the existing context and stdio process |
| Reload | Saving the publisher TOML preserves the unchanged active stdio process and context |

On Windows the fixture removes `HOME` and supplies `USERPROFILE`. This catches the local-resource path regression that native PowerShell users encountered. Its temporary home and configuration paths contain spaces. The test checks running child processes through their handles and avoids Unix-only symlink and signal assumptions.

The full [HTTPS suite](../tests/https-tunnel.py) also runs on Linux. It covers account isolation, imports, incremental streaming, mount replacement, session cleanup, and initialization before a publisher is online.

## Run from a source checkout

Python 3 and OpenSSL must be on `PATH`. On Windows, run from a shell that can find OpenSSL, such as Git Bash, or add its installation directory to `PATH`.

```sh
cargo test --locked
cargo build --locked --bins --target-dir target
python3 tests/portable-smoke.py --bin-dir target/debug
```

In Windows PowerShell, use `python` instead of `python3`. Specifying `--target-dir target` avoids accidentally testing old binaries when a global Cargo configuration selects another output directory. The smoke test rejects a binary whose version differs from Cargo.toml.

On Linux, `make test` builds into its selected Cargo target directory and runs both Python suites.

## Installer checks

Each native workflow job runs the matching installer against the latest published release in an isolated directory whose name contains a space, then starts the installed client with `--version`. Windows uses `-NoModifyPath` so the job does not modify user PATH. Downloads and checksum verification occur on the hosted runner.

The source build and published-client installation are separate results: the installer reports the release it downloaded, while the protocol test uses the binaries just built from the job's source commit. A successful source workflow does not publish a new release.

## Interactive checks

The protocol fixture signs its own short-lived credentials for its local receiver. Real browser OAuth, remote-provider behavior, and background-job login/logout lifecycles are covered by the manual steps in the setup guides. Native loopback results do not assert completion of those external interactions.
