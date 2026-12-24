//! Small, composable configuration operations. Reading and discovery never connect.
mod management;
mod overrides;
pub(crate) use management::{command as manage, is_mount_command, live_ls_args};
pub(crate) use overrides::Overrides;

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use serde::Serialize;
use serde_json::{Value as Json, json};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, value};

use super::{Config, SYSTEM_PATH, default_path, editor, home_dir, imports, sources::Snapshot};
use crate::Result;

const HELP: &str = r#"Usage: ssmcp config COMMAND [OPTIONS]
       ssmcp -F FILE config COMMAND [OPTIONS]

  path                         Print the selected main file path
  list                         Print effective declared values and source files as JSON
  get KEY                      Print one effective value as JSON
  add KEY VALUE                Add a new setting; reject an existing key
  set KEY VALUE                Set or replace one setting
  unset KEY                    Remove one setting; missing keys are a successful no-op
  validate                     Validate the main file and its .d fragments
  layout-check TARGET           Preview declared mount names in the virtual layout
  layout-migrate TARGET --dry-run [--prefix PATH] [--expect REV]
                               Validate migration plan without changing files
  scan [PATH ...]              Discover existing local MCP configuration files
  generate                     Generate TOML importing discovered MCP configuration
  share-files                  Create 24-hour read-only references from JSON stdin
  read | save | tree | mount | resource | terminal
                               Existing editor JSON interface

KEY is a top-level name or a JSON pointer: /hosts/alice@server/alias.
Escape / as ~1 and ~ as ~0 inside a key: /mounts/~1notes.
VALUE is a TOML literal; use --string for an unquoted string.
Arrays are replaced as a whole. Existing settings are edited in their source file.

  --system                     Select /etc/ssmcp/config.toml
  --fragment NAME.toml         Add/edit only this fragment beside the main file
  --string                     Treat VALUE as a string (add/set only)
  --json                       Explicitly request the normal JSON output
  --source NAME|PATH           Select an import for generate; repeat to select more
  --mount                      Generate imports with mount = true (default: false)
  --target USER@SERVER         Set a generated background target
  --output FILE                Atomically create generated TOML instead of stdout
  --force                      Replace --output explicitly

scan reads known Codex, Claude, Pi, Gemini, Cursor and shared MCP files, or
the exact PATH arguments. It never scans the network, executes tools or writes.
generate copies references to source files, not their credentials. Its stdout is
TOML; diagnostics use stderr. No command here signs in or starts a publisher.
"#;

#[derive(Default)]
struct Options {
    system: bool,
    fragment: Option<String>,
    string: bool,
    sources: Vec<String>,
    mount: bool,
    target: Option<String>,
    output: Option<PathBuf>,
    force: bool,
    dry_run: bool,
    expect: Option<String>,
    prefix: Option<String>,
    operands: Vec<String>,
}

pub(crate) fn command(args: &[OsString], explicit: Option<&Path>) -> Result<ExitCode> {
    command_at(args, explicit, Path::new(SYSTEM_PATH))
}

// Keep system selection testable without accessing the machine's /etc.
fn command_at(args: &[OsString], explicit: Option<&Path>, system_path: &Path) -> Result<ExitCode> {
    let Some(action) = args.first().and_then(|arg| arg.to_str()) else {
        eprintln!("{HELP}");
        return Ok(ExitCode::from(2));
    };
    if matches!(action, "-h" | "--help") && args.len() == 1 {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = match parse_options(action, &args[1..]) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{HELP}\nssmcp config: {error}");
            return Ok(ExitCode::from(2));
        }
    };
    if options.system && explicit.is_some() {
        eprintln!("{HELP}\nchoose -F FILE or --system");
        return Ok(ExitCode::from(2));
    }
    let path = absolute(if options.system {
        system_path.to_owned()
    } else {
        explicit.map(Path::to_owned).map_or_else(default_path, Ok)?
    })?;
    match action {
        "path" => println!("{}", path.display()),
        "read" | "save" | "tree" | "mount" | "resource" | "terminal" | "share-files" => {
            return editor::run_at(&OsString::from(action), &path);
        }
        "list" | "get" | "validate" | "layout-check" | "layout-migrate" => {
            let snapshot = if explicit.is_some() {
                // An explicitly selected file must exist, just as it must for
                // --check-config and ordinary client startup.
                let (_, contents) = super::read_config(Some(&path))?;
                Snapshot::with_main(&path, &contents)?
            } else if options.system {
                system_snapshot(&path)?
            } else {
                Snapshot::read(&path)?
            };
            let config = if matches!(action, "layout-check" | "layout-migrate") {
                Config::parse_snapshot(&path, &snapshot)
                    .map_err(|_| "invalid declared configuration")?
            } else {
                Config::parse_snapshot(&path, &snapshot)?
            };
            if action == "layout-migrate" {
                println!(
                    "{}",
                    super::layout::migrate(
                        &path,
                        &snapshot,
                        &config,
                        &options.operands[0],
                        options.expect.as_deref(),
                        options.prefix.as_deref()
                    )?
                );
            } else if action == "layout-check" {
                println!(
                    "{}",
                    super::layout::check(&path, &config, &options.operands[0])?
                );
            } else if action == "validate" {
                println!(
                    "{}",
                    json!({"valid": true, "sources": snapshot.paths(&path)})
                );
            } else {
                let combined = effective(&snapshot)?;
                if action == "get" {
                    let key = key_parts(&options.operands[0])?;
                    let value =
                        lookup(&combined, &key).ok_or("configuration key does not exist")?;
                    println!("{}", serde_json::to_string(value)?);
                } else {
                    let origins: Vec<_> = config
                        .origins
                        .iter()
                        .map(|(key, source)| json!({"key": pointer(key), "source": source}))
                        .collect();
                    println!(
                        "{}",
                        json!({
                            "path": path, "sources": snapshot.paths(&path),
                            "values": combined, "origins": origins
                        })
                    );
                }
            }
        }
        "add" | "set" | "unset" | "remove" => {
            let key = key_parts(&options.operands[0])?;
            let new = if matches!(action, "add" | "set") {
                Some(parse_value(&options.operands[1], options.string)?)
            } else {
                None
            };
            let receipt = change(&path, options.fragment.as_deref(), action, &key, new)?;
            println!("{receipt}");
        }
        "scan" => {
            let selected = if options.operands.is_empty() {
                known_sources()?
            } else {
                options
                    .operands
                    .iter()
                    .enumerate()
                    .map(|(i, path)| {
                        Ok(SourcePath {
                            name: format!("source-{}", i + 1),
                            path: expand(path)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?
            };
            let rows = scan(&selected, !options.operands.is_empty())?;
            println!("{}", serde_json::to_string(&rows)?);
        }
        "generate" => generate(&path, &options)?,
        _ => unreachable!("validated action"),
    }
    Ok(ExitCode::SUCCESS)
}

fn system_snapshot(path: &Path) -> Result<Snapshot> {
    match fs::read_to_string(path) {
        Ok(contents) => Snapshot::with_main(path, &contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            let snapshot = Snapshot::with_main(path, "")?;
            if snapshot.fragments.is_empty() {
                return Err(format!(
                    "{}: no system configuration found; expected the main file or enabled TOML fragments in {}",
                    path.display(),
                    super::sources::directory(path).display(),
                )
                .into());
            }
            Ok(snapshot)
        }
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

fn parse_options(action: &str, args: &[OsString]) -> Result<Options> {
    if !matches!(
        action,
        "path"
            | "list"
            | "get"
            | "add"
            | "set"
            | "unset"
            | "remove"
            | "validate"
            | "layout-check"
            | "layout-migrate"
            | "scan"
            | "generate"
            | "read"
            | "save"
            | "tree"
            | "mount"
            | "resource"
            | "terminal"
            | "share-files"
    ) {
        return Err(format!("unknown command {action:?}").into());
    }
    let mut result = Options::default();
    let mut index = 0;
    let mut operands_only = false;
    while index < args.len() {
        let arg = args[index]
            .to_str()
            .ok_or("arguments must be valid UTF-8")?;
        index += 1;
        if operands_only {
            result.operands.push(arg.to_owned());
            continue;
        }
        match arg {
            "--" => operands_only = true,
            "--system" => result.system = true,
            "--json" => {}
            "--string" if matches!(action, "add" | "set") => result.string = true,
            "--mount" if action == "generate" => result.mount = true,
            "--force" if action == "generate" => result.force = true,
            "--dry-run" if action == "layout-migrate" => result.dry_run = true,
            "--prefix" if action == "layout-migrate" => {
                let value = args
                    .get(index)
                    .and_then(|arg| arg.to_str())
                    .ok_or("missing display prefix")?;
                index += 1;
                if result.prefix.replace(value.to_owned()).is_some() {
                    return Err("specify --prefix once".into());
                }
            }
            "--expect" if action == "layout-migrate" => {
                let value = args
                    .get(index)
                    .and_then(|arg| arg.to_str())
                    .ok_or("missing migration revision")?;
                index += 1;
                if value.len() != 64
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    || result.expect.replace(value.to_owned()).is_some()
                {
                    return Err("invalid migration revision".into());
                }
            }
            "--fragment" | "--source" | "--output" | "--target" => {
                let value = args
                    .get(index)
                    .and_then(|arg| arg.to_str())
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                index += 1;
                match arg {
                    "--fragment" if matches!(action, "add" | "set" | "unset" | "remove") => {
                        if result.fragment.replace(value.to_owned()).is_some() {
                            return Err("specify --fragment once".into());
                        }
                    }
                    "--source" if action == "generate" => result.sources.push(value.to_owned()),
                    "--output" if action == "generate" => {
                        if result.output.replace(PathBuf::from(value)).is_some() {
                            return Err("specify --output once".into());
                        }
                    }
                    "--target" if action == "generate" => {
                        if result.target.replace(value.to_owned()).is_some() {
                            return Err("specify --target once".into());
                        }
                    }
                    _ => return Err(format!("{arg} is not supported by {action}").into()),
                }
            }
            value if value.starts_with('-') => {
                return Err(
                    format!("unknown option {value:?}; use -- before negative values").into(),
                );
            }
            value => result.operands.push(value.to_owned()),
        }
    }
    let expected = match action {
        "add" | "set" => Some(2),
        "get" | "unset" | "remove" | "layout-check" | "layout-migrate" => Some(1),
        "scan" => None,
        _ => Some(0),
    };
    if expected.is_some_and(|count| result.operands.len() != count) {
        return Err(format!("{action} expects {} operand(s)", expected.unwrap()).into());
    }
    if action == "layout-migrate" && !result.dry_run {
        return Err("layout-migrate requires --dry-run; no runtime migration is supported".into());
    }
    if result.force && result.output.is_none() {
        return Err("--force requires --output".into());
    }
    if let Some(fragment) = &result.fragment
        && (fragment.is_empty()
            || fragment.starts_with('.')
            || !fragment.ends_with(".toml")
            || Path::new(fragment).components().count() != 1
            || fragment.contains(['/', '\\']))
    {
        return Err("--fragment requires one non-hidden .toml filename".into());
    }
    Ok(result)
}

pub(super) fn absolute(path: PathBuf) -> Result<PathBuf> {
    Ok(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    })
}

fn expand(path: &str) -> Result<PathBuf> {
    let path = Path::new(path);
    if let Ok(relative) = path.strip_prefix("~") {
        return Ok(home_dir()
            .ok_or("cannot determine home directory")?
            .join(relative));
    }
    absolute(path.to_owned())
}

fn key_parts(key: &str) -> Result<Vec<String>> {
    if key.is_empty() {
        return Err("configuration key cannot be empty".into());
    }
    if !key.starts_with('/') {
        if key.contains('/') {
            return Err("nested keys require a leading /".into());
        }
        return Ok(vec![key.to_owned()]);
    }
    key[1..]
        .split('/')
        .map(|part| {
            let mut output = String::new();
            let mut chars = part.chars();
            while let Some(ch) = chars.next() {
                if ch == '~' {
                    output.push(match chars.next() {
                        Some('0') => '~',
                        Some('1') => '/',
                        _ => return Err("invalid JSON pointer escape; use ~0 or ~1".into()),
                    });
                } else {
                    output.push(ch);
                }
            }
            if output.is_empty() {
                return Err("configuration key segments cannot be empty".into());
            }
            Ok(output)
        })
        .collect()
}

fn pointer(keys: &[String]) -> String {
    format!(
        "/{}",
        keys.iter()
            .map(|key| key.replace('~', "~0").replace('/', "~1"))
            .collect::<Vec<_>>()
            .join("/")
    )
}

fn lookup<'a>(value: &'a Json, key: &[String]) -> Option<&'a Json> {
    key.iter()
        .try_fold(value, |value, key| value.as_object()?.get(key))
}

fn effective(snapshot: &Snapshot) -> Result<Json> {
    let mut combined = json!({});
    for contents in std::iter::once(&snapshot.contents)
        .chain(snapshot.fragments.iter().map(|(_, contents)| contents))
    {
        let fields: toml::Table = toml::from_str(contents)?;
        merge(&mut combined, serde_json::to_value(fields)?);
    }
    Ok(combined)
}

fn merge(target: &mut Json, incoming: Json) {
    match (target, incoming) {
        (Json::Object(target), Json::Object(incoming)) => {
            for (key, value) in incoming {
                if key == "imports"
                    && let (Some(Json::Array(existing)), Json::Array(incoming)) =
                        (target.get_mut(&key), &value)
                {
                    existing.extend(incoming.iter().cloned());
                    continue;
                }
                if let Some(existing) = target.get_mut(&key) {
                    merge(existing, value);
                } else {
                    target.insert(key, value);
                }
            }
        }
        (target, incoming) => *target = incoming,
    }
}

fn parse_value(input: &str, string: bool) -> Result<Item> {
    if string {
        return Ok(value(input));
    }
    let document = format!("value = {input}")
        .parse::<DocumentMut>()
        .map_err(|_| "VALUE must be a TOML literal, or use --string")?;
    if document.as_table().len() != 1 {
        return Err("VALUE must contain exactly one TOML value".into());
    }
    let item = document
        .get("value")
        .filter(|item| item.is_value())
        .ok_or("VALUE must be a TOML literal")?;
    Ok(item.clone())
}

fn source_owner(path: &Path, snapshot: &Snapshot, key: &[String]) -> Result<Option<PathBuf>> {
    let mut owners = BTreeSet::new();
    // Determine ownership before type checking. Multiple launch flags can
    // supply required fields together, then validate the final configuration.
    let mut origins = std::collections::BTreeMap::new();
    // Empty tables and imports have no ordinary field origins.
    for (source, contents) in std::iter::once((path, snapshot.contents.as_str())).chain(
        snapshot
            .fragments
            .iter()
            .map(|(path, contents)| (path.as_path(), contents.as_str())),
    ) {
        let document: toml::Table =
            toml::from_str(contents).map_err(|error| format!("{}: {error}", source.display()))?;
        super::sources::record_fields(&document, source, &mut origins)?;
        if lookup(&serde_json::to_value(document)?, key).is_some() {
            owners.insert(source.to_owned());
        }
    }
    for (field, source) in origins {
        if field.starts_with(key) || key.starts_with(&field) {
            owners.insert(source);
        }
    }
    if owners.len() > 1 {
        return Err(format!(
            "{} spans multiple configuration files; edit one leaf setting at a time",
            pointer(key)
        )
        .into());
    }
    Ok(owners.into_iter().next())
}

fn change(
    path: &Path,
    fragment: Option<&str>,
    action: &str,
    key: &[String],
    new: Option<Item>,
) -> Result<Json> {
    change_with(
        path,
        fragment,
        action,
        |_, _| Ok(key.to_vec()),
        |document, key, _| edit_table(document, key, new),
    )
}

// Keep the read/resolve/existence-check/edit/validate cycle under the same
// locks for specialized configuration commands as for generic config edits.
fn change_with(
    path: &Path,
    fragment: Option<&str>,
    action: &str,
    select: impl FnOnce(&Config, &Json) -> Result<Vec<String>>,
    edit: impl FnOnce(&mut Table, &[String], &Json) -> Result<()>,
) -> Result<Json> {
    let main = if path.is_symlink() {
        path.canonicalize()?
    } else {
        path.to_owned()
    };
    let _root_lock = editor::lock(&main)?;
    let snapshot = Snapshot::read(path)?;
    let config = Config::parse_snapshot(path, &snapshot)?;
    let effective = effective(&snapshot)?;
    let key = select(&config, &effective)?;
    let exists = lookup(&effective, &key).is_some();
    if action == "add" && exists {
        return Err("configuration key already exists; use set to replace it".into());
    }
    if matches!(action, "replace" | "remove-existing") && !exists {
        return Err("configuration entry does not exist".into());
    }
    if matches!(action, "unset" | "remove") && !exists {
        return Ok(json!({"changed": false, "path": path, "key": pointer(&key)}));
    }
    let owner = source_owner(path, &snapshot, &key)?;
    let chosen = fragment.map(|name| super::sources::directory(path).join(name));
    if let (Some(chosen), Some(owner)) = (&chosen, &owner)
        && chosen != owner
    {
        return Err(format!(
            "setting belongs to {}; edit it without --fragment",
            owner.display()
        )
        .into());
    }
    let target = chosen.or(owner).unwrap_or_else(|| path.to_owned());
    if target != path && target.is_symlink() {
        return Err("configuration fragments must be regular files, not symbolic links".into());
    }
    let resolved = if target == path { main } else { target.clone() };
    let _fragment_lock = if target != path {
        Some(editor::lock(&resolved)?)
    } else {
        None
    };
    // A standalone editor may have modified the fragment while its lock was acquired.
    if Snapshot::read(path)? != snapshot {
        return Err("configuration changed on disk; retry the operation".into());
    }
    let original = editor::read(&resolved)?;
    let mut document = original
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()?;
    edit(document.as_table_mut(), &key, &effective)?;
    let contents = document.to_string();
    if contents.len() as u64 > editor::MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB".into());
    }
    let mut candidate = snapshot.clone();
    if target == path {
        candidate.contents = contents.clone();
    } else if let Some((_, text)) = candidate
        .fragments
        .iter_mut()
        .find(|(file, _)| file == &target)
    {
        *text = contents.clone();
    } else {
        candidate.fragments.push((target.clone(), contents.clone()));
        candidate.fragments.sort_by(|a, b| a.0.cmp(&b.0));
    }
    Config::parse_snapshot(path, &candidate)?;
    let changed = original.as_deref() != Some(contents.as_str());
    if changed {
        editor::replace(&resolved, &contents)?;
    }
    Ok(json!({"changed": changed, "path": target, "key": pointer(&key)}))
}

pub(super) fn edit_table(
    table: &mut dyn TableLike,
    key: &[String],
    new: Option<Item>,
) -> Result<()> {
    let (name, rest) = key.split_first().ok_or("empty key")?;
    if rest.is_empty() {
        if let Some(mut new) = new {
            if let Some(current) = table.get_mut(name) {
                if let (Some(previous), Some(replacement)) =
                    (current.as_value(), new.as_value_mut())
                {
                    *replacement.decor_mut() = previous.decor().clone();
                }
                // Keep the existing key's decoration, including preceding comments.
                *current = new;
            } else {
                table.insert(name, new);
            }
        } else {
            table.remove(name);
        }
        return Ok(());
    }
    if !table.contains_key(name) {
        if new.is_none() {
            return Ok(());
        }
        let mut child = Table::new();
        child.set_implicit(true);
        table.insert(name, Item::Table(child));
    }
    let child = table
        .get_mut(name)
        .and_then(Item::as_table_like_mut)
        .ok_or("key traverses a value; replace the whole value or array")?;
    edit_table(child, rest, new)?;
    // Empty parents can violate constraints, e.g. [background] without a target.
    if child.is_empty() {
        table.remove(name);
    }
    Ok(())
}

#[derive(Clone)]
struct SourcePath {
    name: String,
    path: PathBuf,
}

#[derive(Serialize)]
struct ScanRow {
    name: String,
    path: PathBuf,
    servers: usize,
    enabled_servers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn known_sources() -> Result<Vec<SourcePath>> {
    let home = home_dir().ok_or("cannot determine home directory")?;
    let paths = [
        ("codex", ".codex/config.toml"),
        ("claude", ".claude.json"),
        ("pi", ".pi/agent/mcp.json"),
        ("pi-adapter", ".pi/agent/mcp-adapter.json"),
        ("gemini", ".gemini/settings.json"),
        ("cursor", ".cursor/mcp.json"),
        ("shared", ".config/mcp/mcp.json"),
    ];
    Ok(paths
        .into_iter()
        .map(|(name, path)| SourcePath {
            name: name.into(),
            path: home.join(path),
        })
        .collect())
}

fn inspect_source(source: &SourcePath) -> Result<ScanRow> {
    if !fs::metadata(&source.path)?.is_file() {
        return Err("source must be a regular file".into());
    }
    let file = fs::File::open(&source.path)?;
    let mut contents = String::new();
    file.take(editor::MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut contents)?;
    if contents.len() as u64 > editor::MAX_CONFIG_BYTES {
        return Err("source exceeds 1 MiB".into());
    }
    let servers = imports::read_servers(&source.path, &contents)?;
    Ok(ScanRow {
        name: source.name.clone(),
        path: source.path.clone(),
        servers: servers.len(),
        enabled_servers: servers
            .values()
            .filter(|server| imports::enabled(server))
            .count(),
        error: None,
    })
}

fn scan(sources: &[SourcePath], explicit: bool) -> Result<Vec<ScanRow>> {
    let mut rows = Vec::new();
    for source in sources {
        if !explicit && !source.path.exists() {
            continue;
        }
        rows.push(match inspect_source(source) {
            Ok(row) => row,
            Err(error) => ScanRow {
                name: source.name.clone(),
                path: source.path.clone(),
                servers: 0,
                enabled_servers: 0,
                error: Some(error.to_string()),
            },
        });
    }
    Ok(rows)
}

fn generate(config_path: &Path, options: &Options) -> Result<()> {
    let known = known_sources()?;
    let selected = if options.sources.is_empty() {
        known
            .into_iter()
            .filter(|source| source.path.is_file())
            .collect::<Vec<_>>()
    } else {
        options
            .sources
            .iter()
            .enumerate()
            .map(|(i, selected)| {
                if let Some(source) = known.iter().find(|source| source.name == *selected) {
                    Ok(source.clone())
                } else {
                    Ok(SourcePath {
                        name: format!("source-{}", i + 1),
                        path: expand(selected)?,
                    })
                }
            })
            .collect::<Result<Vec<_>>>()?
    };
    let mut imports = ArrayOfTables::new();
    let mut used = BTreeSet::new();
    for source in selected {
        let source_path = source
            .path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", source.path.display()))?;
        if !used.insert(source_path.clone()) {
            continue;
        }
        let row = match inspect_source(&source) {
            Ok(row) => row,
            Err(error) if options.sources.is_empty() => {
                eprintln!("Skipping {}: {error}", source.path.display());
                continue;
            }
            Err(error) => return Err(format!("{}: {error}", source.path.display()).into()),
        };
        if row.servers == 0 {
            continue;
        }
        let mut entry = Table::new();
        entry.insert(
            "path",
            value(
                source_path
                    .to_str()
                    .ok_or("source path must be valid UTF-8")?,
            ),
        );
        entry.insert("prefix", value(format!("/{}", source.name)));
        entry.insert("mount", value(options.mount));
        imports.push(entry);
    }
    let mut document = DocumentMut::new();
    document["publisher_name"] = value(super::HOSTNAME_PUBLISHER);
    if let Some(target) = &options.target {
        if !super::valid_destination(target) {
            return Err("--target requires user@server".into());
        }
        let mut background = Table::new();
        background.insert("target", value(target));
        document.insert("background", Item::Table(background));
    }
    if !imports.is_empty() {
        document.insert("imports", Item::ArrayOfTables(imports));
    }
    let contents = format!(
        "# Generated local MCP references. Review before publishing.\n# Mount targets start at the device root, e.g. /docs.\n# FHS preview: /mnt/<registered-device>/docs; do not include this prefix in a mount key.\n# Legacy runtime paths remain available.\n# config layout-check TARGET is a read-only virtual-name preview.\n# config layout-migrate TARGET --dry-run validates a versioned plan without writing.\n{document}"
    );
    if let Some(output) = &options.output {
        let output = absolute(output.clone())?;
        if output.is_symlink() {
            return Err("generated output must not replace a symbolic link".into());
        }
        let _lock = editor::lock(&output)?;
        if output.exists() && !options.force {
            return Err("output already exists; use --force to replace it explicitly".into());
        }
        Config::parse_with_dropins(&output, &contents)?;
        editor::replace(&output, &contents)?;
        eprintln!("Wrote {}", output.display());
    } else {
        // Validate syntax and the generated declarations independently of the current file.
        let snapshot = Snapshot {
            contents: contents.clone(),
            fragments: Vec::new(),
        };
        Config::parse_snapshot(config_path, &snapshot)?;
        io::stdout().lock().write_all(contents.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let random =
                ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
            let path = std::env::temp_dir().join(format!(
                "ssmcp-config-cli-{}",
                data_encoding::HEXLOWER.encode(&random.expose())
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }
        fn write(&self, text: &str) {
            fs::write(self.config(), text).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn system_selection_requires_main_or_enabled_fragments() {
        let fixture = Fixture::new();
        let path = fixture.config();
        let validate = ["validate", "--system"].map(OsString::from);
        let directory = super::super::sources::directory(&path);
        assert!(
            command_at(&validate, None, &path)
                .unwrap_err()
                .to_string()
                .contains("no system configuration found")
        );
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join(".hidden.toml"), "invalid").unwrap();
        fs::write(directory.join("disabled.toml.disabled"), "invalid").unwrap();
        fs::create_dir(directory.join("nested")).unwrap();
        fs::write(directory.join("nested/ignored.toml"), "invalid").unwrap();
        for args in [
            vec!["validate", "--system"],
            vec!["list", "--system"],
            vec!["get", "publisher_name", "--system"],
        ] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            let error = command_at(&args, None, &path).unwrap_err().to_string();
            assert!(error.contains("no system configuration found"), "{error}");
            assert!(error.contains(path.to_str().unwrap()), "{error}");
            assert!(error.contains(directory.to_str().unwrap()), "{error}");
        }
        // A present empty main file is an intentionally empty configuration.
        fixture.write("");
        assert_eq!(
            command_at(&validate, None, &path).unwrap(),
            ExitCode::SUCCESS
        );
        fs::remove_file(&path).unwrap();
        let fragment = directory.join("10-name.toml");
        fs::write(&fragment, "publisher_name = \"fixture\"\n").unwrap();
        assert_eq!(
            command_at(&validate, None, &path).unwrap(),
            ExitCode::SUCCESS
        );
        for args in [
            vec!["list", "--system"],
            vec!["get", "publisher_name", "--system"],
        ] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            assert_eq!(command_at(&args, None, &path).unwrap(), ExitCode::SUCCESS);
        }
        assert!(!path.exists());
        fs::write(&fragment, "").unwrap();
        assert_eq!(
            command_at(&validate, None, &path).unwrap(),
            ExitCode::SUCCESS
        );
        // Selected malformed fragments retain their normal parse diagnostic.
        fs::write(&fragment, "[broken\n").unwrap();
        let error = command_at(&validate, None, &path).unwrap_err().to_string();
        assert!(error.contains(fragment.to_str().unwrap()), "{error}");
        assert!(!error.contains("no system configuration found"), "{error}");
    }

    #[test]
    fn pointer_decoding_and_value_boundaries() {
        assert_eq!(key_parts("/mounts/~1a~0b").unwrap(), ["mounts", "/a~b"]);
        assert!(key_parts("/mounts/~2").is_err());
        assert!(key_parts("/mounts/").is_err());
        assert!(parse_value("true\nother = 1", false).is_err());
        assert!(parse_value("not a literal", false).is_err());
        assert_eq!(parse_value("phone", true).unwrap().as_str(), Some("phone"));
    }

    #[test]
    fn changes_follow_fragment_origin_and_preserve_unrelated_comments() {
        let fixture = Fixture::new();
        fixture.write("# main stays unchanged\n");
        let directory = super::super::sources::directory(&fixture.config());
        fs::create_dir(&directory).unwrap();
        let fragment = directory.join("10-device.toml");
        fs::write(
            &fragment,
            "# device settings\npublisher_name = \"before\"\n",
        )
        .unwrap();
        let result = change(
            &fixture.config(),
            None,
            "set",
            &["publisher_name".into()],
            Some(value("after")),
        )
        .unwrap();
        assert_eq!(result["path"], fragment.to_str().unwrap());
        assert_eq!(
            fs::read_to_string(fixture.config()).unwrap(),
            "# main stays unchanged\n"
        );
        assert!(
            fs::read_to_string(fragment)
                .unwrap()
                .contains("# device settings")
        );
        let result = change(
            &fixture.config(),
            None,
            "unset",
            &["publisher_name".into()],
            None,
        )
        .unwrap();
        assert_eq!(result["changed"], true);
        assert_eq!(
            change(
                &fixture.config(),
                None,
                "unset",
                &["publisher_name".into()],
                None
            )
            .unwrap()["changed"],
            false
        );
    }

    #[test]
    fn invalid_and_duplicate_edits_leave_original_unchanged() {
        let fixture = Fixture::new();
        let original = "publisher_name = \"desktop\"\n";
        fixture.write(original);
        assert!(
            change(
                &fixture.config(),
                None,
                "set",
                &["publisher_name".into()],
                Some(value("default"))
            )
            .is_err()
        );
        assert!(
            change(
                &fixture.config(),
                None,
                "add",
                &["publisher_name".into()],
                Some(value("different"))
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(fixture.config()).unwrap(), original);
    }

    #[test]
    fn adding_fragment_preserves_merge_rules_and_parent_removal() {
        let fixture = Fixture::new();
        fixture.write("# main\n");
        change(
            &fixture.config(),
            Some("10-server.toml"),
            "add",
            &["background".into(), "target".into()],
            Some(value("alice@server.example")),
        )
        .unwrap();
        let snapshot = Snapshot::read(&fixture.config()).unwrap();
        assert_eq!(
            Config::parse_snapshot(&fixture.config(), &snapshot)
                .unwrap()
                .background_target(),
            Some("alice@server.example")
        );
        assert!(
            change(
                &fixture.config(),
                Some("20-other.toml"),
                "set",
                &["background".into(), "target".into()],
                Some(value("bob@server.example"))
            )
            .is_err()
        );
        change(
            &fixture.config(),
            None,
            "unset",
            &["background".into(), "target".into()],
            None,
        )
        .unwrap();
        Config::parse_snapshot(
            &fixture.config(),
            &Snapshot::read(&fixture.config()).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn whole_table_change_across_fragments_is_rejected() {
        let fixture = Fixture::new();
        fixture.write("[hosts.\"alice@server.example\"]\nalias = \"work\"\n");
        let directory = super::super::sources::directory(&fixture.config());
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("10-host.toml"),
            "[hosts.\"alice@server.example\"]\nserver_port = 443\n",
        )
        .unwrap();
        assert!(
            change(
                &fixture.config(),
                None,
                "unset",
                &["hosts".into(), "alice@server.example".into()],
                None
            )
            .is_err()
        );
    }

    #[test]
    fn discovery_reports_counts_without_credentials_or_execution() {
        let fixture = Fixture::new();
        let path = fixture.0.join("mcp.json");
        fs::write(&path, r#"{"mcpServers":{"one":{"command":"do-not-execute","env":{"TOKEN":"secret-marker"}},"off":{"disabled":true}}}"#).unwrap();
        let rows = scan(
            &[SourcePath {
                name: "custom".into(),
                path,
            }],
            true,
        )
        .unwrap();
        assert_eq!(rows[0].servers, 2);
        assert_eq!(rows[0].enabled_servers, 1);
        let output = serde_json::to_string(&rows).unwrap();
        assert!(!output.contains("secret-marker"));
        assert!(!output.contains("do-not-execute"));
    }

    #[test]
    fn malformed_discovery_diagnostics_do_not_expose_source_text() {
        let fixture = Fixture::new();
        for (name, contents) in [
            ("broken.toml", "token = \"secret-marker\"\n[mcp_servers\n"),
            (
                "broken.json",
                r#"{"mcpServers":{"one":{"token":"secret-marker"}"#,
            ),
        ] {
            let path = fixture.0.join(name);
            fs::write(&path, contents).unwrap();
            let rows = scan(
                &[SourcePath {
                    name: "broken".into(),
                    path: path.clone(),
                }],
                true,
            )
            .unwrap();
            assert!(rows[0].error.is_some());
            assert!(
                !serde_json::to_string(&rows)
                    .unwrap()
                    .contains("secret-marker")
            );
            let options = Options {
                sources: vec![path.to_string_lossy().into_owned()],
                ..Options::default()
            };
            let error = generate(&fixture.config(), &options).unwrap_err();
            assert!(!error.to_string().contains("secret-marker"));
        }
    }

    #[test]
    fn generate_requires_explicit_overwrite_and_keeps_secrets_at_source() {
        let fixture = Fixture::new();
        let source = fixture.0.join("mcp.json");
        fs::write(
            &source,
            r#"{"mcpServers":{"one":{"command":"never-run","env":{"TOKEN":"secret-marker"}}}}"#,
        )
        .unwrap();
        let output = fixture.0.join("generated.toml");
        let mut options = Options {
            sources: vec![source.to_string_lossy().into_owned()],
            output: Some(output.clone()),
            ..Options::default()
        };
        generate(&fixture.config(), &options).unwrap();
        let contents = fs::read_to_string(&output).unwrap();
        assert!(contents.contains("mount = false"));
        assert!(contents.contains(super::super::HOSTNAME_PUBLISHER));
        assert!(contents.contains("Mount targets start at the device root"));
        assert!(contents.contains("/mnt/<registered-device>/docs"));
        assert!(!contents.contains("secret-marker"));
        assert!(!contents.contains("never-run"));
        assert!(generate(&fixture.config(), &options).is_err());
        options.force = true;
        generate(&fixture.config(), &options).unwrap();
    }

    #[test]
    fn concurrent_cli_writes_do_not_lose_independent_updates() {
        let fixture = Fixture::new();
        fixture.write("");
        let workers: Vec<_> = (0..6)
            .map(|i| {
                let path = fixture.config();
                std::thread::spawn(move || {
                    change(
                        &path,
                        None,
                        "add",
                        &[
                            "hosts".into(),
                            format!("user{i}@server.example"),
                            "alias".into(),
                        ],
                        Some(value(format!("alias{i}"))),
                    )
                    .unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let snapshot = Snapshot::read(&fixture.config()).unwrap();
        let config = Config::parse_snapshot(&fixture.config(), &snapshot).unwrap();
        for i in 0..6 {
            assert_eq!(
                config.host(&format!("alias{i}")).unwrap().0,
                format!("user{i}@server.example")
            );
        }
    }
}
