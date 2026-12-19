use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table, value};

use super::{Update, mounts, read, save_checked};
use crate::{
    Result,
    config::{Config, WindowsTerminal, sources::Snapshot},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    revision: String,
    cmd: bool,
    powershell: bool,
    #[serde(default)]
    initialize_fresh: bool,
}

pub(super) fn describe(
    path: &Path,
    main_absent: bool,
    snapshot: &Snapshot,
    config: &Config,
    windows: bool,
    stock_default: bool,
) -> Value {
    let source = config.origins.get(&vec!["windows_terminal".into()]);
    let fresh = windows && stock_default && main_absent && snapshot.fragments.is_empty();
    let effective = if fresh {
        WindowsTerminal {
            cmd: false,
            powershell: true,
        }
    } else if windows {
        config.windows_terminal.unwrap_or_default()
    } else {
        WindowsTerminal::default()
    };
    json!({
        "configured": config.windows_terminal,
        "effective": effective,
        "source_file": source,
        "editable": windows && source.is_none_or(|source| source == path),
        "fresh_default_available": fresh
    })
}

pub(super) fn stock_default(path: &Path) -> bool {
    crate::config::default_path().is_ok_and(|default| default == path)
}

pub(super) fn edit(path: &Path, change: Edit, windows: bool, stock_default: bool) -> Result<()> {
    if !windows {
        return Err("Windows terminal configuration must be edited on Windows".into());
    }
    let original = read(path)?;
    let snapshot = Snapshot::with_main(path, original.as_deref().unwrap_or_default())?;
    if change.revision != mounts::snapshot_revision(original.as_deref(), &snapshot)? {
        return Err("configuration changed on disk; reload before saving".into());
    }
    if change.initialize_fresh
        && (!stock_default
            || original.is_some()
            || !snapshot.fragments.is_empty()
            || change.cmd
            || !change.powershell)
    {
        return Err(
            "Windows terminal defaults require a fresh configuration and only PowerShell enabled"
                .into(),
        );
    }
    let config = Config::parse_snapshot(path, &snapshot)?;
    if config
        .origins
        .get(&vec!["windows_terminal".into()])
        .is_some_and(|source| source != path)
    {
        return Err(
            "Windows terminal settings are declared in a configuration fragment; edit that source"
                .into(),
        );
    }
    let mut doc = snapshot.contents.parse::<DocumentMut>()?;
    if !doc.contains_key("windows_terminal") {
        doc["windows_terminal"] = Item::Table(Table::new());
    }
    let settings = doc["windows_terminal"]
        .as_table_like_mut()
        .ok_or("expected Windows terminal settings table")?;
    settings.insert("cmd", value(change.cmd));
    settings.insert("powershell", value(change.powershell));
    let contents = doc.to_string();
    if contents.len() as u64 > super::MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB".into());
    }
    save_checked(path, Update { original, contents }, |path, original| {
        if change.revision != mounts::source_revision(path, original)? {
            return Err("configuration changed on disk; reload before saving".into());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self {
            let random =
                ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
            let path = std::env::temp_dir().join(format!(
                "ssmcp-terminal-config-{}",
                data_encoding::HEXLOWER.encode(&random.expose())
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn review(path: &Path, windows: bool) -> Value {
        let main = read(path).unwrap();
        let snapshot = Snapshot::with_main(path, main.as_deref().unwrap_or_default()).unwrap();
        let config = Config::parse_snapshot(path, &snapshot).unwrap();
        describe(path, main.is_none(), &snapshot, &config, windows, true)
    }

    fn change(path: &Path, cmd: bool, powershell: bool, initialize_fresh: bool) -> Edit {
        Edit {
            revision: mounts::source_revision(path, read(path).unwrap().as_deref()).unwrap(),
            cmd,
            powershell,
            initialize_fresh,
        }
    }

    #[test]
    fn terminal_policy_fresh_defaults_are_explicit_and_legacy_empty_is_not_fresh() {
        let temp = Temp::new();
        let path = temp.0.join("profile").join("config.toml");
        let initial = review(&path, true);
        assert!(initial["configured"].is_null());
        assert_eq!(
            initial["effective"],
            json!({"cmd":false, "powershell":true})
        );
        assert_eq!(initial["fresh_default_available"], true);
        assert_eq!(
            review(&path, false)["effective"],
            json!({"cmd":false, "powershell":false})
        );
        assert!(!path.parent().unwrap().exists());
        assert!(edit(&path, change(&path, false, true, true), false, true).is_err());
        assert!(!path.exists());
        assert!(edit(&path, change(&path, false, true, true), true, false).is_err());
        assert!(!path.exists());
        edit(&path, change(&path, false, true, true), true, true).unwrap();
        assert_eq!(
            review(&path, true)["effective"],
            json!({"cmd":false, "powershell":true})
        );
        assert_eq!(
            review(&path, false)["effective"],
            json!({"cmd":false, "powershell":false})
        );
        edit(&path, change(&path, false, false, false), true, true).unwrap();
        assert_eq!(
            review(&path, true)["configured"],
            json!({"cmd":false, "powershell":false})
        );
        std::fs::write(&path, "[mounts]\n").unwrap();
        assert_eq!(review(&path, true)["fresh_default_available"], false);
        assert!(edit(&path, change(&path, false, true, true), true, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[mounts]\n");
    }

    #[test]
    fn terminal_policy_rejects_stale_edits_and_reports_fragment_provenance() {
        let temp = Temp::new();
        let path = temp.0.join("config.toml");
        let stale = change(&path, true, false, false);
        let fragments = path.with_extension("d");
        std::fs::create_dir(&fragments).unwrap();
        let fragment = fragments.join("55-terminal.toml");
        let original = "[windows_terminal]\ncmd=true\n";
        std::fs::write(&fragment, original).unwrap();
        let got = review(&path, true);
        assert_eq!(got["configured"], json!({"cmd":true, "powershell":false}));
        assert_eq!(got["source_file"], json!(fragment));
        assert_eq!(got["editable"], false);
        assert_eq!(got["fresh_default_available"], false);
        assert!(
            edit(&path, stale, true, true)
                .unwrap_err()
                .to_string()
                .contains("changed on disk")
        );
        assert!(
            edit(&path, change(&path, true, true, false), true, true)
                .unwrap_err()
                .to_string()
                .contains("fragment")
        );
        assert_eq!(std::fs::read_to_string(&fragment).unwrap(), original);
        assert!(!path.exists());
        let absent = mounts::source_revision(&path, None).unwrap();
        std::fs::write(&path, "").unwrap();
        assert_ne!(absent, mounts::source_revision(&path, Some("")).unwrap());
        assert!(Config::parse(&path, "[windows_terminal]\npowershell='on'").is_err());
        assert!(Config::parse(&path, "[windows_terminal]\nexecutable='ignored'").is_err());
    }
}
