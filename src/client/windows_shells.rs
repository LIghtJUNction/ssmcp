//! Foreground-only Windows shell opt-in. Never interprets a program path from
//! a command, publisher configuration, environment variable or receiver.
use crate::{Result, config::Host, publisher_oauth::Browser};
use std::ffi::OsStr;

#[cfg(windows)]
mod implementation;
#[cfg(windows)]
pub(crate) use implementation::system_shell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shell {
    Cmd,
    PowerShell,
}

impl Shell {
    pub(super) fn parse(value: &OsStr) -> Result<Self> {
        match value.to_str() {
            Some("cmd") => Ok(Self::Cmd),
            Some("powershell") => Ok(Self::PowerShell),
            _ => Err("--windows-shell expects cmd or powershell".into()),
        }
    }
}

// The legacy relay sends only a command, not an authenticated caller identity.
pub(crate) const OWNER_EXEC_REQUIRED: &str =
    "Windows shell publishing requires authenticated owner-only relay execution";

pub(super) fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "cmd": check_local(&[Shell::Cmd]).is_ok(),
        "powershell": check_local(&[Shell::PowerShell]).is_ok(),
    })
}

pub(super) fn check_local(selected: &[Shell]) -> Result<()> {
    #[cfg(windows)]
    for &shell in selected {
        implementation::check(shell)?;
    }
    #[cfg(not(windows))]
    if !selected.is_empty() {
        return Err("Windows terminal requires Windows".into());
    }
    Ok(())
}

pub(super) fn check_config(
    policy: Option<crate::config::WindowsTerminal>,
    selected: &[Shell],
) -> Result<()> {
    let p = policy.unwrap_or_default();
    if selected.iter().any(|shell| match shell {
        Shell::Cmd => !p.cmd,
        Shell::PowerShell => !p.powershell,
    }) {
        return Err("selected Windows terminal is no longer enabled in the configuration; review before publishing".into());
    }
    Ok(())
}

impl From<Shell> for crate::tunnel::owner_terminal::Terminal {
    fn from(value: Shell) -> Self {
        match value {
            Shell::Cmd => Self::Cmd,
            Shell::PowerShell => Self::Powershell,
        }
    }
}

#[cfg(windows)]
pub(crate) async fn run(
    terminal: crate::tunnel::owner_terminal::Terminal,
    args: &[String],
) -> std::io::Result<serde_json::Value> {
    use crate::tunnel::owner_terminal::Terminal;
    let shell = match terminal {
        Terminal::Cmd => Shell::Cmd,
        Terminal::Powershell => Shell::PowerShell,
    };
    implementation::run(shell, args, std::time::Duration::from_secs(60)).await
}

pub(super) fn foreground(args: &[std::ffi::OsString]) -> Result<(&str, Browser)> {
    let (target, browser) = match args {
        [flag, target] if flag == "--device-code" => (target, Browser::DeviceCode),
        [flag, target] if flag == "--browser" => (target, Browser::Local),
        [target, flag] if flag == "--device-code" => (target, Browser::DeviceCode),
        [target, flag] if flag == "--browser" => (target, Browser::Local),
        [target] => (target, Browser::Terminal),
        _ => return Err("Windows shells require one explicit foreground publisher target".into()),
    };
    let target = target
        .to_str()
        .filter(|target| !target.starts_with('-'))
        .ok_or("Windows shells require an explicit server or user@server")?;
    if crate::config::split_destination(target).is_none() {
        return Err("Windows shells require an explicit server or user@server".into());
    }
    Ok((target, browser))
}

pub(crate) fn configured_shells(policy: Option<crate::config::WindowsTerminal>) -> Vec<Shell> {
    let Some(p) = policy else {
        return Vec::new();
    };
    let mut selected = Vec::new();
    if p.powershell {
        selected.push(Shell::PowerShell);
    }
    if p.cmd {
        selected.push(Shell::Cmd);
    }
    selected
}

pub(crate) fn supports_target(target: &str, destination: &str, host: &Host) -> bool {
    target == destination
        && host.lan_token_file.is_none()
        && !destination
            .to_ascii_lowercase()
            .trim_end_matches('.')
            .ends_with(".local")
}

pub(super) fn check_target(
    selected: &[Shell],
    target: &str,
    destination: &str,
    host: &Host,
) -> Result<()> {
    if !selected.is_empty() && !supports_target(target, destination, host) {
        return Err("Windows terminal requires the exact selected OAuth publisher account".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_policy_selection_is_explicit_and_rejects_stale_enablement() {
        use crate::config::WindowsTerminal;
        let pwsh = WindowsTerminal {
            cmd: false,
            powershell: true,
        };
        assert!(check_config(Some(pwsh), &[Shell::PowerShell]).is_ok());
        assert!(check_config(Some(pwsh), &[]).is_ok());
        assert!(check_config(Some(pwsh), &[Shell::Cmd]).is_err());
        assert!(check_config(Some(WindowsTerminal::default()), &[Shell::PowerShell]).is_err());
        assert!(check_config(None, &[Shell::PowerShell]).is_err());
    }

    #[test]
    fn terminal_policy_launch_rejects_mixing_selection_modes_and_temporary_config() {
        use super::super::launch::Launch;
        fn args<const N: usize>(arr: [&str; N]) -> [std::ffi::OsString; N] {
            arr.map(std::ffi::OsString::from)
        }
        let mixed = args([
            "--windows-config-shell",
            "powershell",
            "--windows-shell",
            "cmd",
            "owner@relay.test",
        ]);
        assert!(Launch::parse(&mixed).is_err());
        let temporary = args([
            "--config-toml",
            "[windows_terminal]",
            "--windows-config-shell",
            "powershell",
            "owner@relay.test",
        ]);
        let (launch, rest) = Launch::parse(&temporary).unwrap();
        assert!(launch.config_windows_shells);
        assert!(launch.persistent().is_err());
        assert_eq!(foreground(rest).unwrap().0, "owner@relay.test");
        let ordinary = args(["-F", "config.toml", "owner@relay.test"]);
        let (launch, _) = Launch::parse(&ordinary).unwrap();
        assert!(launch.windows_shells.is_empty());
    }

    #[test]
    fn terminals_require_exact_oauth_target() {
        let host = toml::from_str::<Host>("").unwrap();
        for (target, destination) in [
            ("alias", "alice@relay.example"),
            ("alice@receiver.LOCAL.", "alice@receiver.LOCAL."),
        ] {
            assert!(check_target(&[Shell::Cmd], target, destination, &host).is_err());
        }
        assert!(
            check_target(
                &[Shell::Cmd],
                "alice@relay.example",
                "alice@relay.example",
                &host
            )
            .is_ok()
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn capability_probe_fails_closed_on_other_platforms() {
        assert_eq!(
            capabilities(),
            serde_json::json!({"cmd": false, "powershell": false})
        );
    }

    #[test]
    fn only_explicit_foreground_targets_are_accepted() {
        let argv = |args: &[&str]| {
            args.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert!(foreground(&argv(&["--device-code", "alice@relay.example"])).is_ok());
        for args in [
            &["--background", "alice@relay.example"][..],
            &["route", "login", "alice@relay.example"],
            &["login", "alice@relay.example"],
            &["--check-config"],
            &["alias"],
            &["alice@"],
            &["alice@relay.example@other.example"],
        ] {
            assert!(foreground(&argv(args)).is_err());
        }
    }
}
