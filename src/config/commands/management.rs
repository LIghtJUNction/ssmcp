//! Human-facing persistent mount and resource management.
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

use serde_json::{Value as Json, json};
use toml_edit::{InlineTable, Item, value};

use super::{
    absolute, change_with, default_path, edit_table, lookup, parse_value, system_snapshot,
};
use crate::{
    Result,
    config::{
        self, Config, ModeSpec, MountConfig, canonical_mount, imports, sources::Snapshot,
        valid_mount,
    },
};

pub(crate) const MOUNT_HELP: &str = r#"Usage: ssmcp mount DIRECTORY [--target ALIAS | --remote URL --token-env NAME]
       ssmcp [-F FILE] mount list [--host ALIAS|USER@HOST] [--system]
       ssmcp [-F FILE] mount show PATH [--host ALIAS|USER@HOST] [--system]
       ssmcp [-F FILE] mount add PATH SOURCE [--mode OCTAL] [--host ALIAS|USER@HOST] [--fragment NAME.toml] [--system]
       ssmcp [-F FILE] mount set PATH [SOURCE] [--mode OCTAL] [--host ALIAS|USER@HOST] [--fragment NAME.toml] [--system]
       ssmcp [-F FILE] mount remove PATH [--host ALIAS|USER@HOST] [--fragment NAME.toml] [--system]

Manage persistent TOML declarations, not an online relay. SOURCE is a local path,
resource:/NAME, or an empty string for a virtual directory. New mounts default
to mode 0700; set preserves the existing mode/source unless explicitly changed.
list includes all scopes (with --host, shared and the selected host); show and
edits select exactly the shared scope unless --host is supplied. JSON output.
Existing files and .d fragments are edited atomically after validation.
Existing running publishers may reload configuration through their normal
watcher; these commands never sign in, publish, restart or execute a resource.
The DIRECTORY form exposes a local or remote filesystem tree through FUSE on Linux.
Use ./list for a directory
whose name collides with a management command."#;

pub(crate) const RESOURCE_HELP: &str = r#"Usage: ssmcp [-F FILE] resource list [--system]
       ssmcp [-F FILE] resource show NAME [--system]
       ssmcp [-F FILE] resource add NAME TOML [--fragment NAME.toml] [--system]
       ssmcp [-F FILE] resource set NAME TOML [--fragment NAME.toml] [--system]
       ssmcp [-F FILE] resource remove NAME [--fragment NAME.toml] [--system]
       ssmcp resource ls [PATH] [--target ALIAS | --remote URL --token-env NAME]

list (and ls without a path) enumerates named declarations, including configured
imports, using redacted metadata; show selects one. TOML is one inline table,
e.g. '{ command = "/usr/local/bin/example", args = ["--stdio"] }'.
set replaces the entire declaration; imported entries must be edited at their
original configuration source. Remove a resource's referencing mounts first.
resource ls PATH lists immediate children through the existing local/remote
filesystem interface, with its normal permissions; it may connect to an
explicitly selected MCP resource. Declaration management does not connect.
All output is JSON."#;

#[derive(Default)]
struct Options {
    system: bool,
    host: Option<String>,
    fragment: Option<String>,
    mode: Option<u16>,
    operands: Vec<String>,
}

pub(crate) fn is_mount_command(args: &[OsString]) -> bool {
    matches!(
        args.first().and_then(|arg| arg.to_str()),
        Some("list" | "ls" | "show" | "add" | "set" | "remove" | "rm" | "-h" | "--help")
    )
}

pub(crate) fn live_ls_args(args: &[OsString]) -> Option<Result<Vec<OsString>>> {
    if args.first().is_none_or(|arg| arg != "ls") || args.len() < 2 {
        return None;
    }
    // A path is required for live listing; otherwise --system/--json are
    // options on the persistent declaration listing.
    let path = args[1].to_str()?;
    if path.starts_with('-') {
        return None;
    }
    Some((|| {
        if !path.starts_with('/')
            || path.contains('\0')
            || path.split('/').any(|part| matches!(part, "." | ".."))
        {
            return Err("resource ls requires an absolute virtual path".into());
        }
        let mut index = 2;
        let mut options = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        while index < args.len() {
            let option = args[index].to_str().ok_or("arguments must be UTF-8")?;
            index += 1;
            if option == "--json" {
                continue;
            }
            if !matches!(option, "--target" | "--remote" | "--token-env") || !seen.insert(option) {
                return Err(
                    "resource ls PATH accepts --target, --remote, --token-env and --json".into(),
                );
            }
            let v = args.get(index).ok_or("missing resource ls option value")?;
            options.push(option.into());
            options.push(v.clone());
            index += 1;
        }
        options.push("ls".into());
        // The existing shell parser accepts a JSON path object; do not
        // concatenate a user path with shell operators or execute strings.
        options.push(json!({"path": path}).to_string().into());
        Ok(options)
    })())
}

pub(crate) fn command(kind: &str, args: &[OsString], explicit: Option<&Path>) -> Result<ExitCode> {
    let help = if kind == "mount" {
        MOUNT_HELP
    } else {
        RESOURCE_HELP
    };
    let Some(action) = args.first().and_then(|arg| arg.to_str()) else {
        if args.is_empty() {
            println!("{help}");
            return Ok(ExitCode::SUCCESS);
        }
        return Err("management command must be UTF-8".into());
    };
    if matches!(action, "-h" | "--help") && args.len() == 1 {
        println!("{help}");
        return Ok(ExitCode::SUCCESS);
    }
    let action = match action {
        "ls" => "list",
        "rm" => "remove",
        action => action,
    };
    let options = match options(kind, action, &args[1..]) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("{help}\nssmcp {kind}: {error}");
            return Ok(ExitCode::from(2));
        }
    };
    if options.system && explicit.is_some() {
        return Err("choose -F FILE or --system".into());
    }
    let path = absolute(if options.system {
        PathBuf::from(config::SYSTEM_PATH)
    } else {
        explicit.map(Path::to_owned).map_or_else(default_path, Ok)?
    })?;
    if matches!(action, "list" | "show") {
        // Keep identical explicit-file and system-selection semantics to config.
        let snapshot = if explicit.is_some() {
            let (_, contents) = config::read_config(Some(&path))?;
            Snapshot::with_main(&path, &contents)?
        } else if options.system {
            system_snapshot(&path)?
        } else {
            Snapshot::read(&path)?
        };
        let config = Config::parse_snapshot(&path, &snapshot)?;
        let host = resolve_host(&config, options.host.as_deref())?;
        let (imported, unavailable) = imported(&config, &path);
        let rows = if kind == "mount" {
            mount_rows(&config, host.as_deref(), &imported, action == "show")
        } else {
            resource_rows(&config, &imported)
        }?;
        if action == "list" {
            println!(
                "{}",
                json!({"path": path, "sources": snapshot.paths(&path), "entries": rows, "unavailable_imports": unavailable})
            );
        } else {
            let requested = &options.operands[0];
            let matches: Vec<_> = rows
                .into_iter()
                .filter(|row| row["path"] == requested.as_str())
                .collect();
            if matches.len() != 1 {
                return Err("expected exactly one matching declaration; use list to inspect the current scope".into());
            }
            println!("{}", matches.into_iter().next().unwrap());
        }
        return Ok(ExitCode::SUCCESS);
    }
    let result = if kind == "mount" {
        change_mount(&path, action, &options)?
    } else {
        change_resource(&path, action, &options)?
    };
    println!("{result}");
    Ok(ExitCode::SUCCESS)
}

fn options(kind: &str, action: &str, args: &[OsString]) -> Result<Options> {
    if !matches!(action, "list" | "show" | "add" | "set" | "remove") {
        return Err("unknown management command".into());
    }
    let mut result = Options::default();
    let mut iter = args.iter();
    let mut operands = false;
    while let Some(arg) = iter.next() {
        let arg = arg.to_str().ok_or("arguments must be valid UTF-8")?;
        match arg {
            _ if operands => result.operands.push(arg.into()),
            "--" => operands = true,
            "--system" if !result.system => result.system = true,
            "--json" => {}
            "--host" | "--fragment" | "--mode" => {
                let val = iter
                    .next()
                    .and_then(|x| x.to_str())
                    .ok_or("missing option value")?;
                match arg {
                    "--host" if kind == "mount" && result.host.is_none() => {
                        result.host = Some(val.into())
                    }
                    "--fragment"
                        if matches!(action, "add" | "set" | "remove")
                            && result.fragment.is_none() =>
                    {
                        if val.is_empty()
                            || val.starts_with('.')
                            || !val.ends_with(".toml")
                            || Path::new(val).components().count() != 1
                            || val.contains(['/', '\\'])
                        {
                            return Err("--fragment requires one non-hidden .toml filename".into());
                        }
                        result.fragment = Some(val.into());
                    }
                    "--mode"
                        if kind == "mount"
                            && matches!(action, "add" | "set")
                            && result.mode.is_none() =>
                    {
                        result.mode = Some(ModeSpec::Octal(val.into()).bits()?);
                    }
                    _ => return Err("unsupported or repeated option".into()),
                }
            }
            _ if arg.starts_with('-') => {
                return Err("unknown option; use -- before operands starting with -".into());
            }
            _ => result.operands.push(arg.into()),
        }
    }
    let count = result.operands.len();
    let valid = match (kind, action) {
        (_, "list") => count == 0,
        (_, "show" | "remove") => count == 1,
        ("mount", "set") => count == 2 || count == 1 && result.mode.is_some(),
        (_, "add" | "set") => count == 2,
        _ => false,
    };
    if !valid {
        return Err("incorrect number of operands; see usage".into());
    }
    if let Some(name) = result.operands.first()
        && (canonical_mount(name) != name
            || !valid_mount(name)
            || kind == "resource" && name == "/")
    {
        return Err("expected a canonical absolute virtual path".into());
    }
    Ok(result)
}

fn resolve_host(config: &Config, host: Option<&str>) -> Result<Option<String>> {
    host.map(|host| config.host(host).map(|(target, _)| target.to_owned()))
        .transpose()
}

fn key_for(host: Option<&str>, name: &str) -> Vec<String> {
    let mut key = host.map_or_else(Vec::new, |host| vec!["hosts".into(), host.into()]);
    key.extend(["mounts".into(), name.into()]);
    key
}

struct Imported {
    path: String,
    kind: &'static str,
    mounted: bool,
    import_source: String,
}

fn imported(config: &Config, path: &Path) -> (Vec<Imported>, usize) {
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    let mut rows = std::collections::BTreeMap::new();
    let mut unavailable = 0;
    for import in &config.imports {
        match imports::load(base, std::slice::from_ref(import), &config.environment) {
            Ok(catalog) => {
                for (name, resource) in catalog {
                    let mounted = import.mount_order().is_some()
                        || rows.get(&name).is_some_and(|row: &Imported| row.mounted);
                    rows.insert(
                        name.clone(),
                        Imported {
                            path: name,
                            kind: resource_kind(resource.declaration()),
                            mounted,
                            import_source: import.source(),
                        },
                    );
                }
            }
            Err(_) => unavailable += 1, // Never emit raw source text or credentials.
        }
    }
    (rows.into_values().collect(), unavailable)
}

fn mount_rows(
    config: &Config,
    host: Option<&str>,
    imported: &[Imported],
    exact_scope: bool,
) -> Result<Vec<Json>> {
    let mut rows = Vec::new();
    let mut add = |scope: Option<&str>, mounts: &MountConfig| -> Result<()> {
        for (key, entry) in mounts {
            let spec = entry.get_ref();
            let source = spec.resource();
            let mode = spec.mode()?;
            rows.push(json!({
                "path": canonical_mount(key), "key": key, "host": scope,
                "kind": if source.is_empty() {"virtual"} else if source.starts_with("resource:") {"resource"} else {"native"},
                "source": source, "mode": format!("{mode:04o}"), "read_only": mode & 0o222 == 0,
                "temporary": spec.temporary().is_some(), "editable": spec.temporary().is_none(),
                "source_file": config.origins.get(&key_for(scope, key))
            }));
        }
        Ok(())
    };
    if !exact_scope || host.is_none() {
        add(None, &config.mounts)?;
    }
    for (target, entry) in &config.hosts {
        if host.is_some_and(|host| host == target) || host.is_none() && !exact_scope {
            add(Some(target), &entry.mounts)?;
        }
    }
    if !exact_scope || host.is_none() {
        for entry in imported.iter().filter(|entry| entry.mounted) {
            rows.push(json!({"path": entry.path, "host": null, "kind": "imported", "source": format!("resource:{}", entry.path), "mode": "0777", "read_only": false, "editable": false, "source_file": null, "import_source": entry.import_source}));
        }
    }
    Ok(rows)
}

fn resource_kind(declaration: &Json) -> &'static str {
    match declaration["type"]
        .as_str()
        .or_else(|| declaration["transport"].as_str())
    {
        Some("network") => "network",
        Some("stdio") => "stdio",
        Some("http" | "streamable-http") => "http",
        None if declaration["command"].is_string() => "stdio",
        None if declaration["httpUrl"].is_string() || declaration["url"].is_string() => "http",
        _ => "unknown",
    }
}

fn references(config: &Config, name: &str) -> Vec<Json> {
    let source = format!("resource:{name}");
    let mut rows = Vec::new();
    for (host, mounts) in std::iter::once((None, &config.mounts)).chain(
        config
            .hosts
            .iter()
            .map(|(host, h)| (Some(host.as_str()), &h.mounts)),
    ) {
        for (key, entry) in mounts {
            if entry.get_ref().resource() == source {
                rows.push(json!({"path": canonical_mount(key), "host": host}));
            }
        }
    }
    rows
}

fn resource_rows(config: &Config, imported: &[Imported]) -> Result<Vec<Json>> {
    let mut rows: Vec<_> = config
        .resources
        .iter()
        .map(|(name, declaration)| {
            json!({
                "path": name, "kind": resource_kind(declaration), "editable": true,
                "source_file": config.origins.get(&vec!["resources".into(), name.clone()]),
                "mounts": references(config, name)
            })
        })
        .collect();
    for entry in imported
        .iter()
        .filter(|entry| !config.resources.contains_key(&entry.path))
    {
        rows.push(json!({"path": entry.path, "kind": entry.kind, "editable": false, "source_file": null, "import_source": entry.import_source, "automatic_mount": entry.mounted, "mounts": references(config, &entry.path)}));
    }
    rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(rows)
}

fn change_mount(path: &Path, action: &str, options: &Options) -> Result<Json> {
    let requested = &options.operands[0];
    let source = options.operands.get(1);
    let internal = match action {
        "add" => "add",
        "set" => "replace",
        _ => "remove-existing",
    };
    change_with(
        path,
        options.fragment.as_deref(),
        internal,
        |config, _| {
            let host = resolve_host(config, options.host.as_deref())?;
            let mounts = match host.as_deref() {
                Some(host) => &config.host(host)?.1.mounts,
                None => &config.mounts,
            };
            let matches: Vec<_> = mounts
                .iter()
                .filter(|(key, _)| canonical_mount(key) == requested)
                .collect();
            if matches.len() > 1 {
                return Err("multiple declarations share this mount path; use config get/set with the exact key".into());
            }
            if action == "add" {
                let (imported, unavailable) = imported(config, path);
                if unavailable != 0 {
                    return Err(
                        "some configured imports are unavailable; cannot check for mount conflicts"
                            .into(),
                    );
                }
                let clashes = |mounts: &MountConfig| {
                    mounts.keys().any(|name| canonical_mount(name) == requested)
                };
                if clashes(&config.mounts)
                    || clashes(mounts)
                    || host.is_none() && config.hosts.values().any(|h| clashes(&h.mounts))
                    || imported
                        .iter()
                        .any(|entry| entry.mounted && &entry.path == requested)
                {
                    return Err("mount path already exists in a conflicting scope".into());
                }
                if let Some(name) = source.and_then(|v| v.strip_prefix("resource:"))
                    && !config.resources.contains_key(name)
                    && !imported.iter().any(|entry| entry.path == name)
                {
                    return Err("mount references an unknown resource".into());
                }
            } else if let Some((_, spec)) = matches.first() {
                if action == "set" && spec.get_ref().temporary().is_some() {
                    return Err("temporary mounts cannot be changed with mount set".into());
                }
                if action == "set"
                    && let Some(name) = source.and_then(|v| v.strip_prefix("resource:"))
                {
                    let (imported, _) = imported(config, path);
                    if !config.resources.contains_key(name)
                        && !imported.iter().any(|entry| entry.path == name)
                    {
                        return Err("mount references an unknown resource".into());
                    }
                }
            }
            Ok(key_for(
                host.as_deref(),
                matches
                    .first()
                    .map_or(requested.as_str(), |(key, _)| key.as_str()),
            ))
        },
        |document, key, effective| {
            if action == "remove" {
                return edit_table(document, key, None);
            }
            let old = lookup(effective, key);
            if old.is_some_and(Json::is_object) {
                if let Some(source) = source {
                    let mut field = key.to_vec();
                    field.push("source".into());
                    edit_table(document, &field, Some(value(source.as_str())))?;
                }
                if let Some(mode) = options.mode {
                    let mut field = key.to_vec();
                    field.push("mode".into());
                    edit_table(document, &field, Some(value(format!("{mode:04o}"))))?;
                }
                return Ok(());
            }
            let reference = source
                .map(String::as_str)
                .or_else(|| old.and_then(Json::as_str))
                .unwrap_or("");
            if action == "set" && options.mode.is_none() {
                return edit_table(document, key, Some(value(reference)));
            }
            let mut table = InlineTable::new();
            table.insert("source", reference.into());
            table.insert(
                "mode",
                format!("{:04o}", options.mode.unwrap_or(0o700)).into(),
            );
            edit_table(document, key, Some(value(table)))
        },
    )
}

fn change_resource(path: &Path, action: &str, options: &Options) -> Result<Json> {
    let name = &options.operands[0];
    let key = vec!["resources".into(), name.clone()];
    let record: Option<Item> = if action == "remove" {
        None
    } else {
        let record = parse_value(&options.operands[1], false)?;
        if record.as_table_like().is_none() {
            return Err("resource declaration must be a TOML inline table".into());
        }
        let parsed: toml::Table = toml::from_str(&format!("record = {record}"))
            .map_err(|_| "invalid resource declaration")?;
        let declaration = serde_json::to_value(&parsed["record"])?;
        let nonempty = |field: &str| {
            declaration[field]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0'))
        };
        match resource_kind(&declaration) {
            "stdio" if nonempty("command") => {}
            "http" if nonempty("httpUrl") || nonempty("url") => {}
            "network" => {
                crate::network::Policy::parse(declaration)?;
            }
            _ => return Err("resource needs a supported type and its command or URL".into()),
        }
        Some(record)
    };
    let internal = match action {
        "add" => "add",
        "set" => "replace",
        _ => "remove-existing",
    };
    change_with(
        path,
        options.fragment.as_deref(),
        internal,
        |config, _| {
            let (imported, unavailable) = imported(config, path);
            if action == "add" && unavailable != 0 {
                return Err(
                    "some configured imports are unavailable; cannot check for resource conflicts"
                        .into(),
                );
            }
            if !config.resources.contains_key(name)
                && imported.iter().any(|entry| &entry.path == name)
            {
                return Err("imported resource must be managed in its source file".into());
            }
            if action == "remove" && !references(config, name).is_empty() {
                return Err(
                    "resource is still referenced by a configured mount; remove the mount first"
                        .into(),
                );
            }
            Ok(key)
        },
        |document, key, _| edit_table(document, key, record),
    )
}
