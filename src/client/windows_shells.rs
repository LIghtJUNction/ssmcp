//! Foreground-only Windows shell opt-in. Never interprets a program path from
//! a command, publisher configuration, environment variable or receiver.
use std::ffi::OsStr;
#[cfg(windows)]
use std::sync::Arc;

#[cfg(windows)]
use crate::config::{Mount, native::NativeMount};
use crate::{
    Result,
    config::{Host, MountPlan},
    publisher_oauth::Browser,
};

#[cfg(windows)]
mod implementation;
#[cfg(windows)]
pub(crate) use implementation::{execute, system_shell};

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

    #[cfg(windows)]
    fn mount(self) -> &'static str {
        match self {
            Self::Cmd => "/windows/cmd",
            Self::PowerShell => "/windows/powershell",
        }
    }
}

pub(super) fn capabilities() -> serde_json::Value {
    let available = |shell| {
        #[cfg(windows)]
        {
            implementation::available(shell)
        }
        #[cfg(not(windows))]
        {
            let _ = shell;
            false
        }
    };
    serde_json::json!({
        "cmd": available(Shell::Cmd),
        "powershell": available(Shell::PowerShell),
    })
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
    plan: &mut MountPlan,
    selected: &[Shell],
    target: &str,
    destination: &str,
    host: &Host,
) -> Result<()> {
    if selected.is_empty() {
        return Ok(());
    }
    if target != destination
        || host.lan_token_file.is_some()
        || destination
            .to_ascii_lowercase()
            .trim_end_matches('.')
            .ends_with(".local")
    {
        return Err("Windows shells require the exact selected OAuth publisher account".into());
    }
    #[cfg(windows)]
    {
        // The feature owns a separate synthetic ancestor. A configured native
        // root, ancestor, sibling under /windows, or leaf is never shadowed.
        if plan
            .routes
            .get("/")
            .is_some_and(|m| !matches!(m.unrestricted(), Mount::Directory))
            || plan.routes.keys().any(|p| {
                p.eq_ignore_ascii_case("/windows")
                    || p.to_ascii_lowercase().starts_with("/windows/")
            })
        {
            return Err(
                "Windows shell paths conflict with existing mounts; no mounts changed".into(),
            );
        }
        let mut mounts = Vec::new();
        for &shell in selected {
            let mount = Mount::Native(Arc::new(NativeMount::open_windows_shell(shell)?));
            mounts.push((shell.mount().to_owned(), mount.with_mode(0o100)));
        }
        plan.routes
            .insert("/windows".into(), Mount::Directory.with_mode(0o500));
        plan.routes.extend(mounts);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = plan;
        Err("Windows shell mounts require Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn do_not_synthesize_native_shells_without_explicit_selection() {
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
            ("alias", "alice@relay.example"),
            ("alice@receiver.local", "alice@receiver.local"),
            ("alice@receiver.LOCAL.", "alice@receiver.LOCAL."),
        ] {
            assert!(add(&mut plan, &[Shell::Cmd], target, destination, &host).is_err());
            assert!(plan.routes.is_empty());
        }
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
