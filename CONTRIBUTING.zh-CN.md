# 参与 SSMCP 贡献

[English](CONTRIBUTING.md)

欢迎参与 SSMCP，让跨设备访问已明确授权的文件、命令和 MCP 服务更方便。客户端和中继均采用 MIT 许可证开源。一个小而准确的修复、一个可靠的回归测试或一段清晰的文档都有价值。开始贡献无需服务器账户、Root 手机或付费 AI 订阅。

## 1. 寻找任务

查看 [开放 Issue](https://github.com/LIghtJUNction/ssmcp/issues) 与 [开放 PR](https://github.com/LIghtJUNction/ssmcp/pulls)。选择范围明确的任务，复现问题。希望与其他人协调时，可在 Issue 下简短说明计划；无需公开私人联系方式。预期行为不明确时，欢迎先提问。

## 2. 搭建开发环境

安装 Git 与 [rustup](https://rustup.rs/)。仓库通过 `rust-toolchain.toml` 固定 **Rust 1.100.0**、rustfmt 与 Clippy。Linux 需要 C 编译器及 libc 开发文件（例如 Ubuntu 的 build-essential）；macOS 需要 Xcode Command Line Tools；Windows 需要 MSVC C++ Build Tools 和 Windows SDK。Python 3（推荐 3.11+）用于集成测试，Node.js 用于可选 Android/Omarchy JavaScript 测试。Linux/macOS 可使用 GNU Make，Windows 可以逐条执行 Cargo/Python 命令。

在 GitHub Fork 后：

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

调试程序位于 `target/debug/ssmcp` 和 `target/debug/ssmcpd`（Windows 加 .exe），无需系统安装或 Root 权限。首次构建下载依赖可能需要数分钟。使用 `--locked`，依赖升级另行讨论。依赖缓存完整时可使用 `--offline`。

## 3. 首个本地冒烟测试

示例使用临时目录及独立配置，只共享一份合成只读文件，无需登录中继。Linux/macOS：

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

预期：配置有效，并输出 "Hello, SSMCP!"。Windows 可在临时目录中用相同的 `-F config.toml` 参数执行 .exe。配置格式参考 [入门指南](docs/getting-started.zh-CN.md) 或根 README 的只读文件示例。

## 4. PR 前运行测试

在仓库根目录执行：

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --bins
python3 tests/filesystem-help.py --binary target/debug/ssmcp
```

资源有限时，可为 Cargo build/test/Clippy 增加 `-j 2`。针对性的 Rust 单元测试可以用 `cargo test --locked --lib FILTER`。Makefile 还提供 `make check`、`make test-cli`、`make test-config`、`make test` 和 Linux 主机的 `make test-magisk`，后者可能启动隔离服务、测试夹具或依赖特定平台。参照现有 [rust.yml](.github/workflows/rust.yml)；Windows 可替换为 `python` 和 .exe 路径。

按修改范围选择测试：

| 模块 | 命令（仓库根目录） |
|---|---|
| 配置、挂载、插件 | `make test-config` |
| 云文件上传工具 | `python3 tests/upload-file.py` |
| 离线安装器 | `python3 tests/install-offline.py` |
| Android 只读更新计划 | `python3 tests/android-update-plan.py` |
| 网站和插件目录 | `python3 -m unittest discover -s website` |
| Magisk 菜单 | `node tests/magisk-menu.js` |
| Omarchy 补全和插件管理器 | `node tests/omarchy-completion.mjs`；`node tests/omarchy-plugins.mjs "$(pwd)/target/debug/ssmcp"` |
| 端到端文件传输 | `python3 tests/file-transfer.py --bin-dir target/debug`（隔离本地 TLS 夹具）；`python3 tests/receive-file.py --bin-dir target/debug` 额外需要访问固定版本公开 HTTPS 测试文件。 |

不同平台与发布检查各有适用范围。Linux 专属测试、软件包签名和真机测试由具备相应环境的维护者执行。请坦诚记录未能执行的测试。使用当前源码实际产生的二进制文件。文档改动请使用 `python3 tests/readme-parity.py`，如遇已有失败请记录实际输出。

## 5. 代码导航

- `src/bin/`：客户端和中继入口；`src/config/`：配置、挂载与插件生命周期。
- `src/client/`、`src/proxy/`、`src/network/`、`src/tunnel/`：客户端、代理、路由与传输。
- `scripts/`、`tests/`：安装器、文件上传、发布辅助工具及集成测试夹具。
- `plugins/` 与 [插件文档](docs/plugins.zh-CN.md)：审核后的插件注册表与 manifest 规范。
- `website/`、`packaging/omarchy/`、`apps/ssmcp-android/`、`packaging/magisk/`：界面与平台集成。核心编译独立于这些平台。

优先最小改动，附回归测试。保持权限边界、明确审批、TLS 验证、配置兼容和回滚能力。使用临时目录与合成测试数据。Git 仓库只提交源码和必要测试输入，真实凭证、设备标识、私人截图、二进制与生成媒体应留在私有或适当的产物渠道。安全敏感问题请通过维护者的 GitHub 联系方式私下报告。

## 6. 提交贡献

阅读 [AGENTS.md](AGENTS.md) 的维护者约定。上游 main 为活跃分支，其中直接推送 main 的流程面向有权限的维护者。外部贡献者在自己的 fork 分支上提交，通过 PR 进入上游 main，无需拥有上游写权限。

```sh
git diff --check
git status --short
git add path/to/changed-file path/to/test
git commit -m "Fix: short description"
git push -u origin HEAD
```

个人 Git 环境支持签名时可使用签名提交，私钥由贡献者自行保管。PR 中说明问题、复现步骤、改动、实际测试命令与结果、局限以及兼容性影响，关联相应 Issue。每个 PR 专注一件事情，保留现有测试与评审门禁。

我们欢迎真实、独立的贡献与交流，尊重每位贡献者的署名。欢迎先提问或者从更小的改进开始。
