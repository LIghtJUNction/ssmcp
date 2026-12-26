//! Foreground rescue mode: one command with only a relay address, no config file required.
//! Automatically discovers and mounts available shells across operating systems, displays
//! verification link + authorization code + terminal QR code, and optionally initializes config.toml.

use super::{publish_plan, setup, windows_shells};
use crate::{
    Result,
    config::{self, Config, editor::setup::Draft},
    publisher_oauth::Browser,
};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "\
Usage: ssmcp [-F FILE] rescue <relay> [--init | --save] [--device-name NAME] [--lang en|zh-CN] [--dry-run]

Start a foreground rescue session with no configuration file required.
Automatically discovers and mounts available shell programs on this OS,
then displays the verification link, authorization code, and terminal QR code.

Arguments:
  <relay>              Relay address (e.g. ssmcp.lmm.best, https://ssmcp.lmm.best,
                       relay.example.com:8443, or user@relay.example.com)

Options:
  --init, --save       Also initialize/save this relay and discovered shells to config.toml
  --device-name NAME   Set device prefix/name (default: ${HOSTNAME})
  --lang en|zh-CN      Display prompts in English or 简体中文 (auto-detected by default)
  --dry-run            Print discovered target and shells without connecting
  -h, --help           Show this help

Examples:
  ssmcp rescue ssmcp.lmm.best
  ssmcp rescue ssmcp.lmm.best --init
  ssmcp rescue alice@ssmcp.lmm.best:8443
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiscoveredShell {
    pub(crate) mount: String,
    pub(crate) path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RescueTarget {
    pub(crate) destination: String,
    pub(crate) port: Option<u16>,
}

pub(crate) fn parse_relay(raw: &str) -> Result<RescueTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("missing relay address (example: ssmcp rescue ssmcp.lmm.best)".into());
    }
    let endpoint = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("HTTPS://"));
    if trimmed.contains("://") && endpoint.is_none() {
        return Err("relay URL must use https://".into());
    }
    let rest = endpoint.unwrap_or(trimmed).trim_end_matches('/');
    let rest = rest
        .strip_suffix("/mcp")
        .or_else(|| rest.strip_suffix("/tunnel"))
        .unwrap_or(rest);
    if rest.contains('/') || rest.contains('?') || rest.contains('#') {
        return Err(
            "relay address must be a host, user@host, or https://host[:port] without extra paths"
                .into(),
        );
    }
    let (user, server) = match rest.split_once('@') {
        Some((u, h)) if endpoint.is_none() && config::valid_name(u) => (Some(u), h),
        Some(_) => return Err("invalid user@relay address".into()),
        None => (None, rest),
    };
    let (host, port) = match server.rsplit_once(':') {
        Some((h, p))
            if !server.ends_with(']') && !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) =>
        {
            let port = p
                .parse::<u16>()
                .ok()
                .filter(|&port| port != 0)
                .ok_or("relay port must be 1..=65535")?;
            (h, Some(port))
        }
        _ => (server, None),
    };
    let destination = match user {
        Some(u) => format!("{u}@{host}"),
        None => host.to_owned(),
    };
    if !config::valid_destination(&destination) {
        return Err(format!(
            "invalid relay address {raw:?}; expected host (e.g. ssmcp.lmm.best) or user@host"
        )
        .into());
    }
    Ok(RescueTarget { destination, port })
}

fn default_chinese_locale() -> bool {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = env::var(key) {
            let lower = val.to_ascii_lowercase();
            if lower.starts_with("zh") {
                return true;
            }
            if !lower.is_empty() && lower != "c" && lower != "posix" {
                return false;
            }
        }
    }
    false
}

#[cfg(unix)]
pub(crate) fn discover_shells() -> Vec<DiscoveredShell> {
    let candidates = ["bash", "zsh", "sh", "fish", "dash", "ash", "ksh", "pwsh"];
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/system/bin"),
        PathBuf::from("/data/data/com.termux/files/usr/bin"),
        PathBuf::from("/data/local/ssmcp/bin"),
    ];
    if let Some(prefix) = env::var_os("PREFIX") {
        dirs.push(PathBuf::from(prefix).join("bin"));
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }

    let mut found = Vec::new();
    let mut seen_mounts = BTreeSet::new();
    for name in candidates {
        for dir in &dirs {
            let candidate = dir.join(name);
            if !candidate.is_file() {
                continue;
            }
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(&candidate)
                    .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
            };
            if !executable {
                continue;
            }
            let mount = format!("/{name}");
            if seen_mounts.insert(mount.clone()) {
                found.push(DiscoveredShell {
                    mount,
                    path: candidate,
                });
            }
            break;
        }
    }
    found
}

#[cfg(windows)]
pub(crate) fn discover_shells() -> Vec<DiscoveredShell> {
    let mut found = Vec::new();
    let mut seen_mounts = BTreeSet::new();
    let mut path_dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|p| env::split_paths(&p).collect())
        .unwrap_or_default();

    let system_root = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let program_files = env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));

    let mut add_if_file = |mount: &str, candidates: &[PathBuf]| {
        if seen_mounts.contains(mount) {
            return;
        }
        for candidate in candidates {
            if candidate.is_file() {
                seen_mounts.insert(mount.to_owned());
                found.push(DiscoveredShell {
                    mount: mount.to_owned(),
                    path: candidate.clone(),
                });
                return;
            }
        }
    };

    let mut pwsh_candidates = vec![program_files.join(r"PowerShell\7\pwsh.exe")];
    for dir in &path_dirs {
        pwsh_candidates.push(dir.join("pwsh.exe"));
    }
    add_if_file("/pwsh", &pwsh_candidates);

    let mut powershell_candidates =
        vec![system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe")];
    for dir in &path_dirs {
        powershell_candidates.push(dir.join("powershell.exe"));
    }
    add_if_file("/powershell", &powershell_candidates);

    let mut cmd_candidates = Vec::new();
    if let Some(comspec) = env::var_os("ComSpec") {
        cmd_candidates.push(PathBuf::from(comspec));
    }
    cmd_candidates.push(system_root.join(r"System32\cmd.exe"));
    add_if_file("/cmd", &cmd_candidates);

    let mut bash_candidates = vec![
        program_files.join(r"Git\bin\bash.exe"),
        program_files.join(r"Git\usr\bin\bash.exe"),
    ];
    path_dirs.retain(|d| !d.as_os_str().is_empty());
    for dir in &path_dirs {
        bash_candidates.push(dir.join("bash.exe"));
    }
    add_if_file("/bash", &bash_candidates);

    found
}

fn render_rescue_toml(
    target: &RescueTarget,
    device_name: &str,
    shells: &[DiscoveredShell],
) -> Result<String> {
    let mut doc = toml_edit::DocumentMut::new();
    let mut host_table = toml_edit::Table::new();
    if let Some(port) = target.port {
        host_table.insert("server_port", toml_edit::value(i64::from(port)));
    }
    let prefix = if device_name == config::HOSTNAME_PUBLISHER || device_name.starts_with('/') {
        device_name.to_owned()
    } else {
        format!("/{device_name}")
    };
    host_table.insert("prefix", toml_edit::value(prefix));

    let mut mounts = toml_edit::Table::new();
    for shell in shells {
        let mut spec = toml_edit::InlineTable::new();
        spec.insert("source", shell.path.to_string_lossy().as_ref().into());
        spec.insert("mode", "0100".into());
        mounts.insert(&shell.mount, toml_edit::value(spec));
    }
    host_table.insert("mounts", toml_edit::Item::Table(mounts));

    let mut hosts = toml_edit::Table::new();
    hosts.insert(&target.destination, toml_edit::Item::Table(host_table));
    doc.insert("hosts", toml_edit::Item::Table(hosts));
    Ok(doc.to_string())
}

fn init_config(
    config_path: PathBuf,
    target: &RescueTarget,
    device_name: &str,
    shells: &[DiscoveredShell],
    win_shells: &[windows_shells::Shell],
) -> Result<PathBuf> {
    let mut draft = Draft::open(config_path)?;
    if !draft.targets().contains(&target.destination.as_str()) {
        draft.relay(&target.destination, target.port, device_name)?;
    }
    for shell in shells {
        let source = shell.path.to_string_lossy();
        // Skip occupied mount paths without failing initialization.
        let _ = draft.mount_shell(&target.destination, &shell.mount, &source);
    }
    for &shell in win_shells {
        let name = match shell {
            windows_shells::Shell::Cmd => "cmd",
            windows_shells::Shell::PowerShell => "powershell",
        };
        let _ = draft.allow_terminal(name);
    }
    let path = draft.path.clone();
    let (candidate, _) = draft.candidate()?;
    draft.commit(&candidate)?;
    Ok(path)
}

pub(super) async fn run(args: &[OsString], explicit_config: Option<&Path>) -> Result<ExitCode> {
    let mut relay_arg: Option<String> = None;
    let mut save_init = false;
    let mut dry_run = false;
    let mut device_name = config::HOSTNAME_PUBLISHER.to_owned();
    let mut lang_zh: Option<bool> = None;

    let mut idx = 0;
    while idx < args.len() {
        let arg = args[idx].to_str().ok_or("rescue arguments must be UTF-8")?;
        match arg {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--init" | "--save" => {
                save_init = true;
            }
            "--dry-run" => {
                dry_run = true;
            }
            "--device-name" | "--prefix" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .and_then(|v| v.to_str())
                    .ok_or("--device-name requires a value")?;
                let normalized = config::normalize_prefix(value)?;
                device_name = normalized;
            }
            "--lang" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .and_then(|v| v.to_str())
                    .ok_or("--lang requires en or zh-CN")?;
                lang_zh = match value.to_ascii_lowercase().as_str() {
                    "en" => Some(false),
                    "zh" | "zh-cn" => Some(true),
                    _ => return Err("--lang expects en or zh-CN".into()),
                };
            }
            other if other.starts_with('-') => {
                eprintln!("{HELP}");
                return Err(format!("unknown rescue option: {other}").into());
            }
            other => {
                if relay_arg.is_some() {
                    eprintln!("{HELP}");
                    return Err("rescue expects exactly one relay address".into());
                }
                relay_arg = Some(other.to_owned());
            }
        }
        idx += 1;
    }

    let Some(relay_arg) = relay_arg else {
        eprintln!("{HELP}");
        return Ok(ExitCode::from(2));
    };
    let target = parse_relay(&relay_arg)?;
    let zh = lang_zh.unwrap_or_else(default_chinese_locale);

    setup::with_locale(zh, async move {
        let shells = discover_shells();
        #[allow(unused_mut)]
        let mut win_shells = Vec::new();
        #[cfg(windows)]
        {
            if windows_shells::check_local(&[windows_shells::Shell::PowerShell]).is_ok() {
                win_shells.push(windows_shells::Shell::PowerShell);
            }
            if windows_shells::check_local(&[windows_shells::Shell::Cmd]).is_ok() {
                win_shells.push(windows_shells::Shell::Cmd);
            }
        }

        let port_suffix = target.port.map(|p| format!(":{p}")).unwrap_or_default();
        eprintln!(
            "{}: {}{}",
            setup::tr(
                "SSMCP Rescue Mode (foreground)",
                "SSMCP 救援模式（前台运行）"
            ),
            target.destination,
            port_suffix
        );
        if shells.is_empty() && win_shells.is_empty() {
            eprintln!(
                "{}",
                setup::tr(
                    "Warning: no shell executable was auto-discovered on this system.",
                    "警告：未在当前系统自动发现可用的 Shell 程序。"
                )
            );
        } else {
            eprintln!(
                "{}:",
                setup::tr("Auto-mounted shells", "自动发现并挂载的 Shell")
            );
            for shell in &shells {
                eprintln!("  {} -> {}", shell.mount, shell.path.display());
            }
            for shell in &win_shells {
                eprintln!("  (owner terminal) {:?}", shell);
            }
        }

        if save_init {
            let config_path = match explicit_config {
                Some(path) => path.to_path_buf(),
                None => config::default_path()?,
            };
            let saved = init_config(config_path, &target, &device_name, &shells, &win_shells)?;
            eprintln!(
                "{}: {}",
                setup::tr("Initialized configuration", "已初始化配置"),
                saved.display()
            );
        }

        let toml_text = render_rescue_toml(&target, &device_name, &shells)?;
        let config = Config::parse(Path::new("<rescue>"), &toml_text)?;

        if dry_run {
            println!("{toml_text}");
            return Ok(ExitCode::SUCCESS);
        }

        if !save_init {
            eprintln!(
                "{}",
                setup::tr(
                    "Tip: pass --init to save this relay and discovered shells to config.toml.",
                    "提示：添加 --init 可将此中继与自动发现的 Shell 保存为 config.toml。"
                )
            );
        }
        eprintln!(
            "{}",
            setup::tr(
                "Press Ctrl-C to stop rescue mode.",
                "按 Ctrl-C 退出救援模式。"
            )
        );

        publish_plan(
            &config,
            &target.destination,
            Some(Browser::DeviceCode),
            None,
            &win_shells,
            None,
            None,
        )
        .await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bare_host_url_port_and_optional_user() {
        assert_eq!(
            parse_relay("ssmcp.lmm.best").unwrap(),
            RescueTarget {
                destination: "ssmcp.lmm.best".into(),
                port: None
            }
        );
        assert_eq!(
            parse_relay("https://ssmcp.lmm.best/").unwrap(),
            RescueTarget {
                destination: "ssmcp.lmm.best".into(),
                port: None
            }
        );
        assert_eq!(
            parse_relay("https://ssmcp.lmm.best:8443/mcp").unwrap(),
            RescueTarget {
                destination: "ssmcp.lmm.best".into(),
                port: Some(8443)
            }
        );
        assert_eq!(
            parse_relay("alice@ssmcp.lmm.best:9443").unwrap(),
            RescueTarget {
                destination: "alice@ssmcp.lmm.best".into(),
                port: Some(9443)
            }
        );
        assert_eq!(
            parse_relay("localhost:8443").unwrap(),
            RescueTarget {
                destination: "localhost".into(),
                port: Some(8443)
            }
        );
        assert!(parse_relay("http://ssmcp.lmm.best").is_err());
        assert!(parse_relay("justalias").is_err());
    }

    #[test]
    fn discovers_shells_and_builds_valid_in_memory_config() {
        let shells = discover_shells();
        assert!(!shells.is_empty(), "expected at least one shell on host OS");
        let target = parse_relay("ssmcp.lmm.best").unwrap();
        let toml_text = render_rescue_toml(&target, config::HOSTNAME_PUBLISHER, &shells).unwrap();
        let parsed = Config::parse(Path::new("<rescue>"), &toml_text).unwrap();
        let (dest, host) = parsed.host("ssmcp.lmm.best").unwrap();
        assert_eq!(dest, "ssmcp.lmm.best");
        let plan = parsed.mounts_for(dest, host).unwrap();
        assert!(!plan.routes.is_empty());
    }

    #[test]
    fn init_config_creates_new_config_file_without_existing_config() {
        let random = ring::rand::generate::<[u8; 8]>(&ring::rand::SystemRandom::new()).unwrap();
        let dir = env::temp_dir().join(format!(
            "ssmcp-rescue-init-{}",
            data_encoding::HEXLOWER.encode(&random.expose())
        ));
        let path = dir.join("config.toml");
        let target = parse_relay("ssmcp.lmm.best:8443").unwrap();
        let shells = discover_shells();
        let saved = init_config(
            path.clone(),
            &target,
            config::HOSTNAME_PUBLISHER,
            &shells,
            &[],
        )
        .unwrap();
        assert_eq!(saved, path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("ssmcp.lmm.best"));
        assert!(text.contains("8443"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
