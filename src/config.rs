#[cfg(target_os = "linux")]
pub(crate) mod editor;
pub(crate) mod environment;
mod imports;
pub(crate) mod native;

use axum::http::{HeaderMap, Uri};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    net::{Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::Result;
use environment::Environment;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    background: Option<Background>,
    #[serde(default)]
    imports: Vec<imports::Import>,
    #[serde(skip)]
    catalog: imports::Catalog,
    #[serde(skip)]
    automatic_mounts: Vec<AutomaticMount>,
    #[serde(skip)]
    import_notices: Vec<String>,
    #[serde(skip)]
    base: PathBuf,
    #[serde(skip)]
    pub(crate) environment: Arc<Environment>,
    #[serde(default)]
    resources: BTreeMap<String, Value>,
    #[serde(default)]
    mounts: MountConfig,
    #[serde(default)]
    hosts: BTreeMap<String, Host>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Background {
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Host {
    #[serde(default)]
    alias: Option<String>,
    pub(crate) token_env: Option<String>,
    pub(crate) lan_token_file: Option<PathBuf>,
    #[serde(rename = "publisher")]
    _legacy_publisher: Option<serde::de::IgnoredAny>,
    pub(crate) publisher_name: Option<String>,
    pub(crate) tunnel_connect: Option<TunnelConnect>,
    #[serde(default = "https_port")]
    pub(crate) server_port: u16,
    pub(crate) ca_file: Option<PathBuf>,
    #[serde(default)]
    mounts: MountConfig,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TunnelConnect {
    pub(crate) address: SocketAddr,
    pub(crate) interface: Option<String>,
}

const DEFAULT_HOST: Host = Host {
    alias: None,
    token_env: None,
    lan_token_file: None,
    _legacy_publisher: None,
    publisher_name: None,
    tunnel_connect: None,
    server_port: https_port(),
    ca_file: None,
    mounts: BTreeMap::new(),
};

type MountConfig = BTreeMap<String, toml::Spanned<String>>;
pub(crate) type Mounts = BTreeMap<String, Mount>;

struct AutomaticMount {
    order: usize,
    path: String,
    source: String,
    resource: Arc<imports::Resource>,
}

enum MountTarget<'a> {
    Reference(&'a str),
    Imported(&'a Arc<imports::Resource>),
}

#[derive(Default)]
pub(crate) struct MountPlan {
    pub(crate) routes: Mounts,
    pub(crate) conflicts: Vec<String>,
    pub(crate) notices: Vec<String>,
    origins: BTreeMap<String, String>,
}

impl MountPlan {
    fn claim(&mut self, path: &str, source: String) -> bool {
        if crate::proxy::is_guide_path(path) {
            self.conflicts.push(format!(
                "mount path {path:?} is reserved for the built-in SSMCP usage guide. Skipping {source}."
            ));
            return false;
        }
        let ancestor = path.match_indices('/').rev().find_map(|(end, _)| {
            let parent = if end == 0 { "/" } else { &path[..end] };
            (parent != path && matches!(self.routes.get(parent), Some(Mount::Native(_))))
                .then(|| self.origins.get(parent))
                .flatten()
        });
        if let Some(origin) = ancestor {
            self.conflicts.push(format!(
                "mount path {path:?} belongs to a native mount from {origin}. Skipping {source}. Use a different mount path."
            ));
            return false;
        }
        match self.origins.entry(path.to_owned()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(source);
                true
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                self.conflicts.push(format!(
                    "mount path {path:?} is already occupied by {}. Skipping {source}. Use a different mount path.",
                    entry.get(),
                ));
                false
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum Mount {
    Meta,
    Http { uri: Uri, headers: HeaderMap },
    Stdio(Stdio),
    Imported(Arc<imports::Resource>),
    Cli { program: PathBuf, cwd: PathBuf },
    Skill(PathBuf),
    Skills,
    Native(Arc<native::NativeMount>),
}

impl Mount {
    pub(crate) fn is_meta(&self) -> bool {
        matches!(self, Self::Meta | Self::Skills | Self::Native(_))
    }

    pub(crate) fn resolve(&self) -> Result<&Self> {
        match self {
            Self::Imported(resource) => resource.resolve(),
            _ => Ok(self),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Stdio {
    pub(crate) command: std::ffi::OsString,
    pub(crate) args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) cwd: PathBuf,
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub(crate) fn valid_publisher(name: &str) -> bool {
    name.len() <= 64 && name != "default" && valid_name(name)
}

const fn https_port() -> u16 {
    443
}

fn valid_destination(destination: &str) -> bool {
    let Some((username, host)) = destination.split_once('@') else {
        return false;
    };
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .is_some_and(|host| host.parse::<Ipv6Addr>().is_ok());
    valid_name(username) && (valid_name(host) || ipv6)
}

pub(crate) fn valid_mount(path: &str) -> bool {
    path == "/"
        || path
            .strip_prefix('/')
            .is_some_and(|path| path.split('/').all(valid_mount_segment))
}

pub(crate) fn valid_mount_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._~-!$".contains(&byte))
}

pub(crate) fn canonical_mount(path: &str) -> &str {
    path.strip_suffix('/')
        .filter(|base| base.len() > 1)
        .unwrap_or(path)
}

fn resource_path(reference: &str) -> &str {
    reference.strip_prefix("resource:").unwrap_or(reference)
}

fn skill_mount(path: &str) -> bool {
    path.rsplit_once('/')
        .is_some_and(|(_, name)| name.starts_with('$'))
}

fn skill_collection(path: &str) -> bool {
    path.rsplit_once('/')
        .is_some_and(|(_, name)| name.starts_with("$$"))
}

fn local_path(base: &Path, reference: &str) -> Result<PathBuf> {
    if let Ok(relative) = Path::new(reference).strip_prefix("~") {
        let home = home_dir().ok_or("cannot expand ~ in a local resource path")?;
        Ok(home.join(relative))
    } else {
        Ok(base.join(reference))
    }
}

fn discover_skills(directory: &Path) -> Result<Vec<(String, PathBuf)>> {
    let directory = directory.canonicalize()?;
    let mut skills = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_mount_segment(&name) || name.starts_with('.') {
            continue;
        }
        let Ok(path) = entry.path().canonicalize() else {
            continue;
        };
        if path.starts_with(&directory) && path.join("SKILL.md").is_file() {
            skills.push((name, path));
        }
    }
    skills.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    Ok(skills)
}

fn native_reference(reference: &str) -> Option<(bool, &str)> {
    reference
        .strip_prefix("file:")
        .map(|path| (false, path))
        .or_else(|| reference.strip_prefix("dir:").map(|path| (true, path)))
}

fn open_native(base: &Path, path: &str, directory: bool, read_only: bool) -> Result<Mount> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err("native mount needs a local path".into());
    }
    let mount = native::NativeMount::open(&local_path(base, path)?, directory, read_only)
        .map_err(|error| format!("cannot mount local path {path:?}: {error}"))?;
    Ok(Mount::Native(Arc::new(mount)))
}

fn validate_mounts(section: &str, mounts: &MountConfig) -> Result<()> {
    for (path, resource) in mounts {
        let canonical = canonical_mount(path);
        let resource = resource.get_ref();
        if !valid_mount(canonical) {
            return Err(format!("{section} has an invalid mount path {path:?}").into());
        }
        if crate::proxy::is_guide_path(canonical) {
            return Err(format!(
                "{section} mount {path:?}: /SKILLS.md is reserved for the built-in SSMCP usage guide"
            )
            .into());
        }
        if canonical == crate::tunnel::PUBLISHERS_DIR
            || canonical
                .strip_prefix(crate::tunnel::PUBLISHERS_DIR)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            return Err(format!(
                "{section} mount {path:?}: /_hosts is reserved for publisher names"
            )
            .into());
        }
        if let Some((_, target)) = native_reference(resource) {
            if target.trim().is_empty() || target.contains('\0') {
                return Err(format!("{section} mount {path:?} needs a local path").into());
            }
        } else if let Some(name) = resource.strip_prefix("resource:") {
            if !valid_mount(name) {
                return Err(
                    format!("{section} mount {path:?} has an invalid resource path").into(),
                );
            }
        } else if skill_mount(canonical) {
            if resource.trim().is_empty() || resource.contains('\0') {
                return Err(format!("{section} mount {path:?} requires a skill directory").into());
            }
        } else if let Some(program) = resource.strip_prefix('!') {
            if program.trim().is_empty()
                || program.contains('\0')
                || Path::new(program).file_name().is_none()
            {
                return Err(
                    format!("{section} mount {path:?} requires an executable after '!'").into(),
                );
            }
        } else if resource != "meta" && !valid_mount(resource_path(resource)) {
            return Err(format!(
                "{section} mount {path:?} must reference a resource path, \"meta\", or an executable such as \"!zrun\""
            ).into());
        }
    }
    Ok(())
}

fn valid_upstream(uri: &Uri) -> bool {
    let loopback = uri.authority().is_some_and(|authority| {
        !authority.as_str().contains('@')
            && matches!(authority.host(), "127.0.0.1" | "[::1]")
            && (authority.as_str() == authority.host()
                || authority.port_u16().is_some_and(|port| port != 0))
    });
    uri.scheme_str() == Some("http") && loopback && uri.query().is_none()
}

impl Config {
    pub(crate) fn load_file_contents(path: &Path, contents: &str) -> Result<Self> {
        let environment = if env::var_os("SSMCP_ENV_LOADED").is_some_and(|value| value == "1") {
            Environment::default()
        } else {
            Environment::load(path.parent().unwrap_or_else(|| Path::new("")))?
        };
        Self::load_contents(path, contents, environment)
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn resolve_publisher(mut self, path: &Path, target: &str) -> Result<(String, Host)> {
        let destination = self.host(target)?.0.to_owned();
        let mut host = self.hosts.remove(&destination).unwrap_or(DEFAULT_HOST);
        if let Some(parent) = path.parent() {
            for file in [&mut host.ca_file, &mut host.lan_token_file]
                .into_iter()
                .flatten()
            {
                *file = parent.join(&*file);
            }
        }
        Ok((destination, host))
    }

    pub(crate) fn load_contents(
        path: &Path,
        contents: &str,
        environment: Environment,
    ) -> Result<Self> {
        let mut config = Self::parse(path, contents)?;
        config.environment = Arc::new(environment);
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        config.base = if parent.is_absolute() {
            parent.to_owned()
        } else {
            env::current_dir()?.join(parent)
        };
        for host in config.hosts.values_mut() {
            for file in [&mut host.ca_file, &mut host.lan_token_file]
                .into_iter()
                .flatten()
            {
                *file = config.base.join(&*file);
            }
        }
        for import in &config.imports {
            let order = import.mount_order();
            match imports::load(
                &config.base,
                std::slice::from_ref(import),
                &config.environment,
            ) {
                Ok(catalog) => {
                    if let Some(order) = order {
                        let source = import.source();
                        config
                            .automatic_mounts
                            .extend(catalog.iter().map(|(path, resource)| AutomaticMount {
                                order,
                                path: path.clone(),
                                source: source.clone(),
                                resource: resource.clone(),
                            }));
                    }
                    config.catalog.extend(catalog);
                }
                Err(error) if order.is_some() => config
                    .import_notices
                    .push(format!("skipping import {}: {error}", import.source(),)),
                Err(error) => return Err(error),
            }
        }
        Ok(config)
    }

    pub(crate) fn parse(path: &Path, contents: &str) -> Result<Self> {
        let config: Self =
            toml::from_str(contents).map_err(|error| format!("{}: {error}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        validate_mounts("[mounts]", &self.mounts)?;
        for resource in self.resources.keys() {
            if !valid_mount(resource) {
                return Err(format!("invalid resource path {resource:?}").into());
            }
        }
        let mut aliases = BTreeSet::new();
        for (destination, host) in &self.hosts {
            if !valid_destination(destination) {
                return Err(format!("invalid destination {destination:?}").into());
            }
            if let Some(alias) = &host.alias
                && (!valid_name(alias) || !aliases.insert(alias))
            {
                return Err(format!("invalid or duplicate host alias {alias:?}").into());
            }
            if host.token_env.is_some() {
                return Err(format!("{destination}: remove token_env and run ssmcp {destination} to authorize publishing in your browser").into());
            }
            if host.lan_token_file.is_some()
                && (host.ca_file.is_none() || !destination.to_ascii_lowercase().ends_with(".local"))
            {
                return Err(format!(
                    "{destination}: lan_token_file requires a .local host and ca_file"
                )
                .into());
            }
            if host.server_port == 0 {
                return Err(format!("{destination} needs a nonzero server_port").into());
            }
            validate_mounts(destination, &host.mounts)?;
        }
        if let Some(background) = &self.background {
            self.host(&background.target)?;
        }
        Ok(())
    }

    pub(crate) fn background_target(&self) -> Option<&str> {
        self.background
            .as_ref()
            .map(|background| background.target.as_str())
    }

    /// Resolve the selected host's mounts in configuration order.
    pub(crate) fn mounts_for(&self, destination: &str, host: &Host) -> Result<MountPlan> {
        let host_section = format!("[hosts.{destination:?}.mounts]");
        let configured = self
            .mounts
            .iter()
            .map(|(path, value)| ("[mounts]", path, value))
            .chain(
                host.mounts
                    .iter()
                    .map(|(path, value)| (host_section.as_str(), path, value)),
            )
            .map(|(section, key, value)| {
                let reference = value.get_ref();
                (
                    value.span().start,
                    canonical_mount(key),
                    format!("{section} {key:?} = {reference:?}"),
                    MountTarget::Reference(reference),
                )
            });
        let automatic = self.automatic_mounts.iter().map(|mount| {
            (
                mount.order,
                mount.path.as_str(),
                mount.source.clone(),
                MountTarget::Imported(&mount.resource),
            )
        });
        let mut mounts: Vec<_> = configured.chain(automatic).collect();
        mounts.sort_unstable_by(|left, right| (left.0, left.1).cmp(&(right.0, right.1)));

        let mut plan = MountPlan {
            notices: self.import_notices.clone(),
            ..MountPlan::default()
        };
        for (_, path, source, target) in mounts {
            if !plan.claim(path, source.clone()) {
                continue;
            }
            let reference = match target {
                MountTarget::Reference(reference) => reference,
                MountTarget::Imported(resource) => {
                    plan.routes
                        .insert(path.to_owned(), Mount::Imported(resource.clone()));
                    continue;
                }
            };
            let mount = self.resolve_mount(path, reference)?;
            if let Mount::Native(native) = &mount {
                if path == "/" && !native.is_directory() {
                    return Err("a native file cannot replace the mount root".into());
                }
                let prefix = if path == "/" {
                    "/".to_owned()
                } else {
                    format!("{path}/")
                };
                let descendant = plan
                    .origins
                    .range(prefix.clone()..)
                    .find(|(key, _)| *key != path);
                if let Some((key, first)) = descendant.filter(|(key, _)| key.starts_with(&prefix)) {
                    plan.conflicts.push(format!(
                        "native mount {path:?} would cover mount path {key:?} already occupied by {first}. Skipping {source}. Use a different mount path."
                    ));
                    plan.origins.remove(path);
                    continue;
                }
            }
            if matches!(mount, Mount::Skills) {
                let location = reference
                    .strip_prefix("resource:")
                    .and_then(|name| self.resources.get(name))
                    .and_then(|resource| resource["path"].as_str())
                    .unwrap_or(reference);
                let directory = local_path(&self.base, location)?;
                let skills = discover_skills(&directory).map_err(|error| {
                    format!(
                        "mount {path:?} cannot scan {}: {error}",
                        directory.display()
                    )
                })?;
                for (name, skill) in skills {
                    let child = format!("{path}/{name}");
                    let generated = format!("{source} (discovered skill {})", skill.display());
                    if plan.claim(&child, generated) {
                        plan.routes.insert(child, Mount::Skill(skill));
                    }
                }
            }
            plan.routes.insert(path.to_owned(), mount);
        }

        let mut directories = BTreeSet::from(["/".to_owned()]);
        for path in plan.routes.keys() {
            directories.extend(
                path.match_indices('/')
                    .skip(1)
                    .map(|(i, _)| path[..i].to_owned()),
            );
        }
        for directory in directories {
            plan.routes.entry(directory).or_insert(Mount::Meta);
        }
        Ok(plan)
    }

    fn cli_mount(&self, program: &str) -> Mount {
        let program = Path::new(program);
        let program = if program
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            self.base.join(program)
        } else {
            program.to_owned()
        };
        Mount::Cli {
            program,
            cwd: self.base.clone(),
        }
    }

    fn resolve_mount(&self, path: &str, reference: &str) -> Result<Mount> {
        if let Some((directory, target)) = native_reference(reference) {
            return open_native(&self.base, target, directory, false);
        }
        if let Some(name) = reference.strip_prefix("resource:") {
            if let Some(resource) = self.resources.get(name) {
                match resource["type"].as_str() {
                    Some(kind @ ("file" | "directory")) => {
                        let target = resource["path"]
                            .as_str()
                            .ok_or("native mount needs a local path")?;
                        let read_only = resource
                            .get("read_only")
                            .map(|value| value.as_bool().ok_or("read_only must be a boolean"))
                            .transpose()?
                            .unwrap_or_default();
                        return open_native(&self.base, target, kind == "directory", read_only);
                    }
                    Some("cli") => {
                        return Ok(self.cli_mount(
                            resource["command"]
                                .as_str()
                                .filter(|value| !value.is_empty())
                                .ok_or("missing CLI command")?,
                        ));
                    }
                    Some("skill") => {
                        return local_path(
                            &self.base,
                            resource["path"]
                                .as_str()
                                .filter(|value| !value.is_empty())
                                .ok_or("missing skill directory")?,
                        )
                        .map(Mount::Skill);
                    }
                    Some("skills") => return Ok(Mount::Skills),
                    _ => {}
                }
            }
        } else {
            if skill_collection(path) {
                return Ok(Mount::Skills);
            }
            if skill_mount(path) {
                return local_path(&self.base, reference).map(Mount::Skill);
            }
            if reference == "meta" {
                return Ok(Mount::Meta);
            }
            if let Some(program) = reference.strip_prefix('!') {
                return Ok(self.cli_mount(program));
            }
        }
        let resource = resource_path(reference);
        let service = if let Some(service) = self.resources.get(resource) {
            Ok(Mount::Imported(Arc::new(imports::Resource::new(
                service.clone(),
                self.base.clone(),
                self.environment.clone(),
            ))))
        } else {
            imports::resolve(&self.catalog, resource)
        };
        service.map_err(|error| format!("mount {path:?} references {resource:?}: {error}").into())
    }

    fn find_host(&self, target: &str) -> Option<(&str, &Host)> {
        self.hosts
            .get_key_value(target)
            .or_else(|| {
                self.hosts
                    .iter()
                    .find(|(_, host)| host.alias.as_deref() == Some(target))
            })
            .map(|(destination, host)| (destination.as_str(), host))
    }

    pub(crate) fn host<'a>(&'a self, target: &'a str) -> Result<(&'a str, &'a Host)> {
        static DIRECT_HOST: Host = DEFAULT_HOST;
        match self.find_host(target) {
            Some(host) => Ok(host),
            None if valid_destination(target) => Ok((target, &DIRECT_HOST)),
            None if target.contains('@') => Err(format!("invalid destination {target:?}").into()),
            None => Err(format!("no configured alias {target:?}").into()),
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) const SYSTEM_PATH: &str = "/etc/ssmcp/config.toml";

pub(crate) fn read_config(file: Option<&Path>) -> Result<(PathBuf, String)> {
    let path = match file {
        Some(path) => path.to_owned(),
        None => default_path()?,
    };
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if file.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
            String::new()
        }
        Err(error) => return Err(format!("{}: {error}", path.display()).into()),
    };
    Ok((path, contents))
}

pub(crate) fn default_path() -> Result<PathBuf> {
    if let Some(path) = env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path).join("ssmcp/config.toml"));
    }
    let home = home_dir().ok_or("cannot determine the config directory; use -F FILE")?;
    Ok(home.join(".config/ssmcp/config.toml"))
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::{Config, Mount};

    fn url(mount: &Mount) -> &str {
        match mount.resolve().unwrap() {
            Mount::Http { uri, .. } => uri.path(),
            _ => panic!("expected an HTTP mount"),
        }
    }

    #[test]
    fn built_in_guide_paths_are_reserved() {
        for path in ["/SKILLS.md", "/SKILLS.md/", "/SKILLS.md/child"] {
            let config: Config =
                toml::from_str(&format!("[mounts]\n{path:?} = \"meta\"\n")).unwrap();
            assert!(
                config
                    .validate()
                    .unwrap_err()
                    .to_string()
                    .contains("reserved")
            );
        }
        let config: Config = toml::from_str("[mounts]\n\"/SKILLS.md-extra\" = \"meta\"\n").unwrap();
        config.validate().unwrap();
        let mut plan = super::MountPlan::default();
        assert!(!plan.claim("/SKILLS.md", "automatic import".into()));
        assert!(!plan.claim("/SKILLS.md/child", "automatic import".into()));
        assert!(plan.claim("/SKILLS.md-extra", "automatic import".into()));
    }

    #[test]
    fn alias_and_destination_resolve_to_the_same_mounts() {
        let config: Config = toml::from_str(
            r#"
[hosts."alice@server"]
alias = "dev"
[hosts."alice@server".mounts]
"/notes" = "/notes"
[resources."/notes"]
url = "http://127.0.0.1:4100/mcp"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (destination, by_alias) = config.host("dev").unwrap();
        let (_, by_name) = config.host("alice@server").unwrap();
        assert_eq!(destination, "alice@server");
        assert!(std::ptr::eq(by_alias, by_name));
        assert!(config.host("unknown").is_err());
    }

    #[test]
    fn each_host_inherits_shared_mounts_and_keeps_the_first_claim() {
        let config: Config = toml::from_str(
            r#"
[resources."/local-notes"]
url = "http://127.0.0.1:4100/local"
[resources."/remote-notes"]
url = "http://127.0.0.1:4100/remote"
[resources."/shared"]
url = "http://127.0.0.1:4200/shared"

[mounts]
"/notes" = "/local-notes"
"/shared" = "/shared"

[hosts."alice@local"]

[hosts."alice@remote"]
[hosts."alice@remote".mounts]
"/notes" = "resource:/remote-notes"
"/remote" = "/remote-notes"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (_, local) = config.host("alice@local").unwrap();
        let (_, remote) = config.host("alice@remote").unwrap();
        let (destination, direct) = config.host("alice@unconfigured").unwrap();
        assert_eq!(destination, "alice@unconfigured");
        assert_eq!(direct.server_port, 443);
        assert!(direct.token_env.is_none());
        let direct = config.mounts_for(destination, direct).unwrap().routes;
        assert_eq!(url(&direct["/notes"]), "/local");
        assert!(!direct.contains_key("/remote"));
        let local = config.mounts_for("alice@local", local).unwrap().routes;
        let plan = config.mounts_for("alice@remote", remote).unwrap();
        assert_eq!(plan.conflicts.len(), 1);
        assert!(plan.conflicts[0].contains(r#"[mounts] "/notes" = "/local-notes""#));
        assert!(
            plan.conflicts[0]
                .contains(r#"[hosts."alice@remote".mounts] "/notes" = "resource:/remote-notes""#)
        );
        let remote = plan.routes;
        assert_eq!(url(&local["/notes"]), "/local");
        assert_eq!(url(&remote["/notes"]), "/local");
        assert_eq!(url(&remote["/shared"]), url(&local["/shared"]));
        assert_eq!(url(&remote["/remote"]), "/remote");
        assert!(!local.contains_key("/remote"));
    }

    #[test]
    fn canonical_paths_use_source_order() {
        let config: Config = toml::from_str(
            r#"
[hosts."alice@server".mounts]
"/notes/" = "meta"
[mounts]
"/notes" = "!printf"
[hosts."bob@server".mounts]
"/notes/" = "!ignored"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (name, host) = config.host("alice@server").unwrap();
        let plan = config.mounts_for(name, host).unwrap();
        assert!(matches!(plan.routes["/notes"], Mount::Meta));
        assert!(plan.conflicts[0].contains(r#""/notes/" = "meta""#));
        let (name, host) = config.host("bob@server").unwrap();
        let plan = config.mounts_for(name, host).unwrap();
        assert!(matches!(plan.routes["/notes"], Mount::Cli { .. }));
    }

    #[test]
    fn ambiguous_aliases_and_nonlocal_upstreams_are_rejected() {
        let input = r#"
[hosts."alice@server"]
alias = "dev"
[hosts."alice@server".mounts]
"/" = "/notes"
[hosts."bob@server"]
alias = "dev"
[hosts."bob@server".mounts]
"/" = "/notes"
[resources."/notes"]
url = "http://127.0.0.1:4100/mcp"
"#;
        let duplicate: Config = toml::from_str(input).unwrap();
        assert!(
            duplicate
                .validate()
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );

        let external = input.replace("127.0.0.1:4100", "10.0.0.1:4100");
        let external: Config = toml::from_str(&external).unwrap();
        let (_, host) = external.host("alice@server").unwrap();
        let plan = external.mounts_for("alice@server", host).unwrap();
        let Err(error) = plan.routes["/"].resolve() else {
            panic!("expected a non-loopback resource to be rejected");
        };
        assert!(error.to_string().contains("loopback"));
    }
}
