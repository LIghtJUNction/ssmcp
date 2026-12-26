#!/bin/sh
# Install the native SSMCP client from a verified GitHub Release. No root access is needed.
# Supports interactive first-time setup (relay server, local shell publishing, Linux mcpfs mount)
# while staying fully non-interactive in CI or with --non-interactive / --no-init.
set -eu

fail() {
    printf 'ssmcp install: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'USAGE'
Usage: sh install.sh [OPTIONS]

Options:
  --component ssmcp|ssmcpd         Install client (default) or receiver daemon
  --version vMAJOR.MINOR.PATCH     Install an exact release version (default: latest)
  --dir DIRECTORY                  Installation directory (default: ~/.local/bin)
  --lang zh-CN|en                  Prompt and guide language (default: auto-detect)
  --init                           Run interactive first-time setup if a TTY is available
  --no-init, --non-interactive     Skip interactive setup prompts
  -h, --help                       Show this help

Environment variables:
  SSMCP_VERSION, SSMCP_INSTALL_DIR, SSMCP_LANG, SSMCP_NON_INTERACTIVE=1

Linux x86_64/ARM64 requires glibc 2.35 or newer; macOS supports Intel/Apple Silicon.
Downloads are verified against the official GitHub Release SHA256SUMS before installation.
USAGE
}

component=ssmcp
release_version=${SSMCP_VERSION:-latest}
install_dir=${SSMCP_INSTALL_DIR:-"$HOME/.local/bin"}
lang_pref=${SSMCP_LANG:-}
init_mode=auto
if [ "${SSMCP_NON_INTERACTIVE:-0}" = 1 ] || [ -n "${CI:-}" ]; then
    init_mode=never
fi

while [ "$#" -gt 0 ]; do
    case "$1" in
        --version|--dir|--component|--lang)
            [ "$#" -ge 2 ] || fail "$1 requires a value"
            case "$2" in
                -h|--*) fail "$1 requires a value" ;;
            esac
            case "$1" in
                --version) release_version=$2 ;;
                --dir) install_dir=$2 ;;
                --component) component=$2 ;;
                --lang) lang_pref=$2 ;;
            esac
            shift 2
            ;;
        --init) init_mode=force; shift ;;
        --no-init|--non-interactive) init_mode=never; shift ;;
        -h|--help) usage; exit 0 ;;
        *) fail "unknown option: $1" ;;
    esac
done
case "$component" in ssmcp|ssmcpd) ;; *) fail "unknown component: $component" ;; esac
[ -n "$install_dir" ] || fail 'installation directory cannot be empty'

# Detect language (zh vs en)
is_zh=0
case "${lang_pref:-${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}}" in
    zh*|ZH*) is_zh=1 ;;
esac

msg() {
    if [ "$is_zh" = 1 ]; then
        printf '%s\n' "$1"
    else
        printf '%s\n' "$2"
    fi
}

if [ "$release_version" != latest ]; then
    release_version=${release_version#v}
    printf '%s\n' "$release_version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' \
        || fail 'version must be vMAJOR.MINOR.PATCH'
    release_version=v$release_version
fi

os=$(uname -s)
arch=$(uname -m)
case "$arch" in
    x86_64|amd64) arch=x86_64 ;;
    arm64|aarch64) arch=aarch64 ;;
    *) fail "unsupported CPU architecture: $arch" ;;
esac
case "$os" in
    Linux) target=$arch-unknown-linux-gnu ;;
    Darwin)
        # Prefer the native binary when this shell is running under Rosetta.
        if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
            arch=aarch64
        fi
        target=$arch-apple-darwin
        ;;
    *) fail "unsupported OS: $os; Windows uses install.ps1" ;;
esac

for program in curl tar mktemp; do
    command -v "$program" >/dev/null 2>&1 || fail "required command not found: $program"
done
if command -v sha256sum >/dev/null 2>&1; then
    hash_command=sha256sum
elif command -v shasum >/dev/null 2>&1; then
    hash_command=shasum
else
    fail 'sha256sum or shasum is required to verify the download'
fi

release_url=https://github.com/LIghtJUNction/ssmcp/releases
if [ "$release_version" = latest ]; then
    release_url=$release_url/latest/download
else
    release_url=$release_url/download/$release_version
fi
archive=ssmcp-$target.tar.gz
work_dir=$(mktemp -d "${TMPDIR:-/tmp}/ssmcp-install.XXXXXXXX")
pending=
cleanup() {
    rm -rf "$work_dir"
    if [ -n "$pending" ]; then rm -f "$pending"; fi
}
trap cleanup 0
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# Metadata is fetched only from the official release. Public binary mirrors
# never supply the trust root, and curl's user config cannot add credentials.
download_url() {
    # Older curl only checks --max-filesize when the server declares a size.
    # Apple /bin/sh (Bash 3.2) uses 1024-byte file-limit blocks even in POSIX
    # mode; Linux /bin/sh uses POSIX 512-byte blocks. The kernel also bounds
    # unknown/chunked transfers. A fresh shell keeps this limit out of later
    # phases, regardless of which shell invoked the installer.
    /bin/sh -c '
        case "$3" in ""|*[!0-9]*) exit 1 ;; esac
        case "$(uname -s)" in
            Darwin) file_limit_block=1024 ;;
            Linux) file_limit_block=512 ;;
            *) exit 1 ;;
        esac
        [ "$3" -gt 0 ] && [ "$(($3 % file_limit_block))" -eq 0 ] || exit 1
        ulimit -c 0 || exit 1
        ulimit -f "$(($3 / file_limit_block))" || {
            printf "%s\n" "ssmcp install: cannot enforce the download file-size limit" >&2
            exit 1
        }
        exec curl --disable --fail --silent --show-error --location \
            --connect-timeout 8 --speed-time 12 --speed-limit 65536 \
            --max-time 180 --max-filesize "$3" \
            --proto "=https" --proto-redir "=https" --tlsv1.2 \
            "$1" --output "$2"
    ' ssmcp-download "$1" "$2" "$3"
}
digest_file() {
    if [ "$hash_command" = sha256sum ]; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}
printf 'Downloading trusted checksums for %s…\n' "$target"
download_url "$release_url/SHA256SUMS" "$work_dir/SHA256SUMS" 262144 \
    || fail 'could not fetch trusted checksums from the official release'
expected=$(awk -v name="$archive" '$2 == name { print $1; count++ } END { if (count != 1) exit 1 }' "$work_dir/SHA256SUMS") \
    || fail 'release checksum entry is missing or duplicated'
printf '%s\n' "$expected" | grep -Eq '^[0-9a-f]{64}$' || fail 'invalid release checksum'
verified=false
for download_source in \
    "$release_url/$archive" \
    "https://ghfast.top/$release_url/$archive" \
    "https://gh-proxy.com/$release_url/$archive"; do
    rm -f "$work_dir/$archive"
    printf 'Downloading public archive: %s\n' "$download_source"
    if download_url "$download_source" "$work_dir/$archive" 268435456; then
        actual=$(digest_file "$work_dir/$archive")
        if [ "$actual" = "$expected" ]; then
            verified=true
            break
        fi
        printf 'ssmcp install: checksum mismatch; rejecting this source\n' >&2
    else
        printf 'ssmcp install: download failed, stalled or stayed too slow; trying the next source\n' >&2
    fi
done
[ "$verified" = true ] || fail 'all public download routes failed verification; existing installation was preserved'

tar -xzf "$work_dir/$archive" -C "$work_dir" "$component"
binary=$work_dir/$component
if [ ! -f "$binary" ] || [ -L "$binary" ]; then
    fail "release archive does not contain a regular $component executable"
fi
chmod 755 "$binary"
reported=$("$binary" --version) || fail 'downloaded executable cannot run on this system'
printf '%s\n' "$reported" | grep -Eq "^$component [0-9]+\.[0-9]+\.[0-9]+$" || fail 'unexpected executable version output'
if [ "$release_version" != latest ]; then
    [ "$reported" = "$component ${release_version#v}" ] || fail 'executable version differs from the requested release'
fi

mkdir -p "$install_dir"
destination=$install_dir/$component
# Do not follow executable links or replace other filesystem objects.
if [ -L "$destination" ] || { [ -e "$destination" ] && { [ ! -f "$destination" ] || [ ! -x "$destination" ]; }; }; then
    fail "refusing to replace a symlink, non-regular file or non-executable file: $destination"
fi
pending=$(mktemp "$install_dir/.$component.XXXXXXXX")
cat "$binary" > "$pending"
chmod 755 "$pending"
mv -f "$pending" "$destination"
pending=
printf 'Installed %s → %s\n' "$reported" "$destination"
[ "$component" = ssmcp ] || exit 0

# Resolve the executable a fresh shell will find. Merely finding an
# installation directory in PATH does not account for an older copy ahead of it.
installed_dir=$(CDPATH= cd -P "$install_dir" && pwd -P)
path_command=$(command -v ssmcp 2>/dev/null || true)
path_dir=
if [ -n "$path_command" ]; then
    path_dir=$(CDPATH= cd -P "$(dirname "$path_command")" 2>/dev/null && pwd -P) || path_dir=
fi
ssmcp_cmd=ssmcp
if [ "$path_dir" != "$installed_dir" ]; then
    ssmcp_cmd="$installed_dir/ssmcp"
fi

# Escape a string for safe TOML double-quoted literals.
toml_escape() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

# Read a line from the interactive terminal (works even under `curl ... | sh`).
prompt_read() {
    prompt_text=$1
    printf '%s' "$prompt_text" > /dev/tty
    IFS= read -r reply < /dev/tty || reply=
}

prompt_yn() {
    prompt_text=$1
    default_ans=$2
    prompt_read "$prompt_text"
    case "$reply" in
        [Yy]|[Yy][Ee][Ss]) return 0 ;;
        [Nn]|[Nn][Oo]) return 1 ;;
        "")
            [ "$default_ans" = y ] && return 0 || return 1
            ;;
        *)
            [ "$default_ans" = y ] && return 0 || return 1
            ;;
    esac
}

# Check if we have a real interactive terminal available.
can_prompt=0
if [ "$init_mode" != never ]; then
    if [ -t 0 ] || [ -r /dev/tty ]; then
        if (exec < /dev/tty > /dev/tty) 2>/dev/null; then
            can_prompt=1
        fi
    fi
fi

configured_relay=
configured_shells=0
configured_mcpfs=
config_file=$("$destination" config path 2>/dev/null || printf '%s/ssmcp/config.toml' "${XDG_CONFIG_HOME:-$HOME/.config}")

run_interactive_setup() {
    printf '\n' > /dev/tty
    if [ "$is_zh" = 1 ]; then
        printf '============================================================\n' > /dev/tty
        printf '  SSMCP 首次安装向导 (%s · %s)\n' "$reported" "$os/$arch" > /dev/tty
        printf '============================================================\n' > /dev/tty
    else
        printf '============================================================\n' > /dev/tty
        printf '  SSMCP First-Time Setup (%s · %s)\n' "$reported" "$os/$arch" > /dev/tty
        printf '============================================================\n' > /dev/tty
    fi

    if [ -f "$config_file" ]; then
        if [ "$is_zh" = 1 ]; then
            printf '检测到已有配置文件: %s\n' "$config_file" > /dev/tty
            if ! prompt_yn '是否重新初始化并覆盖现有配置（原文件将自动备份为 .bak）？[y/N]: ' n; then
                return 0
            fi
        else
            printf 'Existing configuration found: %s\n' "$config_file" > /dev/tty
            if ! prompt_yn 'Re-initialize and overwrite it (a .bak backup will be saved)? [y/N]: ' n; then
                return 0
            fi
        fi
    else
        if [ "$is_zh" = 1 ]; then
            if ! prompt_yn '是否现在进行首次交互式初始化配置（中继地址 / Shell 发布 / mcpfs）？[Y/n]: ' y; then
                return 0
            fi
        else
            if ! prompt_yn 'Run interactive first-time setup now (relay / shell publishing / mcpfs)? [Y/n]: ' y; then
                return 0
            fi
        fi
    fi

    # Step 1: Relay server address
    printf '\n' > /dev/tty
    if [ "$is_zh" = 1 ]; then
        printf '[1/3] 中继服务器地址\n' > /dev/tty
        printf '  用户名现为可选项，仅需输入服务器域名（例如 ssmcp.lmm.best）。\n' > /dev/tty
        printf '  仅当同一服务器需同时登录多个账号时才填 user@server。\n' > /dev/tty
        prompt_read '  中继地址 [默认 ssmcp.lmm.best，输入 skip 跳过]: '
    else
        printf '[1/3] Relay server address\n' > /dev/tty
        printf '  Username is optional — enter the relay host (e.g. ssmcp.lmm.best).\n' > /dev/tty
        printf '  Only use user@server when signing into multiple accounts on the same relay.\n' > /dev/tty
        prompt_read '  Relay address [default: ssmcp.lmm.best, type "skip" to skip]: '
    fi

    relay_input=$(printf '%s' "$reply" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
    case "$relay_input" in
        skip|SKIP) return 0 ;;
        "") relay_input=ssmcp.lmm.best ;;
    esac
    # Strip scheme and trailing slash if pasted as URL
    relay_input=$(printf '%s' "$relay_input" | sed 's|^https://||; s|^http://||; s|/.*$||')
    [ -n "$relay_input" ] || return 0
    configured_relay=$relay_input

    # Step 2: Publish local machine's shells?
    printf '\n' > /dev/tty
    discovered_list=
    for sh_name in bash zsh sh fish dash ash ksh pwsh; do
        for sh_dir in /usr/bin /bin /usr/local/bin /opt/homebrew/bin; do
            cand="$sh_dir/$sh_name"
            if [ -f "$cand" ] && [ -x "$cand" ]; then
                discovered_list="${discovered_list}${sh_name}|${cand}
"
                break
            fi
        done
    done

    if [ "$is_zh" = 1 ]; then
        printf '[2/3] 是否发布本机 Shell 程序\n' > /dev/tty
        if [ -n "$discovered_list" ]; then
            printf '  自动检测到本机可用 Shell:\n' > /dev/tty
            printf '%s' "$discovered_list" | while IFS='|' read -r sname spath; do
                [ -n "$sname" ] && printf '    /%s -> %s\n' "$sname" "$spath" > /dev/tty
            done
        fi
        if prompt_yn '  是否将以上 Shell 挂载并发布到中继（便于远程终端 / AI 执行命令）？[Y/n]: ' y; then
            configured_shells=1
        fi
    else
        printf '[2/3] Publish local shell(s)\n' > /dev/tty
        if [ -n "$discovered_list" ]; then
            printf '  Detected local shells:\n' > /dev/tty
            printf '%s' "$discovered_list" | while IFS='|' read -r sname spath; do
                [ -n "$sname" ] && printf '    /%s -> %s\n' "$sname" "$spath" > /dev/tty
            done
        fi
        if prompt_yn '  Publish these local shells to the relay (mode 0100)? [Y/n]: ' y; then
            configured_shells=1
        fi
    fi

    # Step 3: Mount as mcpfs? (Linux FUSE 3 only)
    printf '\n' > /dev/tty
    if [ "$os" = Linux ]; then
        if [ "$is_zh" = 1 ]; then
            printf '[3/3] 是否挂载为本机 mcpfs（Linux FUSE 3 目录投影）\n' > /dev/tty
            printf '  启用后，本机可像普通文件夹一样读写 ~/MCP 中的挂载树（不影响远端发布）。\n' > /dev/tty
            if prompt_yn '  是否启用 [mcpfs] 本机目录挂载？[y/N]: ' n; then
                prompt_read "  挂载目录路径 [默认 $HOME/MCP]: "
                mcpfs_dir=$(printf '%s' "$reply" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
                [ -n "$mcpfs_dir" ] || mcpfs_dir="$HOME/MCP"
                case "$mcpfs_dir" in
                    "~"|"~/"*) mcpfs_dir="$HOME${mcpfs_dir#\~}" ;;
                esac
                configured_mcpfs=$mcpfs_dir
                mkdir -p "$configured_mcpfs" 2>/dev/null || true
                if [ ! -e /dev/fuse ] || ! command -v fusermount3 >/dev/null 2>&1; then
                    printf '  提示：当前未检测到 /dev/fuse 或 fusermount3，启动挂载前请先安装 fuse3：\n' > /dev/tty
                    if command -v apt-get >/dev/null 2>&1; then
                        printf '    sudo apt-get update && sudo apt-get install -y fuse3\n' > /dev/tty
                    elif command -v pacman >/dev/null 2>&1; then
                        printf '    sudo pacman -S --needed fuse3\n' > /dev/tty
                    elif command -v dnf >/dev/null 2>&1; then
                        printf '    sudo dnf install -y fuse3\n' > /dev/tty
                    else
                        printf '    请使用系统包管理器安装 fuse3\n' > /dev/tty
                    fi
                fi
            fi
        else
            printf '[3/3] Local mcpfs mount (Linux FUSE 3)\n' > /dev/tty
            printf '  Projects your published tree as a local directory (e.g. ~/MCP) alongside remote publishing.\n' > /dev/tty
            if prompt_yn '  Enable local [mcpfs] mount? [y/N]: ' n; then
                prompt_read "  Mount directory [default: $HOME/MCP]: "
                mcpfs_dir=$(printf '%s' "$reply" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
                [ -n "$mcpfs_dir" ] || mcpfs_dir="$HOME/MCP"
                case "$mcpfs_dir" in
                    "~"|"~/"*) mcpfs_dir="$HOME${mcpfs_dir#\~}" ;;
                esac
                configured_mcpfs=$mcpfs_dir
                mkdir -p "$configured_mcpfs" 2>/dev/null || true
                if [ ! -e /dev/fuse ] || ! command -v fusermount3 >/dev/null 2>&1; then
                    printf '  Note: /dev/fuse or fusermount3 not found yet. Install fuse3 before mounting:\n' > /dev/tty
                    if command -v apt-get >/dev/null 2>&1; then
                        printf '    sudo apt-get update && sudo apt-get install -y fuse3\n' > /dev/tty
                    elif command -v pacman >/dev/null 2>&1; then
                        printf '    sudo pacman -S --needed fuse3\n' > /dev/tty
                    elif command -v dnf >/dev/null 2>&1; then
                        printf '    sudo dnf install -y fuse3\n' > /dev/tty
                    else
                        printf '    Install fuse3 using your distribution package manager.\n' > /dev/tty
                    fi
                fi
            fi
        fi
    else
        if [ "$is_zh" = 1 ]; then
            printf '[3/3] 本机 mcpfs 挂载：当前系统为 %s，FUSE mcpfs 仅支持 Linux；macOS 可直接使用远程 MCP、ssmcp shell 与救援模式。\n' "$os" > /dev/tty
        else
            printf '[3/3] Local mcpfs mount: FUSE mcpfs is Linux-only (%s uses remote MCP, ssmcp shell, and rescue mode natively).\n' "$os" > /dev/tty
        fi
    fi

    # Write config.toml atomically and validate with --check-config
    cfg_dir=$(dirname "$config_file")
    mkdir -p "$cfg_dir"
    if [ -f "$config_file" ]; then
        cp -p "$config_file" "${config_file}.bak"
    fi

    escaped_relay=$(toml_escape "$configured_relay")
    tmp_cfg=$(mktemp "$cfg_dir/.config.toml.XXXXXXXX")
    {
        printf '# Generated by ssmcp installer\n'
        printf '[hosts."%s"]\n' "$escaped_relay"
        printf 'prefix = "${HOSTNAME}"\n\n'
        printf '[hosts."%s".mounts]\n' "$escaped_relay"
        if [ "$configured_shells" = 1 ] && [ -n "$discovered_list" ]; then
            printf '%s' "$discovered_list" | while IFS='|' read -r sname spath; do
                if [ -n "$sname" ]; then
                    printf '"/%s" = { source = "%s", mode = "0100" }\n' "$sname" "$(toml_escape "$spath")"
                fi
            done
        else
            printf '# Add local folders or tools anytime with:\n'
            printf '#   ssmcp mount add /notes "$HOME/notes" --mode 0500\n'
        fi
        printf '\n[background]\n'
        printf 'target = "%s"\n' "$escaped_relay"
        if [ -n "$configured_mcpfs" ]; then
            printf '\n[mcpfs]\n'
            printf 'directory = "%s"\n' "$(toml_escape "$configured_mcpfs")"
        fi
    } > "$tmp_cfg"
    chmod 600 "$tmp_cfg"
    mv -f "$tmp_cfg" "$config_file"

    if "$destination" -F "$config_file" --check-config >/dev/null 2>&1; then
        if [ "$is_zh" = 1 ]; then
            printf '\n已写入并通过校验: %s\n' "$config_file" > /dev/tty
        else
            printf '\nConfiguration saved and verified: %s\n' "$config_file" > /dev/tty
        fi
    else
        if [ "$is_zh" = 1 ]; then
            printf '\n配置已写入 %s，请运行以下命令查看校验详情：\n  %s --check-config\n' "$config_file" "$ssmcp_cmd" > /dev/tty
        else
            printf '\nConfiguration written to %s; verify with:\n  %s --check-config\n' "$config_file" "$ssmcp_cmd" > /dev/tty
        fi
    fi
}

if [ "$can_prompt" = 1 ]; then
    run_interactive_setup
fi

# Always print clear, OS-specific usage instructions
relay_example=${configured_relay:-ssmcp.lmm.best}
printf '\n'
if [ "$is_zh" = 1 ]; then
    printf '============================================================\n'
    printf '  SSMCP 安装完成 — 快速上手指南 (%s)\n' "$os/$arch"
    printf '============================================================\n'
    if [ "$path_dir" != "$installed_dir" ]; then
        if [ -n "$path_command" ]; then
            printf '提示：当前 PATH 优先命中了另一份 ssmcp：%s\n' "$path_command"
        else
            printf '提示：将安装目录加入 PATH 后即可直接输入 ssmcp：\n'
            case "${SHELL:-}" in
                */zsh)  printf '  echo '\''export PATH="%s:$PATH"'\'' >> ~/.zshrc && source ~/.zshrc\n' "$installed_dir" ;;
                */fish) printf '  fish_add_path %s\n' "$installed_dir" ;;
                *)      printf '  echo '\''export PATH="%s:$PATH"'\'' >> ~/.bashrc && source ~/.bashrc\n' "$installed_dir" ;;
            esac
        fi
        printf '也可直接运行：%s\n\n' "$ssmcp_cmd"
    fi
    printf '1. 一行前台救援模式（零配置、自动挂载本机 Shell、终端显示二维码）：\n'
    printf '   %s rescue %s\n' "$ssmcp_cmd" "$relay_example"
    printf '2. 使用当前配置登录并前台启动发布：\n'
    printf '   %s %s\n' "$ssmcp_cmd" "$relay_example"
    printf '3. 后台常驻运行：\n'
    printf '   %s --background\n' "$ssmcp_cmd"
    if [ "$os" = Linux ]; then
        printf '4. 本机 mcpfs 目录挂载（Linux FUSE 3）：\n'
        printf '   %s mount %s\n' "$ssmcp_cmd" "${configured_mcpfs:-~/MCP}"
    fi
    printf '5. 常用管理命令：\n'
    printf '   %s mount list          # 查看挂载列表\n' "$ssmcp_cmd"
    printf '   %s mount add /notes ~/notes --mode 0500\n' "$ssmcp_cmd"
    printf '   %s doctor              # 检查环境与连通性\n' "$ssmcp_cmd"
    printf '   %s update              # 一键检查并升级版本\n' "$ssmcp_cmd"
    printf '============================================================\n'
else
    printf '============================================================\n'
    printf '  SSMCP Installed — Quickstart (%s)\n' "$os/$arch"
    printf '============================================================\n'
    if [ "$path_dir" != "$installed_dir" ]; then
        if [ -n "$path_command" ]; then
            printf 'Your PATH currently selects a different ssmcp: %s\n' "$path_command"
        else
            printf 'To run ssmcp by name, add this directory to PATH: %s\n' "$installed_dir"
            case "${SHELL:-}" in
                */zsh)  printf '  echo '\''export PATH="%s:$PATH"'\'' >> ~/.zshrc && source ~/.zshrc\n' "$installed_dir" ;;
                */fish) printf '  fish_add_path %s\n' "$installed_dir" ;;
                *)      printf '  echo '\''export PATH="%s:$PATH"'\'' >> ~/.bashrc && source ~/.bashrc\n' "$installed_dir" ;;
            esac
        fi
        printf 'Use the new executable directly: %s\n\n' "$ssmcp_cmd"
    fi
    printf '1. One-line foreground rescue mode (zero config, auto-mounts shells, terminal QR):\n'
    printf '   %s rescue %s\n' "$ssmcp_cmd" "$relay_example"
    printf '2. Sign in and publish using your config (username is optional):\n'
    printf '   %s %s\n' "$ssmcp_cmd" "$relay_example"
    printf '3. Run in the background:\n'
    printf '   %s --background\n' "$ssmcp_cmd"
    if [ "$os" = Linux ]; then
        printf '4. Mount locally via mcpfs (Linux FUSE 3):\n'
        printf '   %s mount %s\n' "$ssmcp_cmd" "${configured_mcpfs:-~/MCP}"
    fi
    printf '5. Useful commands:\n'
    printf '   %s mount list          # list mounts\n' "$ssmcp_cmd"
    printf '   %s mount add /notes ~/notes --mode 0500\n' "$ssmcp_cmd"
    printf '   %s doctor              # check environment & connectivity\n' "$ssmcp_cmd"
    printf '   %s update              # upgrade to latest release\n' "$ssmcp_cmd"
    printf '============================================================\n'
fi
