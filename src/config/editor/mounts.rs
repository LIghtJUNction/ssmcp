use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use data_encoding::BASE64URL_NOPAD;
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, value};

use crate::Result;
use crate::config::{
    Config, MountConfig, canonical_mount, discover_skills, imports, resource_path,
    skill_collection, skill_directory, skill_mount, valid_destination, valid_mount,
};

use super::{MAX_CONFIG_BYTES, Update, read, save};

#[derive(Clone, Serialize)]
struct Source {
    path: String,
    kind: &'static str,
    source: String,
}

#[derive(Serialize)]
struct Mount {
    path: String,
    key: String,
    source: String,
    kind: &'static str,
    editable: bool,
    order: usize,
}

fn revision(contents: Option<&str>) -> String {
    contents.map_or_else(String::new, |text| {
        BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, text.as_bytes()).as_ref())
    })
}

fn describe(path: String, declaration: &Value) -> Source {
    let (kind, source) = if let Some(url) = declaration["httpUrl"]
        .as_str()
        .or(declaration["url"].as_str())
    {
        ("http", url)
    } else {
        ("stdio", declaration["command"].as_str().unwrap_or_default())
    };
    Source {
        path,
        kind,
        source: source.into(),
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
        let source = entry.get_ref();
        let order = entry.span().start;
        let kind = if skill_collection(path) {
            if let Ok(skills) = skill_directory(base, source).and_then(|dir| discover_skills(&dir))
            {
                rows.extend(skills.into_iter().map(|(name, directory)| Mount {
                    path: format!("{path}/{name}"),
                    key: key.clone(),
                    source: directory.to_string_lossy().into_owned(),
                    kind: "skill",
                    editable: false,
                    order,
                }));
            }
            "skills"
        } else if skill_mount(path) {
            "skill"
        } else if source.starts_with('!') {
            "cli"
        } else if source == "meta" {
            "folder"
        } else {
            resources
                .get(resource_path(source))
                .map_or("resource", |resource| resource.kind)
        };
        rows.push(Mount {
            path: path.into(),
            key: key.clone(),
            source: source.clone(),
            kind,
            editable: true,
            order,
        });
    }
    rows
}

pub(super) fn inspect(path: &Path) -> Result<Value> {
    let contents = read(path)?;
    let config = Config::parse(path, contents.as_deref().unwrap_or_default())?;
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
    let primary = config
        .background_target()
        .ok()
        .and_then(|value| config.host(value).ok())
        .map(|(name, _)| name);
    let mut targets: BTreeSet<&str> = config.hosts.keys().map(String::as_str).collect();
    targets.extend(primary);
    let mut hosts = Vec::new();
    for target in targets {
        let (_, host) = config.host(target)?;
        let (_, hostname) = target.split_once('@').expect("validated destination");
        hosts.push(json!({
            "target": target,
            "alias": host.alias,
            "address": format!("{hostname}:{}", host.server_port),
            "mounts": mount_rows(base, &host.mounts, &resources),
        }));
    }
    let mut shared = mount_rows(base, &config.mounts, &resources);
    shared.extend(automatic);
    let mut local: Vec<_> = resources.into_values().collect();
    let reusable =
        std::iter::once(&config.mounts).chain(config.hosts.values().map(|host| &host.mounts));
    let mut available: BTreeSet<_> = local.iter().map(|item| item.path.clone()).collect();
    for mounts in reusable {
        for (key, entry) in mounts {
            let path = canonical_mount(key);
            let source = entry.get_ref();
            let (kind, source) = if skill_collection(path) {
                ("skills", source.as_str())
            } else if skill_mount(path) {
                ("skill", source.as_str())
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
                });
            }
        }
    }
    Ok(json!({
        "revision": revision(contents.as_deref()),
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
}

#[derive(Deserialize)]
pub(super) struct Edit {
    revision: String,
    host: Option<String>,
    previous: Option<String>,
    path: Option<String>,
    kind: Option<Kind>,
    source: Option<String>,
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
    if change.revision != revision(original.as_deref()) {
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
        if skill_collection(target) != matches!(kind, Kind::Skills)
            || (skill_mount(target) && !skill_collection(target)) != matches!(kind, Kind::Skill)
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
            Kind::Skill | Kind::Skills => source.to_owned(),
            Kind::Folder => "meta".into(),
            Kind::Http | Kind::Stdio => {
                let name = format!("/local{target}/mcp");
                let resources = table(document.as_table_mut(), "resources")?;
                if resources.contains_key(&name) {
                    return Err(format!("local resource {name} exists; choose it from the local pane or use another name").into());
                }
                let mut record = Table::new();
                if matches!(kind, Kind::Http) {
                    let declaration = json!({"url": source});
                    let base = path.parent().unwrap_or_else(|| Path::new(""));
                    imports::read_mount(
                        &declaration,
                        base,
                        &crate::config::environment::Environment::load(base)?,
                    )?;
                    record.insert("url", value(source));
                } else {
                    record.insert("command", value(source));
                    if !change.args.is_empty() {
                        let mut args = Array::new();
                        for arg in change.args {
                            args.push(arg);
                        }
                        record.insert("args", value(args));
                    }
                }
                resources.insert(&name, Item::Table(record));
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
    match (change.previous.as_deref(), change.path, reference) {
        (Some(previous), Some(target), Some(new)) if previous == target => {
            *mounts.get_mut(previous).ok_or("mount no longer exists")? = value(new);
        }
        (previous, target, reference) => {
            if let Some(previous) = previous {
                mounts.remove(previous).ok_or("mount no longer exists")?;
            }
            if let Some((target, reference)) = target.zip(reference) {
                mounts.insert(&target, value(reference));
            }
        }
    }
    let contents = document.to_string();
    if contents.len() as u64 > MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB".into());
    }
    Config::parse(path, &contents)?;
    save(path, Update { original, contents })
}
