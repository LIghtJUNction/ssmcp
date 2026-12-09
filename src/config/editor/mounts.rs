use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use data_encoding::BASE64URL_NOPAD;
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, value};

use crate::Result;
use crate::config::{
    Config, MountConfig, canonical_mount, discover_skills, imports, local_path, native_reference,
    resource_path, skill_collection, skill_mount, valid_destination, valid_mount,
};

use super::{MAX_CONFIG_BYTES, Update, read, save};

#[derive(Clone, Serialize)]
struct Source {
    path: String,
    kind: &'static str,
    source: String,
    registered: bool,
}

#[derive(Serialize)]
struct Mount {
    path: String,
    key: String,
    source: String,
    kind: &'static str,
    editable: bool,
    order: usize,
    read_only: bool,
    source_file: Option<String>,
}

fn revision(contents: Option<&str>) -> String {
    contents.map_or_else(String::new, |text| {
        BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, text.as_bytes()).as_ref())
    })
}

fn describe(path: String, declaration: &Value) -> Source {
    let (kind, source) = match declaration["type"].as_str() {
        Some("cli") => ("cli", declaration["command"].as_str()),
        Some("skill") => ("skill", declaration["path"].as_str()),
        Some("skills") => ("skills", declaration["path"].as_str()),
        Some("file") => ("file", declaration["path"].as_str()),
        Some("directory") => ("directory", declaration["path"].as_str()),
        _ => match declaration["httpUrl"]
            .as_str()
            .or(declaration["url"].as_str())
        {
            Some(url) => ("http", Some(url)),
            None => ("stdio", declaration["command"].as_str()),
        },
    };
    Source {
        path,
        kind,
        source: source.unwrap_or_default().to_owned(),
        registered: true,
    }
}

fn mount_rows(
    base: &Path,
    mounts: &MountConfig,
    resources: &BTreeMap<String, Source>,
) -> Vec<Mount> {
    let mut rows = Vec::new();
    for (key, entry) in mounts {
        let path = canonical_mount(key);
        let source = entry.get_ref().resource();
        let order = entry.span().start;
        let named = source
            .strip_prefix("resource:")
            .and_then(|name| resources.get(name));
        let kind = match (named, source.starts_with("resource:")) {
            _ if source.starts_with("file:") => "file",
            _ if source.starts_with("dir:") || source.starts_with("directory:") => "directory",
            (Some(resource), _) => resource.kind,
            (None, true) => "resource",
            _ if skill_collection(path) => "skills",
            _ if skill_mount(path) => "skill",
            _ if source.starts_with('!') => "cli",
            _ if source == "meta" => "folder",
            _ => resources
                .get(resource_path(source))
                .map_or("resource", |resource| resource.kind),
        };
        if kind == "skills" {
            let location = named.map_or(source, |item| item.source.as_str());
            if let Ok(skills) = local_path(base, location).and_then(|dir| discover_skills(&dir)) {
                rows.extend(skills.into_iter().map(|(name, directory)| Mount {
                    path: format!("{path}/{name}"),
                    key: key.clone(),
                    source: directory.to_string_lossy().into_owned(),
                    kind: "skill",
                    editable: false,
                    order,
                    read_only: entry.get_ref().read_only(),
                    source_file: None,
                }));
            }
        }
        rows.push(Mount {
            path: path.into(),
            key: key.clone(),
            source: source.to_owned(),
            kind,
            editable: true,
            order,
            read_only: entry.get_ref().read_only(),
            source_file: None,
        });
    }
    rows
}

fn source_revision(path: &Path, contents: Option<&str>) -> Result<String> {
    let snapshot = crate::config::sources::Snapshot::with_main(path, contents.unwrap_or_default())?;
    snapshot_revision(contents, &snapshot)
}

fn snapshot_revision(
    contents: Option<&str>,
    snapshot: &crate::config::sources::Snapshot,
) -> Result<String> {
    if snapshot.fragments.is_empty() {
        return Ok(revision(contents));
    }
    let bytes = serde_json::to_vec(snapshot)?;
    Ok(BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, &bytes).as_ref()))
}

fn source_rows(
    base: &Path,
    mounts: &MountConfig,
    resources: &BTreeMap<String, Source>,
    config: &Config,
    path: &Path,
    host: Option<&str>,
) -> Vec<Mount> {
    let mut rows = mount_rows(base, mounts, resources);
    for row in &mut rows {
        let key = match host {
            Some(host) => vec![
                "hosts".into(),
                host.into(),
                "mounts".into(),
                row.key.clone(),
            ],
            None => vec!["mounts".into(), row.key.clone()],
        };
        if let Some(source) = config.origins.get(&key) {
            row.source_file = Some(source.display().to_string());
            row.editable &= source == path;
        }
    }
    rows
}

pub(super) fn inspect(path: &Path) -> Result<Value> {
    let contents = read(path)?;
    let sources =
        crate::config::sources::Snapshot::with_main(path, contents.as_deref().unwrap_or_default())?;
    let config = Config::parse_snapshot(path, &sources)?;
    let base = path.parent().unwrap_or_else(|| Path::new(""));
    let mut resources = BTreeMap::new();
    let mut automatic = Vec::new();
    let mut unavailable = 0;
    for import in &config.imports {
        match imports::load(base, std::slice::from_ref(import), &config.environment) {
            Ok(catalog) => {
                for (name, resource) in catalog {
                    let description = describe(name.clone(), resource.declaration());
                    if let Some(order) = import.mount_order() {
                        automatic.push(Mount {
                            path: name.clone(),
                            key: name.clone(),
                            source: format!("resource:{name}"),
                            kind: description.kind,
                            editable: false,
                            order,
                            read_only: false,
                            source_file: None,
                        });
                    }
                    resources.insert(name, description);
                }
            }
            Err(_) => unavailable += 1,
        }
    }
    for (name, resource) in &config.resources {
        resources.insert(name.clone(), describe(name.clone(), resource));
    }
    let background = config
        .background_targets()
        .into_iter()
        .map(|target| config.host(target).map(|(name, _)| name))
        .collect::<Result<Vec<_>>>()?;
    let primary = background.first().copied();
    let mut targets: BTreeSet<&str> = config.hosts.keys().map(String::as_str).collect();
    targets.extend(background);
    let mut hosts = Vec::new();
    for target in targets {
        let (_, host) = config.host(target)?;
        let (_, hostname) = target.split_once('@').expect("validated destination");
        hosts.push(json!({
            "target": target,
            "alias": host.alias,
            "address": format!("{hostname}:{}", host.server_port),
            "mounts": source_rows(base, &host.mounts, &resources, &config, path, Some(target)),
        }));
    }
    let mut shared = source_rows(base, &config.mounts, &resources, &config, path, None);
    shared.extend(automatic);
    let mut local: Vec<_> = resources.into_values().collect();
    let reusable =
        std::iter::once(&config.mounts).chain(config.hosts.values().map(|host| &host.mounts));
    let mut available: BTreeSet<_> = local.iter().map(|item| item.path.clone()).collect();
    for mounts in reusable {
        for (key, entry) in mounts {
            let path = canonical_mount(key);
            let source = entry.get_ref().resource();
            if source.starts_with("resource:") {
                continue;
            }
            let (kind, source) = if let Some((directory, target)) = native_reference(source) {
                (if directory { "directory" } else { "file" }, target)
            } else if skill_collection(path) {
                ("skills", source)
            } else if skill_mount(path) {
                ("skill", source)
            } else if let Some(program) = source.strip_prefix('!') {
                ("cli", program)
            } else {
                continue;
            };
            let local_path = format!("/local/{kind}{path}");
            if available.insert(local_path.clone()) {
                local.push(Source {
                    path: local_path,
                    kind,
                    source: source.into(),
                    registered: false,
                });
            }
        }
    }
    Ok(json!({
        "revision": snapshot_revision(contents.as_deref(), &sources)?,
        "sources": sources.paths(path),
        "primary": primary,
        "hosts": hosts,
        "shared": shared,
        "resources": local,
        "unavailable": unavailable,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Resource,
    Http,
    Stdio,
    Cli,
    Skill,
    Skills,
    Folder,
    File,
    Directory,
}

#[derive(Deserialize)]
pub(super) struct Edit {
    revision: String,
    host: Option<String>,
    previous: Option<String>,
    path: Option<String>,
    kind: Option<Kind>,
    source: Option<String>,
    read_only: Option<bool>,
    #[serde(default)]
    args: Vec<String>,
}

fn table<'a>(parent: &'a mut dyn TableLike, name: &str) -> Result<&'a mut dyn TableLike> {
    parent
        .entry(name)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| format!("{name:?} must be a TOML table").into())
}

pub(super) fn edit(path: &Path, change: Edit) -> Result<()> {
    let original = read(path)?;
    if change.revision != source_revision(path, original.as_deref())? {
        return Err("configuration changed on disk; reload before saving".into());
    }
    let mut document = original
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()?;
    let mut reference = None;
    if let Some(target) = change.path.as_deref() {
        if canonical_mount(target) != target || !valid_mount(target) {
            return Err("invalid destination path; use an absolute mount path".into());
        }
        let kind = change.kind.ok_or("missing mount kind")?;
        let source = change.source.as_deref().unwrap_or_default().trim();
        if !matches!(kind, Kind::Folder) && (source.is_empty() || source.contains('\0')) {
            return Err("missing local source".into());
        }
        if !matches!(kind, Kind::Resource | Kind::File | Kind::Directory)
            && (skill_collection(target) != matches!(kind, Kind::Skills)
                || (skill_mount(target) && !skill_collection(target))
                    != matches!(kind, Kind::Skill))
        {
            return Err("skill paths must start with $ for a skill or $$ for a collection".into());
        }
        reference = Some(match kind {
            Kind::Resource => {
                if !valid_mount(source) {
                    return Err("select a local MCP resource".into());
                }
                format!("resource:{source}")
            }
            Kind::Cli => format!("!{source}"),
            Kind::File => format!("file:{source}"),
            Kind::Directory => format!("dir:{source}"),
            Kind::Skill | Kind::Skills => source.to_owned(),
            Kind::Folder => "meta".into(),
            Kind::Http | Kind::Stdio => {
                let name = format!("/local{target}/mcp");
                insert_resource(&mut document, path, &name, kind, source, change.args)?;
                format!("resource:{name}")
            }
        });
    }

    let parent = match change.host.as_deref() {
        Some(host) if valid_destination(host) => {
            let hosts = table(document.as_table_mut(), "hosts")?;
            table(hosts, host)?
        }
        Some(_) => return Err("expected a configured host or user@host".into()),
        None => document.as_table_mut(),
    };
    let mounts = table(parent, "mounts")?;
    if let Some(target) = change.path.as_deref()
        && mounts.iter().any(|(existing, _)| {
            canonical_mount(existing) == target && Some(existing) != change.previous.as_deref()
        })
    {
        return Err(format!("mount {target} already exists").into());
    }
    let read_only = change.read_only.unwrap_or_else(|| {
        change
            .previous
            .as_deref()
            .and_then(|previous| mounts.get(previous))
            .and_then(Item::as_table_like)
            .and_then(|previous| previous.get("read_only"))
            .and_then(Item::as_bool)
            .unwrap_or(false)
    });
    match (change.previous.as_deref(), change.path, reference) {
        (Some(previous), Some(target), Some(new)) if previous == target => {
            *mounts.get_mut(previous).ok_or("mount no longer exists")? =
                mount_value(new, read_only);
        }
        (previous, target, reference) => {
            if let Some(previous) = previous {
                mounts.remove(previous).ok_or("mount no longer exists")?;
            }
            if let Some((target, reference)) = target.zip(reference) {
                mounts.insert(&target, mount_value(reference, read_only));
            }
        }
    }
    write_document(path, original, document)
}

fn mount_value(reference: String, read_only: bool) -> Item {
    if !read_only {
        return value(reference);
    }
    let mut options = InlineTable::new();
    options.insert("resource", reference.into());
    options.insert("read_only", true.into());
    value(options)
}

#[derive(Deserialize)]
pub(super) struct NewResource {
    revision: String,
    path: String,
    kind: Kind,
    source: String,
    #[serde(default)]
    args: Vec<String>,
}

pub(super) fn add_resource(path: &Path, new: NewResource) -> Result<()> {
    if new.path == "/" || canonical_mount(&new.path) != new.path || !valid_mount(&new.path) {
        return Err("invalid local resource path".into());
    }
    let original = read(path)?;
    if new.revision != source_revision(path, original.as_deref())? {
        return Err("configuration changed on disk; reload before saving".into());
    }
    let mut document = original
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()?;
    let snapshot = inspect(path)?;
    if snapshot["resources"].as_array().is_some_and(|entries| {
        entries
            .iter()
            .any(|entry| entry["path"].as_str() == Some(new.path.as_str()))
    }) {
        return Err(format!("local resource {} already exists", new.path).into());
    }
    insert_resource(
        &mut document,
        path,
        &new.path,
        new.kind,
        new.source.trim(),
        new.args,
    )?;
    write_document(path, original, document)
}

fn insert_resource(
    document: &mut DocumentMut,
    path: &Path,
    name: &str,
    kind: Kind,
    source: &str,
    args: Vec<String>,
) -> Result<()> {
    if source.is_empty() || source.contains('\0') {
        return Err("missing local source".into());
    }
    let resources = table(document.as_table_mut(), "resources")?;
    if resources.contains_key(name) {
        return Err(format!("local resource {name} already exists").into());
    }
    let mut record = Table::new();
    match kind {
        Kind::Http => {
            let declaration = json!({"url": source});
            let base = path.parent().unwrap_or_else(|| Path::new(""));
            imports::read_mount(
                &declaration,
                base,
                &crate::config::environment::Environment::load(base)?,
            )?;
            record.insert("url", value(source));
        }
        Kind::Stdio => {
            record.insert("command", value(source));
            if !args.is_empty() {
                let list: Array = args.into_iter().collect();
                record.insert("args", value(list));
            }
        }
        Kind::Cli => {
            record.insert("type", value("cli"));
            record.insert("command", value(source));
        }
        Kind::Skill | Kind::Skills => {
            record.insert(
                "type",
                value(if matches!(kind, Kind::Skill) {
                    "skill"
                } else {
                    "skills"
                }),
            );
            record.insert("path", value(source));
        }
        Kind::File | Kind::Directory => {
            record.insert(
                "type",
                value(if matches!(kind, Kind::File) {
                    "file"
                } else {
                    "directory"
                }),
            );
            record.insert("path", value(source));
        }
        Kind::Resource | Kind::Folder => return Err("choose a local resource type".into()),
    }
    resources.insert(name, Item::Table(record));
    Ok(())
}

fn write_document(path: &Path, original: Option<String>, document: DocumentMut) -> Result<()> {
    let contents = document.to_string();
    if contents.len() as u64 > MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB".into());
    }
    Config::parse_with_dropins(path, &contents)?;
    save(path, Update { original, contents })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect_contents(contents: &str) -> Value {
        let random = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ssmcp-editor-background-{}",
            data_encoding::HEXLOWER.encode(&random.expose())
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        std::fs::write(&path, contents).unwrap();
        let result = inspect(&path);
        std::fs::remove_dir_all(directory).unwrap();
        result.unwrap()
    }

    #[test]
    fn tree_includes_background_targets_without_host_tables() {
        let snapshot = inspect_contents(
            r#"
publisher_name = "desktop"
[background]
targets = ["alice@two.example", "alice@one.example"]
[mounts]
"/safe" = { resource = "meta", read_only = true }
"#,
        );
        let hosts: Vec<_> = snapshot["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|host| host["target"].as_str().unwrap())
            .collect();
        assert_eq!(hosts, ["alice@one.example", "alice@two.example"]);
        assert_eq!(snapshot["primary"], "alice@two.example");
        assert_eq!(snapshot["shared"][0]["read_only"], true);
    }

    #[test]
    fn tree_resolves_aliases_without_duplicate_hosts() {
        let snapshot = inspect_contents(
            r#"
[background]
targets = ["work", "alice@two.example"]
[hosts."alice@one.example"]
alias = "work"
publisher_name = "my-laptop"
server_port = 8443
[hosts."alice@unused.example"]
alias = "spare"
"#,
        );
        let hosts = snapshot["hosts"].as_array().unwrap();
        let targets: Vec<_> = hosts
            .iter()
            .map(|host| host["target"].as_str().unwrap())
            .collect();
        assert_eq!(
            targets,
            [
                "alice@one.example",
                "alice@two.example",
                "alice@unused.example"
            ]
        );
        assert_eq!(snapshot["primary"], "alice@one.example");
        assert_eq!(hosts[0]["alias"], "work");
        assert_eq!(hosts[0]["address"], "one.example:8443");
    }

    #[test]
    fn editing_without_a_mount_option_preserves_readonly() {
        let random = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ssmcp-editor-readonly-{}",
            data_encoding::HEXLOWER.encode(&random.expose())
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let original = "[mounts]\n\"/safe\" = {resource = \"meta\", read_only = true}\n";
        std::fs::write(&path, original).unwrap();
        let request: Edit = serde_json::from_value(json!({
            "revision": revision(Some(original)), "previous":"/safe", "path":"/renamed",
            "kind":"folder", "source":""
        }))
        .unwrap();
        edit(&path, request).unwrap();
        let result = inspect(&path).unwrap();
        assert_eq!(result["shared"][0]["path"], "/renamed");
        assert_eq!(result["shared"][0]["read_only"], true);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
