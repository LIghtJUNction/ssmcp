//! Stage guided setup in memory. Login and human review never hold the editor lock.
use super::{MAX_CONFIG_BYTES, Update, read, save_checked};
use crate::{
    Result,
    config::{Config, Mount, MountPlan, canonical_mount, commands, local_path, sources::Snapshot},
};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, InlineTable, Item, value};

pub(crate) struct Draft {
    pub(crate) path: PathBuf,
    pub(crate) config: Config,
    original: Option<String>,
    before: Snapshot,
    doc: DocumentMut,
    changed: bool,
}

impl Draft {
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let original = read(&path)?;
        let before = Snapshot::with_main(&path, original.as_deref().unwrap_or_default())?;
        let config = Config::load_file_snapshot(&path, &before)?;
        let doc = before.contents.parse()?;
        Ok(Self {
            path,
            config,
            original,
            before,
            doc,
            changed: false,
        })
    }

    pub(crate) fn targets(&self) -> Vec<&str> {
        let mut targets = self.config.background_targets();
        for dest in self.config.hosts.keys() {
            if !targets
                .iter()
                .any(|t| self.config.host(t).is_ok_and(|(d, _)| d == dest))
            {
                targets.push(dest);
            }
        }
        targets
    }

    pub(crate) fn default_target(&self) -> Option<&str> {
        self.config.background_target().or_else(|| {
            let targets = self.targets();
            (targets.len() == 1).then(|| targets[0])
        })
    }

    fn add(&mut self, key: &[&str], entry: Item) -> Result<()> {
        let key: Vec<_> = key.iter().map(|s| s.to_string()).collect();
        if self.config.origins.contains_key(&key) {
            return Err("setting already exists; edit its source explicitly".into());
        }
        commands::edit_table(self.doc.as_table_mut(), &key, Some(entry))?;
        self.changed = true;
        Ok(())
    }

    pub(crate) fn relay(&mut self, dest: &str, port: Option<u16>, device: &str) -> Result<()> {
        let (_, host) = self.config.host(dest)?;
        let has_name = host.publisher_name.is_some();
        if let Some(port) = port
            && port != host.server_port
        {
            if self.config.hosts.contains_key(dest)
                || self.config.background_targets().contains(&dest)
            {
                return Err(
                    "port differs from the configured relay; review server_port first".into(),
                );
            }
            self.add(&["hosts", dest, "server_port"], value(i64::from(port)))?;
        }
        if !has_name {
            let prefix_value =
                if device == crate::config::HOSTNAME_PUBLISHER || device.starts_with('/') {
                    device.to_owned()
                } else {
                    format!("/{device}")
                };
            self.add(&["hosts", dest, "prefix"], value(prefix_value))?;
        }
        if self.config.background_targets().is_empty() {
            self.add(&["background", "target"], value(dest))?;
        } else if !self.config.hosts.contains_key(dest)
            && !self.config.background_targets().contains(&dest)
            && has_name
            && port.unwrap_or(443) == 443
        {
            // Remember an extra entry point without expanding an existing service's targets.
            self.add(&["hosts", dest, "server_port"], value(443))?;
        }
        Ok(())
    }

    /// A matching mount must be effective, executable and backed by the chosen file.
    /// Never upgrade a read-only entry or take over another source's path.
    pub(crate) fn existing_shell(
        &self,
        dest: &str,
        plan: &MountPlan,
        source: &Path,
    ) -> Result<Option<String>> {
        let (_, host) = self.config.host(dest)?;
        let source = source.canonicalize()?;
        for (key, spec) in self.config.mounts.iter().chain(&host.mounts) {
            let path = canonical_mount(key);
            let Some(route) = plan.routes.get(path) else {
                continue;
            };
            let Mount::Native(native) = route.unrestricted() else {
                continue;
            };
            if spec.get_ref().temporary().is_none()
                && !native.is_directory()
                && native.info("")?.mode() & route.mode() & 0o100 != 0
                && local_path(&self.config.base, spec.get_ref().resource())?
                    .canonicalize()
                    .is_ok_and(|p| p == source)
            {
                return Ok(Some(path.to_string()));
            }
        }
        Ok(None)
    }

    pub(crate) fn mount_shell(&mut self, dest: &str, path: &str, source: &str) -> Result<()> {
        let (_, host) = self.config.host(dest)?;
        let plan = self.config.mounts_for(dest, host)?;
        if plan.routes.contains_key(path)
            || matches!(
                plan.routes.get("/").map(Mount::unrestricted),
                Some(Mount::Native(_))
            )
            || self
                .config
                .mounts
                .keys()
                .chain(host.mounts.keys())
                .any(|k| canonical_mount(k) == path)
        {
            return Err(format!("mount {path} is occupied; choose a different path").into());
        }
        let mut spec = InlineTable::new();
        spec.insert("source", source.into());
        spec.insert("mode", "0100".into());
        self.add(&["hosts", dest, "mounts", path], value(spec))
    }

    pub(crate) fn allow_terminal(&mut self, shell: &str) -> Result<()> {
        let policy = self.config.windows_terminal.unwrap_or_default();
        let enabled = match shell {
            "cmd" => policy.cmd,
            "powershell" => policy.powershell,
            _ => return Err("unknown Windows terminal".into()),
        };
        if !enabled {
            if self
                .config
                .origins
                .get(&vec!["windows_terminal".into()])
                .is_some_and(|s| s != &self.path)
            {
                return Err(
                    "Windows terminal policy is in a fragment; edit that file first".into(),
                );
            }
            self.add(&["windows_terminal", shell], value(true))?;
        }
        Ok(())
    }

    pub(crate) fn candidate(&self) -> Result<(Snapshot, Config)> {
        let mut candidate = self.before.clone();
        if self.changed {
            candidate.contents = self.doc.to_string();
        }
        if candidate.contents.len() as u64 > MAX_CONFIG_BYTES {
            return Err("configuration exceeds 1 MiB".into());
        }
        let config = Config::load_file_snapshot(&self.path, &candidate)?;
        Ok((candidate, config))
    }

    pub(crate) fn changed(&self) -> bool {
        self.changed
    }

    pub(crate) fn commit(self, candidate: &Snapshot) -> Result<()> {
        let check = |path: &Path, original: Option<&str>| -> Result<()> {
            if Snapshot::with_main(path, original.unwrap_or_default())? != self.before {
                return Err("configuration changed during setup; run setup again".into());
            }
            Ok(())
        };
        if !self.changed {
            return check(&self.path, read(&self.path)?.as_deref());
        }
        save_checked(
            &self.path,
            Update {
                original: self.original,
                contents: candidate.contents.clone(),
            },
            check,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::native::tests::Scratch;
    use std::fs;

    #[test]
    fn initial_setup_and_repeat_are_idempotent() {
        let s = Scratch::new();
        let path = s.0.join("config.toml");
        let mut draft = Draft::open(path.clone()).unwrap();
        draft
            .relay("alice@relay.test", Some(8443), "laptop")
            .unwrap();
        let (candidate, cfg) = draft.candidate().unwrap();
        assert!(!path.exists());
        assert_eq!(cfg.background_target(), Some("alice@relay.test"));
        assert_eq!(cfg.host("alice@relay.test").unwrap().1.server_port, 8443);
        draft.commit(&candidate).unwrap();
        let mut draft = Draft::open(path.clone()).unwrap();
        assert_eq!(draft.default_target(), Some("alice@relay.test"));
        draft
            .relay("alice@relay.test", Some(8443), "other")
            .unwrap();
        assert!(!draft.changed());
        let (repeat, cfg) = draft.candidate().unwrap();
        assert_eq!(repeat, candidate);
        assert_eq!(
            cfg.host("alice@relay.test")
                .unwrap()
                .1
                .publisher_name
                .as_deref(),
            Some("laptop")
        );
        draft.commit(&repeat).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), candidate.contents);
    }

    #[test]
    fn aliases_fragments_and_existing_background_are_preserved() {
        let s = Scratch::new();
        let path = s.0.join("config.toml");
        let dir = path.with_extension("d");
        fs::create_dir(&dir).unwrap();
        let fragment = dir.join("relay.toml");
        let source = "[hosts.\"alice@relay.test\"]\nalias='work'\nserver_port=8443\n[background]\ntarget='work'\n";
        fs::write(&fragment, source).unwrap();
        fs::write(&path, "# keep me\npublisher_name = 'studio'\n").unwrap();
        let mut draft = Draft::open(path.clone()).unwrap();
        assert_eq!(draft.targets(), vec!["work"]);
        assert!(
            draft
                .relay("alice@relay.test", Some(443), "studio")
                .is_err()
        );
        draft.relay("bob@two.test", None, "studio").unwrap();
        let (snapshot, config) = draft.candidate().unwrap();
        assert_eq!(config.background_targets(), vec!["work"]);
        assert_eq!(config.host("work").unwrap().1.server_port, 8443);
        draft.commit(&snapshot).unwrap();
        assert_eq!(fs::read_to_string(&fragment).unwrap(), source);
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("# keep me\n")
        );
        let draft = Draft::open(path).unwrap();
        assert_eq!(draft.targets(), vec!["work", "bob@two.test"]);
    }

    #[test]
    fn concurrent_edit_rejects_every_pending_change() {
        for change_main in [false, true] {
            let s = Scratch::new();
            let path = s.0.join("config.toml");
            let mut draft = Draft::open(path.clone()).unwrap();
            draft.relay("user@one.test", None, "device").unwrap();
            let (snapshot, _) = draft.candidate().unwrap();
            let other = if change_main {
                path.clone()
            } else {
                let dir = path.with_extension("d");
                fs::create_dir(&dir).unwrap();
                dir.join("new.toml")
            };
            fs::write(&other, "# concurrent edit\n").unwrap();
            assert!(draft.commit(&snapshot).is_err());
            assert_eq!(path.exists(), change_main);
            assert_eq!(fs::read_to_string(other).unwrap(), "# concurrent edit\n");
        }
    }

    #[test]
    fn terminal_policy_is_additive_and_fragment_owned_settings_are_protected() {
        let s = Scratch::new();
        let path = s.0.join("config.toml");
        fs::write(&path, "[windows_terminal]\ncmd=true\npowershell=false\n").unwrap();
        let mut draft = Draft::open(path.clone()).unwrap();
        draft.allow_terminal("powershell").unwrap();
        let (snapshot, cfg) = draft.candidate().unwrap();
        let policy = cfg.windows_terminal.unwrap();
        assert!(policy.cmd && policy.powershell);
        draft.commit(&snapshot).unwrap();
        let mut draft = Draft::open(path.clone()).unwrap();
        draft.allow_terminal("powershell").unwrap();
        assert!(!draft.changed());
        fs::create_dir(path.with_extension("d")).unwrap();
        fs::rename(&path, path.with_extension("d").join("policy.toml")).unwrap();
        let mut draft = Draft::open(path.clone()).unwrap();
        draft.allow_terminal("cmd").unwrap();
        assert!(!draft.changed());
        fs::write(
            path.with_extension("d").join("policy.toml"),
            "[windows_terminal]\ncmd=false\n",
        )
        .unwrap();
        assert!(Draft::open(path).unwrap().allow_terminal("cmd").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shell_is_scoped_execute_only_and_never_replaces_a_mount() {
        let s = Scratch::new();
        let path = s.0.join("config.toml");
        fs::write(&path, "[mounts]\n'/taken' = ''\n").unwrap();
        let dest = "user@one.test";
        let mut draft = Draft::open(path.clone()).unwrap();
        draft.relay(dest, None, "device").unwrap();
        assert!(draft.mount_shell(dest, "/taken", "/bin/sh").is_err());
        draft.mount_shell(dest, "/shell", "/bin/sh").unwrap();
        let (snapshot, config) = draft.candidate().unwrap();
        let plan = config.local_mounts(Some(dest)).unwrap();
        assert_eq!(plan.routes["/shell"].mode(), 0o100);
        assert!(
            !config
                .local_mounts(Some("user@two.test"))
                .unwrap()
                .routes
                .contains_key("/shell")
        );
        draft.commit(&snapshot).unwrap();
        let draft = Draft::open(path).unwrap();
        assert_eq!(
            draft
                .existing_shell(dest, &plan, Path::new("/bin/sh"))
                .unwrap()
                .as_deref(),
            Some("/shell")
        );
    }
}
