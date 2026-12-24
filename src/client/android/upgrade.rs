//! Idempotent configuration and shell migration for the Android installer.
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
    let state = path.parent().ok_or("missing Android state directory")?;
    let shell = state.join("shell");
    let stock_wrapper = known_wrapper(&shell, LEGACY_MANIFEST).unwrap_or(false);
    let disabled = disabled_shell(path).unwrap_or(true);
    let refresh = original.fragments.is_empty() && !disabled;
    updated.contents = main_config(path, &original.contents, defaults, refresh)?;
    for (source, text) in &mut updated.fragments {
        let mut document = text.parse::<DocumentMut>()?;
        migrate(&mut document, source)?;
        *text = document.to_string();
    }
    let missing = !shell.is_symlink() && matches!(shell.try_exists(), Ok(false));
    upgrade_shells(&mut updated, stock_wrapper || missing, disabled)?;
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
    if stock_wrapper
        && !disabled
        && let Err(error) = archive_unused_wrapper(state, &updated)
    {
        eprintln!("ssmcp: retained previous Bash installation: {error}");
    }
    Ok(())
}

fn main_config(path: &Path, original: &str, defaults: &Path, refresh: bool) -> Result<String> {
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
    if stock && refresh {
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
    replace_value(item, Value::from(updated));
    Ok(())
}

fn replace_value(item: &mut Item, mut value: Value) {
    if let Some(previous) = item.as_value() {
        *value.decor_mut() = previous.decor().clone();
    }
    *item = Item::Value(value);
}

const BASH: &str = "/data/local/ssmcp/bin/bash";

struct ShellFallback {
    source: &'static str,
    requires_wrapper_replacement: bool,
}

const SHELL_FALLBACKS: &[ShellFallback] = &[
    ShellFallback {
        source: "/system/bin/sh",
        requires_wrapper_replacement: false,
    },
    ShellFallback {
        source: "/data/adb/ssmcp/shell/bash",
        requires_wrapper_replacement: true,
    },
];

fn match_shell_fallback(
    source: Option<&str>,
    replace_wrapper: bool,
) -> Option<&'static ShellFallback> {
    let source = source?;
    SHELL_FALLBACKS.iter().find(|rule| {
        rule.source == source && (!rule.requires_wrapper_replacement || replace_wrapper)
    })
}

// Resolve aliases across the complete snapshot. Keep the alias in the same
// fragment as the original shell so disabling that fragment disables both.
fn upgrade_shells(snapshot: &mut Snapshot, replace_wrapper: bool, mut claimed: bool) -> Result<()> {
    let mut alias = None;
    let mut documents = Vec::new();
    for text in std::iter::once(&mut snapshot.contents)
        .chain(snapshot.fragments.iter_mut().map(|(_, text)| text))
    {
        let mut document = text.parse::<DocumentMut>()?;
        // Automatic imports can claim paths dynamically.
        claimed |= document.contains_key("imports");
        let mut visit = |mounts: &mut dyn TableLike, common: bool| -> Result<()> {
            for (name, item) in mounts.iter_mut() {
                let path = crate::config::canonical_mount(name.get());
                claimed |= matches!(path, "/" | "/bash") || path.starts_with("/bash/");
                if !matches!(path, "/bash" | "/bin/sh") {
                    continue;
                }
                let source = item.as_str().or_else(|| item.get("source")?.as_str());
                let fallback = match_shell_fallback(source, replace_wrapper);
                let legacy = fallback.is_some();
                if !legacy && source != Some(BASH) {
                    continue;
                }
                let mode = restrict_shell(item)?;
                if legacy && common && path == "/bin/sh" && mode & 0o100 != 0 {
                    alias = Some((documents.len(), mode));
                }
            }
            Ok(())
        };
        if let Some(mounts) = document.get_mut("mounts").and_then(Item::as_table_like_mut) {
            visit(mounts, true)?;
        }
        if let Some(hosts) = document.get_mut("hosts").and_then(Item::as_table_like_mut) {
            for (_, host) in hosts.iter_mut() {
                if let Some(mounts) = host.get_mut("mounts").and_then(Item::as_table_like_mut) {
                    visit(mounts, false)?;
                }
            }
        }
        documents.push((text, document));
    }
    if let Some((index, mode)) = alias
        && !claimed
    {
        documents[index].1["mounts"]
            .as_table_like_mut()
            .expect("checked mount table")
            .insert("/bash", Item::Value(shell_mount(mode)));
    }
    for (text, document) in documents {
        *text = document.to_string();
    }
    Ok(())
}

fn shell_mount(mode: u16) -> Value {
    let mut table = toml_edit::InlineTable::new();
    table.insert("source", Value::from(BASH));
    table.insert("mode", Value::from(format!("{mode:04o}")));
    table.fmt();
    Value::InlineTable(table)
}

// The old system binary lived on a read-only partition. The bundled file
// lives under /data, so never export write access, even for the owner.
fn restrict_shell(item: &mut Item) -> Result<u16> {
    if item.is_str() {
        replace_value(item, shell_mount(0o555));
        return Ok(0o555);
    }
    let options = item.as_table_like_mut().expect("checked mount source");
    let mode = match options.get("mode") {
        None => 0o777,
        Some(value) => match value.as_str() {
            Some(bits)
                if (3..=4).contains(&bits.len())
                    && bits.bytes().all(|b| (b'0'..=b'7').contains(&b)) =>
            {
                u16::from_str_radix(bits, 8)?
            }
            _ => u16::try_from(value.as_integer().ok_or("invalid shell mount mode")?)?,
        },
    };
    if mode > 0o777 {
        return Err("invalid shell mount mode".into());
    }
    let target_source = BASH;
    let source = options.get_mut("source").expect("checked mount source");
    if source.as_str() != Some(target_source) {
        replace_value(source, Value::from(target_source));
    }
    let restricted = mode & 0o555;
    if mode != restricted {
        let value = Value::from(format!("{restricted:04o}"));
        if let Some(previous) = options.get_mut("mode") {
            replace_value(previous, value);
        } else {
            options.insert("mode", Item::Value(value));
        }
    }
    Ok(restricted)
}

// SHA-256 of the manifest from the former standalone Android Bash installer.
// Only that exact tree may be retired. A user-managed shell stays in place.
const LEGACY_MANIFEST: &str = "4505955b37ac9e27f7c87c25531b6aa165efe5fc999f13f89e9f237007a396c8";

fn known_wrapper(shell: &Path, expected_manifest: &str) -> std::io::Result<bool> {
    use ring::digest::{SHA256, digest};
    let checksum = |data: &[u8]| data_encoding::HEXLOWER.encode(digest(&SHA256, data).as_ref());
    let regular = |file: &Path| -> std::io::Result<bool> {
        let meta = file.symlink_metadata()?;
        Ok(meta.is_file() && meta.len() <= 2 * 1024 * 1024)
    };
    let manifest = shell.join("SHA256SUMS");
    let lib = shell.join("lib");
    if !shell.symlink_metadata()?.is_dir()
        || !lib.symlink_metadata()?.is_dir()
        || !regular(&manifest)?
        || fs::read_dir(shell)?.count() != 4
        || fs::read_dir(lib)?.count() != 4
    {
        return Ok(false);
    }
    let sums = fs::read_to_string(manifest)?;
    if checksum(sums.as_bytes()) != expected_manifest {
        return Ok(false);
    }
    for entry in sums.lines() {
        let Some((expected, name)) = entry.split_once("  ") else {
            return Ok(false);
        };
        let file = shell.join(name);
        if !regular(&file)? || checksum(&fs::read(file)?) != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

fn disabled_shell(path: &Path) -> std::io::Result<bool> {
    let fragments = crate::config::sources::directory(path);
    if fragments.try_exists()? {
        for entry in fs::read_dir(fragments)? {
            let file = entry?.path();
            if file.extension().is_some_and(|ext| ext == "disabled") {
                if !file.symlink_metadata()?.is_file() {
                    return Ok(true);
                }
                let text = fs::read_to_string(file)?;
                if text.contains("/bash") || text.contains("shell/") {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn archive_unused_wrapper(state: &Path, snapshot: &Snapshot) -> std::io::Result<()> {
    let references = |text: &str| text.contains("shell/") || text.contains("/ssmcp/shell");
    let archive = state.join(".shell-before-bundled-bash");
    if archive.is_symlink()
        || archive.try_exists()?
        || references(&snapshot.contents)
        || snapshot.fragments.iter().any(|(_, text)| references(text))
    {
        return Ok(());
    }
    // A disabled module or a custom startup script may still need the old tree.
    for name in ["ssmcp.env", "start.sh", "shell.toml"] {
        let path = state.join(name);
        if path.is_symlink()
            || (path.try_exists()? && (!path.is_file() || references(&fs::read_to_string(path)?)))
        {
            return Ok(());
        }
    }
    fs::rename(state.join("shell"), archive)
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
        assert_eq!(document["mounts"]["/bin/sh"]["source"].as_str(), Some(BASH));
        assert!(document["mounts"].get("/bin/!sh").is_none());
        assert_eq!(document["mounts"]["/bash"]["source"].as_str(), Some(BASH));
        assert_eq!(document["mounts"]["/bash"]["mode"].as_str(), Some("0555"));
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
    fn upgrade_switches_a_private_bash_drop_in_without_shadowing_it() {
        let state = scratch();
        let config = state.join("config.toml");
        let fragments = state.join("config.d");
        fs::create_dir(&fragments).unwrap();
        fs::write(
            &config,
            r#"[mounts]
"/bin/sh" = { source = "/system/bin/sh", mode = "0755" } # keep alias
"#,
        )
        .unwrap();
        let drop_in = fragments.join("20-shell.toml");
        fs::write(
            &drop_in,
            r#"[mounts]
"/bash" = { source = "/data/adb/ssmcp/shell/bash", mode = "0500" } # restricted
"#,
        )
        .unwrap();
        let defaults = state.join("unused");
        run(&config, &defaults).unwrap();
        let updated = Snapshot::read(&config).unwrap();
        let main = updated.contents.parse::<DocumentMut>().unwrap();
        let extra = updated.fragments[0].1.parse::<DocumentMut>().unwrap();
        assert!(main["mounts"].get("/bash").is_none());
        assert_eq!(main["mounts"]["/bin/sh"]["source"].as_str(), Some(BASH));
        assert_eq!(main["mounts"]["/bin/sh"]["mode"].as_str(), Some("0555"));
        assert_eq!(extra["mounts"]["/bash"]["source"].as_str(), Some(BASH));
        assert_eq!(extra["mounts"]["/bash"]["mode"].as_str(), Some("0500"));
        assert!(updated.contents.contains("# keep alias"));
        assert!(updated.fragments[0].1.contains("# restricted"));
        run(&config, &defaults).unwrap();
        assert_eq!(Snapshot::read(&config).unwrap(), updated);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn upgrade_does_not_enable_disabled_or_shadow_custom_shells() {
        let state = scratch();
        let config = state.join("config.toml");
        let fragments = state.join("config.d");
        fs::create_dir(&fragments).unwrap();
        let disabled = fragments.join("20-shell.toml.disabled");
        let old = "[mounts]\n\"/bash\" = \"shell/bash\"\n";
        fs::write(&disabled, old).unwrap();
        let stock = "[mounts]\n\"/bin/sh\" = \"/system/bin/sh\"\n";
        fs::write(&config, stock).unwrap();
        run(&config, &state.join("unused")).unwrap();
        assert_eq!(fs::read_to_string(&disabled).unwrap(), old);
        let document = fs::read_to_string(&config)
            .unwrap()
            .parse::<DocumentMut>()
            .unwrap();
        assert!(document["mounts"].get("/bash").is_none());
        fs::remove_file(disabled).unwrap();
        for extra in [
            "[mounts]\n\"/bash/tools\" = \"\"\n",
            "[hosts.\"user@example.org\".mounts]\n\"/bash\" = \"/custom/bash\"\n",
        ] {
            fs::write(&config, stock).unwrap();
            let fragment = fragments.join("30-custom.toml");
            fs::write(&fragment, extra).unwrap();
            run(&config, &state.join("unused")).unwrap();
            assert_eq!(fs::read_to_string(&fragment).unwrap(), extra);
            let document = fs::read_to_string(&config)
                .unwrap()
                .parse::<DocumentMut>()
                .unwrap();
            assert!(document["mounts"].get("/bash").is_none());
            fs::remove_file(fragment).unwrap();
        }
        for disabled in [
            r#"{ source = "/system/bin/sh", mode = 0o000 }"#,
            r#""/custom/shell""#,
        ] {
            fs::write(&config, format!("[mounts]\n\"/bin/sh\" = {disabled}\n")).unwrap();
            run(&config, &state.join("unused")).unwrap();
            let document = fs::read_to_string(&config)
                .unwrap()
                .parse::<DocumentMut>()
                .unwrap();
            assert!(document["mounts"].get("/bash").is_none());
            if disabled.contains("custom") {
                assert_eq!(
                    document["mounts"]["/bin/sh"].as_str(),
                    Some("/custom/shell")
                );
            } else {
                assert_eq!(document["mounts"]["/bin/sh"]["mode"].as_integer(), Some(0));
            }
        }
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn only_known_unused_bash_trees_may_be_archived() {
        use ring::digest::{SHA256, digest};
        let checksum = |data: &[u8]| data_encoding::HEXLOWER.encode(digest(&SHA256, data).as_ref());
        let state = scratch();
        let shell = state.join("shell");
        fs::create_dir_all(shell.join("lib")).unwrap();
        let mut sums = String::new();
        for name in ["bash", "bash.bin", "lib/a", "lib/b", "lib/c", "lib/d"] {
            fs::write(shell.join(name), name).unwrap();
            sums.push_str(&format!("{}  {name}\n", checksum(name.as_bytes())));
        }
        fs::write(shell.join("SHA256SUMS"), &sums).unwrap();
        let hash = checksum(sums.as_bytes());
        assert!(!known_wrapper(&shell, LEGACY_MANIFEST).unwrap());
        assert!(known_wrapper(&shell, &hash).unwrap());
        fs::write(shell.join("local"), "user").unwrap();
        assert!(!known_wrapper(&shell, &hash).unwrap());
        fs::remove_file(shell.join("local")).unwrap();
        fs::write(shell.join("bash"), "modified").unwrap();
        assert!(!known_wrapper(&shell, &hash).unwrap());
        fs::write(shell.join("bash"), "bash").unwrap();
        let config = state.join("config.toml");
        let snapshot = Snapshot::with_main(&config, "[mounts]\n").unwrap();
        fs::write(state.join("start.sh"), "exec ./shell/bash").unwrap();
        archive_unused_wrapper(&state, &snapshot).unwrap();
        assert!(shell.is_dir());
        fs::remove_file(state.join("start.sh")).unwrap();
        archive_unused_wrapper(&state, &snapshot).unwrap();
        assert!(!shell.exists());
        assert!(state.join(".shell-before-bundled-bash/bash").is_file());
        fs::remove_dir_all(state).unwrap();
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
