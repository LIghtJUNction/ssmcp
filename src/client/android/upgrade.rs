//! One-time syntax conversion used only by the Android module installer.
//! The runtime config parser accepts the current filesystem grammar exclusively.

use super::{CONFIG_NOTE, atomic_write, fs, remove_stock_background, without_publisher};
use crate::{
    Result,
    config::{Config, sources::Snapshot},
};
use std::{os::unix::fs::PermissionsExt as _, path::Path};
use toml_edit::{DocumentMut, Item, TableLike, Value};

pub(super) fn run(path: &Path, defaults: &Path) -> Result<()> {
    let original = Snapshot::read(path)?;
    let mut updated = original.clone();
    updated.contents = main_config(path, &original.contents, defaults)?;
    for (source, text) in &mut updated.fragments {
        let mut document = text.parse::<DocumentMut>()?;
        migrate(&mut document, source)?;
        *text = document.to_string();
    }
    // Validate the entire set before changing any file. A conversion error must
    // not leave an installation with only some of its fragments converted.
    Config::parse_snapshot(path, &updated)?;
    if updated != original {
        if Snapshot::read(path)? != original {
            return Err("configuration changed during upgrade; retry installation".into());
        }
        for ((source, text), (_, previous)) in updated.fragments.iter().zip(&original.fragments) {
            if text != previous {
                atomic_write(source, text.as_bytes(), 0o600)?;
            }
        }
        if updated.contents != original.contents {
            atomic_write(path, updated.contents.as_bytes(), 0o600)?;
        }
    }
    #[cfg(target_os = "android")]
    super::ensure_device_name(path)?;
    Ok(())
}

fn main_config(path: &Path, original: &str, defaults: &Path) -> Result<String> {
    let cleaned = original.lines().filter(|line| {
        !line.trim_start().starts_with("# token_env")
            && !line.trim_start().starts_with("# publisher =")
            && !line.starts_with("# For a token issued by your receiver")
            && !line.starts_with("# and uncomment the matching host profile.")
            && *line != "# SSMCP uses OAuth. Run ssmcp login with the configured connection before starting."
    }).collect::<Vec<_>>().join("\n");
    let mut config = cleaned.parse::<DocumentMut>()?;
    without_publisher(&mut config);
    remove_stock_background(original, &mut config);
    let stock = original
        .contains("# SSMCP Android publisher. Edit the receiving account in start.sh.")
        && config.as_table().iter().all(|(key, item)| {
            key == "mounts"
                && item.as_table_like().is_some_and(|mounts| {
                    mounts.iter().all(|(path, value)| {
                        path == "/bin/!sh" && value.as_str() == Some("!/system/bin/sh")
                    })
                })
        });
    if stock {
        let defaults = fs::read_to_string(defaults)?;
        let mut config = defaults.parse::<DocumentMut>()?;
        migrate(&mut config, path)?;
        return Ok(config.to_string());
    }
    migrate(&mut config, path)?;
    let mut updated = config.to_string();
    if !updated.contains(CONFIG_NOTE) {
        updated.insert(0, '\n');
        updated.insert_str(0, CONFIG_NOTE);
    }
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    Ok(updated)
}

fn migrate(config: &mut DocumentMut, source: &Path) -> Result<()> {
    if let Some(resources) = config.get("resources").and_then(Item::as_table_like) {
        for (name, resource) in resources.iter() {
            if let Some(kind) = resource.get("type").and_then(Item::as_str)
                && matches!(kind, "cli" | "skill" | "skills" | "file" | "directory")
            {
                return Err(format!(
                    "{}: resource {name:?} uses removed type {kind:?}; mount its local path with source and mode before upgrading",
                    source.display()
                ).into());
            }
        }
    }
    if let Some(mounts) = config.get_mut("mounts").and_then(Item::as_table_like_mut) {
        mounts_table(mounts, source, "[mounts]")?;
    }
    if let Some(hosts) = config.get_mut("hosts").and_then(Item::as_table_like_mut) {
        for (name, host) in hosts.iter_mut() {
            if let Some(host) = host.as_table_like_mut() {
                host.remove("publisher");
                host.remove("token_env");
                if let Some(mounts) = host.get_mut("mounts").and_then(Item::as_table_like_mut) {
                    mounts_table(mounts, source, &format!("[hosts.{name}.mounts]"))?;
                }
            }
        }
    }
    Ok(())
}

fn old_reference(item: &Item) -> Option<&str> {
    item.as_str()
        .or_else(|| item.as_table_like()?.get("resource")?.as_str())
}

fn mounts_table(mounts: &mut dyn TableLike, source: &Path, section: &str) -> Result<()> {
    let rename_shell = mounts.get("/bin/!sh").and_then(old_reference) == Some("!/system/bin/sh");
    if rename_shell && mounts.contains_key("/bin/sh") {
        return Err(format!(
            "{}: {section} already defines /bin/sh; rename or remove the old /bin/!sh mount before upgrading",
            source.display()
        ).into());
    }
    for (name, item) in mounts.iter_mut() {
        let label = format!("{}: {section} {name}", source.display());
        if item.is_str() {
            reference(item).map_err(|error| format!("{label}: {error}"))?;
        } else if let Some(options) = item.as_table_like_mut() {
            if let Some(read_only) = options.get("read_only") {
                if read_only.as_bool() != Some(false) {
                    return Err(format!(
                        "{label}: read_only must be migrated explicitly; directory mode does not restrict existing child files. Set source and mode for the intended file permissions before upgrading"
                    ).into());
                }
                options.remove("read_only");
            }
            if let Some(mut legacy) = options.remove("resource") {
                if options.contains_key("source") {
                    return Err(format!("{label}: both resource and source are present").into());
                }
                reference(&mut legacy).map_err(|error| format!("{label}: {error}"))?;
                options.insert("source", legacy);
            }
        }
    }
    if rename_shell {
        let shell = mounts.remove("/bin/!sh").expect("checked legacy shell");
        mounts.insert("/bin/sh", shell);
    }
    Ok(())
}

fn reference(item: &mut Item) -> Result<()> {
    let previous = item.as_str().ok_or("source must be a string")?;
    let updated = if previous == "meta" {
        String::new()
    } else if let Some(program) = previous.strip_prefix('!') {
        if program.is_empty() {
            return Err("empty executable path".into());
        }
        if program.contains('/') {
            program.to_owned()
        } else {
            let program = std::env::var_os("PATH")
                .into_iter()
                .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
                .map(|directory| directory.join(program))
                .find(|candidate| {
                    candidate
                        .metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
                })
                .ok_or_else(|| {
                    format!(
                        "cannot find executable {program:?} in PATH; set its absolute source path"
                    )
                })?;
            program
                .canonicalize()?
                .to_str()
                .ok_or("executable path is not UTF-8")?
                .to_owned()
        }
    } else if let Some(path) = previous
        .strip_prefix("file:")
        .or_else(|| previous.strip_prefix("dir:"))
        .or_else(|| previous.strip_prefix("directory:"))
    {
        if path.is_empty() {
            return Err("empty local path".into());
        }
        path.to_owned()
    } else {
        return Ok(());
    };
    let mut value = Value::from(updated);
    if let Some(previous) = item.as_value() {
        *value.decor_mut() = previous.decor().clone();
    }
    *item = Item::Value(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("ssmcp-upgrade-{}", super::super::nonce().unwrap()));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn upgrade_converts_main_and_fragment_sources_without_losing_comments() {
        let directory = scratch();
        let config = directory.join("config.toml");
        let defaults = directory.join("defaults.toml");
        fs::write(&defaults, "[mounts]\n").unwrap();
        fs::write(
            &config,
            r#"# preserve my setup
[mounts]
"/bin/!sh" = "!/system/bin/sh"
"/empty" = "meta" # ordinary empty directory
"/file" = { resource = "file:notes.txt", read_only = false } # keep file
[hosts."alice@one.example"]
token_env = "OLD_TOKEN"
[hosts."alice@one.example".mounts]
"/folder" = "dir:documents"
"#,
        )
        .unwrap();
        let fragments = crate::config::sources::directory(&config);
        fs::create_dir(&fragments).unwrap();
        let fragment = fragments.join("20-extra.toml");
        fs::write(
            &fragment,
            "[mounts]\n\"/skills\" = \"directory:skills\" # ordinary folder\n",
        )
        .unwrap();

        run(&config, &defaults).unwrap();
        let updated = Snapshot::read(&config).unwrap();
        let document = updated.contents.parse::<DocumentMut>().unwrap();
        assert_eq!(
            document["mounts"]["/bin/sh"].as_str(),
            Some("/system/bin/sh")
        );
        assert!(document["mounts"].get("/bin/!sh").is_none());
        assert_eq!(document["mounts"]["/empty"].as_str(), Some(""));
        assert_eq!(
            document["mounts"]["/file"]["source"].as_str(),
            Some("notes.txt")
        );
        assert!(document["mounts"]["/file"].get("read_only").is_none());
        assert!(
            document["hosts"]["alice@one.example"]
                .get("token_env")
                .is_none()
        );
        assert_eq!(
            document["hosts"]["alice@one.example"]["mounts"]["/folder"].as_str(),
            Some("documents")
        );
        assert!(updated.contents.contains("# preserve my setup"));
        assert!(updated.contents.contains("# ordinary empty directory"));
        assert!(updated.contents.contains("# keep file"));
        assert!(
            updated.fragments[0]
                .1
                .contains("\"skills\" # ordinary folder")
        );
        Config::parse_snapshot(&config, &updated).unwrap();
        run(&config, &defaults).unwrap();
        assert_eq!(Snapshot::read(&config).unwrap(), updated);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unsupported_readonly_or_native_resource_keeps_every_source_unchanged() {
        let directory = scratch();
        let config = directory.join("config.toml");
        let defaults = directory.join("defaults.toml");
        fs::write(&defaults, "[mounts]\n").unwrap();
        let fragments = crate::config::sources::directory(&config);
        fs::create_dir(&fragments).unwrap();
        let fragment = fragments.join("20-extra.toml");
        for blocked in [
            "[mounts]\n\"/restricted\" = { resource = \"dir:documents\", read_only = true }\n",
            "[resources.\"/old\"]\ntype = \"file\"\npath = \"notes.txt\"\n",
        ] {
            fs::write(
                &config,
                "[mounts]\n\"/empty\" = \"meta\" # not yet converted\n",
            )
            .unwrap();
            fs::write(&fragment, blocked).unwrap();
            let original = Snapshot::read(&config).unwrap();
            let error = run(&config, &defaults).unwrap_err().to_string();
            assert!(error.contains("20-extra.toml"), "{error}");
            assert_eq!(Snapshot::read(&config).unwrap(), original);
        }
        fs::remove_dir_all(directory).unwrap();
    }
}
