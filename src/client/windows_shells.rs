//! Foreground-only Windows shell opt-in. Never interprets a program path from
//! a command, publisher configuration, environment variable or receiver.
use crate::{
    Result,
    config::{Host, MountPlan},
    publisher_oauth::Browser,
};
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
    serde_json::json!({"cmd": false, "powershell": false})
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
        .ok_or("Windows shells require an explicit user@server")?;
    let (user, server) = target
        .split_once('@')
        .ok_or("Windows shells require an explicit user@server")?;
    if user.is_empty() || server.is_empty() || server.contains('@') {
        return Err("Windows shells require an explicit user@server".into());
    }
    Ok((target, browser))
}

pub(super) fn add(
    _plan: &mut MountPlan,
    selected: &[Shell],
    _target: &str,
    _destination: &str,
    _host: &Host,
) -> Result<()> {
    if selected.is_empty() {
        Ok(())
    } else {
        Err(OWNER_EXEC_REQUIRED.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannot_synthesize_shells_even_for_the_exact_owner_target() {
        let mut plan = MountPlan::default();
        let host = toml::from_str::<Host>("").unwrap();
        add(
            &mut plan,
            &[],
            "alice@relay.example",
            "alice@relay.example",
            &host,
        )
        .unwrap();
        assert!(plan.routes.is_empty());
        for (target, destination) in [
            ("alice@relay.example", "alice@relay.example"),
            ("alias", "alice@relay.example"),
            ("alice@receiver.local", "alice@receiver.local"),
            ("alice@receiver.LOCAL.", "alice@receiver.LOCAL."),
        ] {
            assert_eq!(
                add(&mut plan, &[Shell::Cmd], target, destination, &host)
                    .unwrap_err()
                    .to_string(),
                OWNER_EXEC_REQUIRED
            );
            assert!(plan.routes.is_empty());
        }
    }

    #[test]
    fn capability_probe_fails_closed_without_authenticated_owner_execution() {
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
