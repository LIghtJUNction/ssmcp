use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use super::{Background, Config, Host, MountConfig, default_host};
use crate::Result;

/// One immutable observation of the selected configuration and its drop-ins.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) contents: String,
    pub(crate) fragments: Vec<(PathBuf, String)>,
}

pub(crate) fn directory(path: &Path) -> PathBuf {
    path.with_extension("d")
}

impl Snapshot {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
                String::new()
            }
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
        };
        Self::with_main(path, &contents)
    }

    pub(crate) fn with_main(path: &Path, contents: &str) -> Result<Self> {
        let directory = directory(path);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !directory.is_symlink() => {
                None
            }
            Err(error) => return Err(format!("{}: {error}", directory.display()).into()),
        };
        let mut paths = Vec::new();
        if let Some(entries) = entries {
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                if name
                    .to_str()
                    .is_some_and(|name| !name.starts_with('.') && name.ends_with(".toml"))
                    && entry.file_type()?.is_file()
                {
                    paths.push(entry.path());
                }
            }
        }
        paths.sort();
        let fragments = paths
            .into_iter()
            .map(|path| {
                fs::read_to_string(&path)
                    .map(|text| (path.clone(), text))
                    .map_err(|error| format!("{}: {error}", path.display()).into())
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            contents: contents.to_owned(),
            fragments,
        })
    }

    pub(crate) fn paths(&self, path: &Path) -> Vec<PathBuf> {
        std::iter::once(path.to_owned())
            .chain(self.fragments.iter().map(|(path, _)| path.clone()))
            .collect()
    }

    pub(crate) fn parse(&self, path: &Path) -> Result<Config> {
        let mut combined: Config = toml::from_str("")?;
        let mut offset = 0usize;
        let mut declared = BTreeMap::new();
        for (source, text) in std::iter::once((path, self.contents.as_str())).chain(
            self.fragments
                .iter()
                .map(|(path, text)| (path.as_path(), text.as_str())),
        ) {
            let mut part: Config =
                toml::from_str(text).map_err(|error| format!("{}: {error}", source.display()))?;
            let fields: toml::Table =
                toml::from_str(text).map_err(|error| format!("{}: {error}", source.display()))?;
            record_fields(&fields, source, &mut declared)?;
            shift_mounts(&mut part.mounts, offset);
            for host in part.hosts.values_mut() {
                shift_mounts(&mut host.mounts, offset);
            }
            for import in &mut part.imports {
                import.shift_order(offset);
            }
            if let Some(value) = part.prefix {
                combined.prefix = Some(value);
            }
            if let Some(value) = part.publisher_name {
                combined.publisher_name = Some(value);
            }
            if fields
                .get("routing")
                .and_then(|value| value.get("prefer_lan"))
                .is_some()
            {
                combined.routing.prefer_lan = part.routing.prefer_lan;
            }
            if let Some(transfer) = fields.get("transfer") {
                if transfer.get("compression").is_some() {
                    combined.transfer.compression = part.transfer.compression;
                }
                if transfer.get("streaming_sha256").is_some() {
                    combined.transfer.streaming_sha256 = part.transfer.streaming_sha256;
                }
            }
            if let Some(background) = part.background {
                let current = combined.background.get_or_insert(Background {
                    target: None,
                    targets: None,
                });
                if background.target.is_some() {
                    current.target = background.target;
                }
                if background.targets.is_some() {
                    current.targets = background.targets;
                }
            }
            if part.windows_terminal.is_some() {
                combined.windows_terminal = part.windows_terminal;
            }
            if let Some(local) = part.local {
                let current = combined.local.get_or_insert_with(super::Local::default);
                if local.listen.is_some() {
                    current.listen = local.listen;
                }
                if local.unix.is_some() {
                    current.unix = local.unix;
                }
                if local.unix_mode.is_some() {
                    current.unix_mode = local.unix_mode;
                }
                if local.token_env.is_some() {
                    current.token_env = local.token_env;
                }
                if local.target.is_some() {
                    current.target = local.target;
                }
            }
            if part.mcpfs.is_some() {
                combined.mcpfs = part.mcpfs;
            }
            combined.resources.append(&mut part.resources);
            combined.mounts.append(&mut part.mounts);
            combined.imports.append(&mut part.imports);
            for (name, host) in part.hosts {
                let explicit_port = fields
                    .get("hosts")
                    .and_then(|v| v.get(&name))
                    .and_then(|v| v.get("server_port"))
                    .is_some();
                merge_host(
                    combined.hosts.entry(name).or_insert_with(default_host),
                    host,
                    explicit_port,
                );
            }
            offset = offset
                .checked_add(text.len())
                .and_then(|n| n.checked_add(1))
                .ok_or("configuration source size overflow")?;
        }
        combined.origins = declared;
        combined.finish().map_err(|error| {
            let paths = self
                .paths(path)
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!("{paths}: {error}").into()
        })
    }
}

fn shift_mounts(mounts: &mut MountConfig, offset: usize) {
    for (name, value) in std::mem::take(mounts) {
        let span = value.span();
        mounts.insert(
            name,
            toml::Spanned::new(
                (span.start + offset)..(span.end + offset),
                value.into_inner(),
            ),
        );
    }
}

fn merge_host(current: &mut Host, mut incoming: Host, explicit_port: bool) {
    macro_rules! take {
        ($($field:ident),+ $(,)?) => {$(
            if incoming.$field.is_some() { current.$field = incoming.$field; }
        )+};
    }
    take!(
        alias,
        token_env,
        lan_token_file,
        consumer_profile,
        prefix,
        publisher_name,
        tunnel_connect,
        ca_file
    );
    if explicit_port {
        current.server_port = incoming.server_port;
    }
    current.mounts.append(&mut incoming.mounts);
}

pub(super) fn record_fields(
    fields: &toml::Table,
    source: &Path,
    declared: &mut BTreeMap<Vec<String>, PathBuf>,
) -> Result<()> {
    let mut keys = Vec::new();
    for (name, value) in fields {
        match name.as_str() {
            "imports" => {}
            "hosts" => {
                if let Some(hosts) = value.as_table() {
                    for (host, value) in hosts {
                        if let Some(fields) = value.as_table() {
                            for (field, value) in fields {
                                if field == "publisher" {
                                    continue; // Existing ignored legacy field.
                                }
                                if field == "mounts" {
                                    if let Some(mounts) = value.as_table() {
                                        for mount in mounts.keys() {
                                            keys.push(vec![
                                                name.clone(),
                                                host.clone(),
                                                field.clone(),
                                                mount.clone(),
                                            ]);
                                        }
                                    }
                                } else {
                                    keys.push(vec![name.clone(), host.clone(), field.clone()]);
                                }
                            }
                        }
                    }
                }
            }
            "mounts" | "resources" | "background" | "transfer" | "routing" => {
                if let Some(table) = value.as_table() {
                    keys.extend(table.keys().map(|key| vec![name.clone(), key.clone()]));
                }
            }
            _ => keys.push(vec![name.clone()]),
        }
    }
    for key in keys {
        if let Some(previous) = declared.insert(key.clone(), source.to_owned()) {
            return Err(format!(
                "duplicate configuration {} in {} and {}; keep each setting in one file",
                key.iter()
                    .map(|key| format!("{key:?}"))
                    .collect::<Vec<_>>()
                    .join("."),
                previous.display(),
                source.display(),
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Mount, environment::Environment};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let random =
                ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
            let path = std::env::temp_dir().join(format!(
                "ssmcp-dropins-{}",
                data_encoding::HEXLOWER.encode(&random.expose())
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> PathBuf {
            self.0.join("config.toml")
        }

        fn fragment(&self, name: &str, text: &str) -> PathBuf {
            let directory = directory(&self.path());
            fs::create_dir_all(&directory).unwrap();
            let path = directory.join(name);
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn transfer_dropins_apply_to_background_alias_and_unlisted_host() {
        use crate::config::Compression;

        let fixture = Fixture::new();
        let main = r#"
[background]
targets = ["dev", "alice@two.example"]
[hosts."alice@one.example"]
alias = "dev"
[transfer]
compression = "off"
"#;
        fixture.fragment("30-transfer.toml", "[transfer]\nstreaming_sha256 = false\n");
        let config = Config::parse_with_dropins(&fixture.path(), main).unwrap();
        for target in config.background_targets() {
            let transfer = config.host(target).unwrap().1.transfer;
            assert_eq!(transfer.compression, Compression::Off);
            assert!(!transfer.streaming_sha256);
        }
        fixture.fragment("31-duplicate.toml", "[transfer]\ncompression = 'auto'\n");
        assert!(
            Config::parse_with_dropins(&fixture.path(), main)
                .err()
                .unwrap()
                .to_string()
                .contains("duplicate configuration")
        );
    }

    #[test]
    fn routing_dropins_override_only_declared_keys_and_reject_duplicates() {
        let fixture = Fixture::new();
        let path = fixture.path();
        fixture.fragment("40-routing.toml", "[routing]\nprefer_lan = false\n");
        let config =
            Config::parse_with_dropins(&path, "[background]\ntargets = ['alice@example.test']\n")
                .unwrap();
        assert!(!config.prefer_lan_route());
        assert!(
            Config::parse_with_dropins(&path, "[routing]\nprefer_lan=true\n")
                .err()
                .unwrap()
                .to_string()
                .contains("duplicate configuration")
        );
        assert!(Config::parse(&path, "[routing]\nprefer_lan = 'true'").is_err());
        assert!(Config::parse(&path, "[routing]\nunsafe_peer = true").is_err());
        fixture.fragment("41-conflict.toml", "[routing]\nprefer_lan=true\n");
        assert!(
            Config::parse_with_dropins(&path, "")
                .err()
                .unwrap()
                .to_string()
                .contains("duplicate configuration")
        );
    }

    #[test]
    fn dropins_merge_host_fields_without_resetting_explicit_port() {
        let fixture = Fixture::new();
        let main = r#"
publisher_name = "desktop"
[background]
target = "dev"
[hosts."alice@example.test"]
alias = "dev"
server_port = 8443
consumer_profile = "personal"
"#;
        fixture.fragment(
            "20-resource.toml",
            r#"
[resources."/module"]
url = "http://127.0.0.1:8300/mcp"
"#,
        );
        fixture.fragment(
            "10-plugin.toml",
            r#"
[hosts."alice@example.test"]
ca_file = "ca.pem"
[hosts."alice@example.test".mounts]
"/plugin" = "resource:/module"
"#,
        );
        let snapshot = Snapshot::with_main(&fixture.path(), main).unwrap();
        let config =
            Config::load_snapshot(&fixture.path(), &snapshot, Environment::default()).unwrap();
        let (destination, host) = config.host("dev").unwrap();
        assert_eq!(destination, "alice@example.test");
        assert_eq!(host.server_port, 8443);
        assert_eq!(
            host.ca_file.as_deref(),
            Some(fixture.0.join("ca.pem").as_path())
        );
        assert_eq!(host.publisher_name.as_deref(), Some("desktop"));
        assert_eq!(host.consumer_profile.as_deref(), Some("personal"));
        let plan = config.mounts_for(destination, host).unwrap();
        assert!(plan.conflicts.is_empty());
        assert!(matches!(
            plan.routes["/plugin"].resolve().unwrap(),
            Mount::Http { .. }
        ));
    }

    #[test]
    fn duplicate_dropin_settings_report_both_sources() {
        let fixture = Fixture::new();
        let fragment = fixture.fragment("10-duplicate.toml", "[mounts]\n\"/data\" = \"\"\n");
        let error = Config::parse_with_dropins(&fixture.path(), "[mounts]\n\"/data\" = \"\"\n")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("duplicate configuration"), "{error}");
        assert!(error.contains(fixture.path().to_str().unwrap()), "{error}");
        assert!(error.contains(fragment.to_str().unwrap()), "{error}");
        fs::write(
            &fragment,
            "[hosts.\"alice@example.test\"]\nserver_port = 443\n",
        )
        .unwrap();
        assert!(
            Config::parse_with_dropins(
                &fixture.path(),
                "[hosts.\"alice@example.test\"]\nserver_port = 8443\n"
            )
            .is_err()
        );
    }

    #[test]
    fn snapshot_tracks_sorted_direct_files_and_rename_delete_add() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let empty = Snapshot::read(&path).unwrap();
        assert!(empty.contents.is_empty() && empty.fragments.is_empty());
        fixture.fragment("20-b.toml", "[mounts]\n\"/b\" = \"\"\n");
        let first = fixture.fragment("10-a.toml", "[mounts]\n\"/a\" = \"\"\n");
        fixture.fragment(".hidden.toml", "invalid");
        fixture.fragment("30-off.toml.disabled", "invalid");
        fs::create_dir(directory(&path).join("nested")).unwrap();
        fs::write(directory(&path).join("nested/40-off.toml"), "invalid").unwrap();
        let snapshot = Snapshot::read(&path).unwrap();
        assert_eq!(snapshot.fragments.len(), 2);
        assert_eq!(snapshot.fragments[0].0, first);
        assert!(Config::parse_snapshot(&path, &snapshot).is_ok());
        fs::rename(&first, directory(&path).join("11-a.toml")).unwrap();
        assert_ne!(snapshot, Snapshot::read(&path).unwrap());
        fs::remove_file(directory(&path).join("11-a.toml")).unwrap();
        assert_ne!(snapshot, Snapshot::read(&path).unwrap());
        assert_eq!(snapshot.fragments[0].1, "[mounts]\n\"/a\" = \"\"\n");
        // A parsed snapshot never picks up a later filesystem mutation.
        fs::write(directory(&path).join("20-b.toml"), "invalid").unwrap();
        assert!(Config::parse_snapshot(&path, &snapshot).is_ok());
        assert!(Config::parse_snapshot(&path, &Snapshot::read(&path).unwrap()).is_err());
    }

    #[test]
    fn missing_main_keeps_fragment_only_snapshot() {
        // The config --system reader uses this same path-independent API.
        // Keep this fixture isolated from the real system configuration.
        let fixture = Fixture::new();
        let path = fixture.path();
        let later = fixture.fragment("20-name.toml", "publisher_name = \"fixture\"\n");
        let earlier = fixture.fragment(
            "10-host.toml",
            "[hosts.\"alice@example.test\"]\nalias = \"dev\"\n",
        );
        let snapshot = Snapshot::read(&path).unwrap();
        assert!(snapshot.contents.is_empty());
        assert_eq!(snapshot.paths(&path), vec![path.clone(), earlier, later]);
        let config = Config::parse_snapshot(&path, &snapshot).unwrap();
        let (destination, host) = config.host("dev").unwrap();
        assert_eq!(destination, "alice@example.test");
        assert_eq!(host.publisher_name.as_deref(), Some("fixture"));
        assert!(!path.exists());
    }

    #[test]
    fn custom_config_uses_its_own_directory_and_main_relative_paths() {
        let fixture = Fixture::new();
        fixture.fragment("10-ignored.toml", "invalid");
        let path = fixture.0.join("work.toml");
        fs::create_dir(fixture.0.join("work.d")).unwrap();
        fs::create_dir(fixture.0.join("files")).unwrap();
        fs::write(
            fixture.0.join("work.d/10-module.toml"),
            "[mounts]\n\"/files\" = \"files\"\n",
        )
        .unwrap();
        let snapshot = Snapshot::with_main(&path, "").unwrap();
        let config = Config::load_snapshot(&path, &snapshot, Environment::default()).unwrap();
        let (destination, host) = config.host("alice@example.test").unwrap();
        let plan = config.mounts_for(destination, host).unwrap();
        assert!(plan.conflicts.is_empty());
        assert!(matches!(
            plan.routes["/files"].resolve().unwrap(),
            Mount::Native(_)
        ));
    }

    #[test]
    fn source_order_keeps_earlier_automatic_mounts() {
        let fixture = Fixture::new();
        fs::write(
            fixture.0.join("mcp.json"),
            r#"{"mcpServers":{"echo":{"url":"http://127.0.0.1:8300/import"}}}"#,
        )
        .unwrap();
        let main = "[[imports]]\npath = \"mcp.json\"\nprefix = \"/plugins\"\nmount = true\n";
        fixture.fragment("10-tools.toml", "[mounts]\n\"/plugins/echo\" = \"\"\n");
        let snapshot = Snapshot::with_main(&fixture.path(), main).unwrap();
        let config =
            Config::load_snapshot(&fixture.path(), &snapshot, Environment::default()).unwrap();
        let (destination, host) = config.host("alice@example.test").unwrap();
        let plan = config.mounts_for(destination, host).unwrap();
        assert!(matches!(
            plan.routes["/plugins/echo"].resolve().unwrap(),
            Mount::Http { .. }
        ));
        assert_eq!(plan.conflicts.len(), 1);
        // Reversing the files changes the existing first-declaration-wins mount order.
        let reverse = Snapshot {
            contents: snapshot.fragments[0].1.clone(),
            fragments: vec![(fixture.0.join("later.toml"), main.into())],
        };
        let config =
            Config::load_snapshot(&fixture.path(), &reverse, Environment::default()).unwrap();
        let (destination, host) = config.host("alice@example.test").unwrap();
        assert!(matches!(
            config.mounts_for(destination, host).unwrap().routes["/plugins/echo"],
            Mount::Directory
        ));
    }

    #[test]
    fn prefix_field_normalizes_and_sets_publisher_name() {
        let fixture = Fixture::new();
        let cfg = Config::parse_with_dropins(
            &fixture.0.join("config.toml"),
            "prefix = \"/phk110\"\n[background]\ntarget = \"a@b.example\"\n",
        )
        .unwrap();
        assert_eq!(cfg.default_host.publisher_name.as_deref(), Some("phk110"));

        let cfg2 = Config::parse_with_dropins(
            &fixture.0.join("config.toml"),
            "prefix = \"studio-1\"\n[background]\ntarget = \"a@b.example\"\n",
        )
        .unwrap();
        assert_eq!(
            cfg2.default_host.publisher_name.as_deref(),
            Some("studio-1")
        );

        let cfg3 = Config::parse_with_dropins(
            &fixture.0.join("config.toml"),
            "prefix = \"${HOSTNAME}\"\n[background]\ntarget = \"a@b.example\"\n",
        )
        .unwrap();
        assert_eq!(
            cfg3.default_host.publisher_name.as_deref(),
            Some(crate::config::HOSTNAME_PUBLISHER)
        );

        assert!(
            Config::parse_with_dropins(&fixture.0.join("config.toml"), "prefix = \"/a/b\"\n",)
                .is_err()
        );
    }
}
