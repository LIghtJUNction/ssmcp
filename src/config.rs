#[cfg(target_os = "linux")]
pub(crate) mod editor;
pub(crate) mod environment;
mod imports;
pub(crate) mod native;
pub(crate) mod sources;
#[cfg(target_os = "linux")]
pub(crate) mod system;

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
    #[serde(skip)]
    origins: BTreeMap<Vec<String>, PathBuf>,
    background: Option<Background>,
    mcpfs: Option<Mcpfs>,
    publisher_name: Option<String>,
    #[serde(skip, default = "default_host")]
    default_host: Host,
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
    target: Option<String>,
    targets: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mcpfs {
    directory: PathBuf,
    target: Option<String>,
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

fn default_host() -> Host {
    DEFAULT_HOST
}

type MountConfig = BTreeMap<String, toml::Spanned<MountSpec>>;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MountSpec {
    Reference(String),
    Options(MountOptions),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MountOptions {
    resource: String,
    #[serde(default)]
    read_only: bool,
}

impl MountSpec {
    fn resource(&self) -> &str {
        match self {
            Self::Reference(resource) => resource,
            Self::Options(options) => &options.resource,
        }
    }

    fn read_only(&self) -> bool {
        matches!(self, Self::Options(options) if options.read_only)
    }
}
pub(crate) type Mounts = BTreeMap<String, Mount>;

struct AutomaticMount {
    order: usize,
    path: String,
    source: String,
    resource: Arc<imports::Resource>,
}

enum MountTarget<'a> {
    Reference(&'a MountSpec),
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
        if reserved_mount(path) {
            self.conflicts.push(format!(
                "mount path {path:?} is reserved for receiver namespaces. Skipping {source}."
            ));
            return false;
        }
        let ancestor = path.match_indices('/').rev().find_map(|(end, _)| {
            let parent = if end == 0 { "/" } else { &path[..end] };
            (parent != path
                && matches!(
                    self.routes.get(parent).map(Mount::unrestricted),
                    Some(Mount::Native(_))
                ))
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
    ReadOnly(Arc<Mount>),
}

impl Mount {
    pub(crate) fn unrestricted(&self) -> &Self {
        match self {
            Self::ReadOnly(mount) => mount.unrestricted(),
            _ => self,
        }
    }

    pub(crate) fn is_meta(&self) -> bool {
        matches!(
            self.unrestricted(),
            Self::Meta | Self::Skills | Self::Native(_)
        )
    }

    pub(crate) fn read_only(&self) -> bool {
        match self {
            Self::ReadOnly(_) => true,
            Self::Native(mount) => mount.read_only(),
            _ => false,
        }
    }

    fn with_read_only(self) -> Self {
        if self.read_only() {
            self
        } else {
            Self::ReadOnly(Arc::new(self))
        }
    }

    pub(crate) fn resolve(&self) -> Result<&Self> {
        match self.unrestricted() {
            Self::Imported(resource) => resource.resolve(),
            mount => Ok(mount),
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
        .or_else(|| {
            reference
                .strip_prefix("directory:")
                .map(|path| (true, path))
        })
}

fn open_native(base: &Path, path: &str, directory: bool, read_only: bool) -> Result<Mount> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err("native mount needs a local path".into());
    }
    let mount = native::NativeMount::open(&local_path(base, path)?, directory, read_only)
        .map_err(|error| format!("cannot mount local path {path:?}: {error}"))?;
    Ok(Mount::Native(Arc::new(mount)))
}

fn reserved_mount(path: &str) -> bool {
    ["/_hosts", "/_host", "/_users", "/_"]
        .iter()
        .any(|reserved| {
            path == *reserved
                || path
                    .strip_prefix(*reserved)
                    .is_some_and(|tail| tail.starts_with('/'))
        })
}

fn validate_mounts(section: &str, mounts: &MountConfig) -> Result<()> {
    for (path, resource) in mounts {
        let canonical = canonical_mount(path);
        let resource = resource.get_ref().resource();
        if !valid_mount(canonical) {
            return Err(format!("{section} has an invalid mount path {path:?}").into());
        }
        if crate::proxy::is_guide_path(canonical) {
            return Err(format!(
                "{section} mount {path:?}: /SKILLS.md is reserved for the built-in SSMCP usage guide"
            )
            .into());
        }
        if reserved_mount(canonical) {
            return Err(
                format!("{section} mount {path:?} is reserved for receiver namespaces").into(),
            );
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
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn resolve_publisher(mut self, path: &Path, target: &str) -> Result<(String, Host)> {
        let destination = self.host(target)?.0.to_owned();
        let mut host = self.hosts.remove(&destination).unwrap_or(self.default_host);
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

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn load_contents(
        path: &Path,
        contents: &str,
        environment: Environment,
    ) -> Result<Self> {
        Self::prepare(path, Self::parse(path, contents)?, environment)
    }

    pub(crate) fn load_file_snapshot(path: &Path, snapshot: &sources::Snapshot) -> Result<Self> {
        let environment = if env::var_os("SSMCP_ENV_LOADED").is_some_and(|value| value == "1") {
            Environment::default()
        } else {
            Environment::load(path.parent().unwrap_or_else(|| Path::new("")))?
        };
        Self::load_snapshot(path, snapshot, environment)
    }

    pub(crate) fn load_snapshot(
        path: &Path,
        snapshot: &sources::Snapshot,
        environment: Environment,
    ) -> Result<Self> {
        Self::prepare(path, Self::parse_snapshot(path, snapshot)?, environment)
    }

    pub(crate) fn parse_snapshot(path: &Path, snapshot: &sources::Snapshot) -> Result<Self> {
        snapshot.parse(path)
    }

    #[cfg(any(test, target_os = "linux", target_os = "android"))]
    pub(crate) fn parse_with_dropins(path: &Path, contents: &str) -> Result<Self> {
        Self::parse_snapshot(path, &sources::Snapshot::with_main(path, contents)?)
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn publisher_name(&self) -> Option<&str> {
        self.publisher_name.as_deref()
    }

    fn prepare(path: &Path, mut config: Self, environment: Environment) -> Result<Self> {
        config.environment = Arc::new(environment);
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        config.base = if parent.is_absolute() {
            parent.to_owned()
        } else {
            env::current_dir()?.join(parent)
        };
        if let Some(mcpfs) = &mut config.mcpfs {
            mcpfs.directory = local_path(
                &config.base,
                mcpfs
                    .directory
                    .to_str()
                    .ok_or("mcpfs directory must be UTF-8")?,
            )?;
        }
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

    #[cfg(test)]
    pub(crate) fn parse(path: &Path, contents: &str) -> Result<Self> {
        let config: Self =
            toml::from_str(contents).map_err(|error| format!("{}: {error}", path.display()))?;
        config.finish()
    }

    fn finish(mut self) -> Result<Self> {
        let config = &mut self;
        config.default_host.publisher_name = config.publisher_name.clone();
        for host in config.hosts.values_mut() {
            if host.publisher_name.is_none() {
                host.publisher_name = config.publisher_name.clone();
            }
        }
        config.validate()?;
        Ok(self)
    }

    fn validate(&self) -> Result<()> {
        if let Some(mcpfs) = &self.mcpfs {
            if !cfg!(target_os = "linux") {
                return Err("local mcpfs mounts require Linux and FUSE 3".into());
            }
            if mcpfs.directory.as_os_str().is_empty()
                || mcpfs.directory.to_string_lossy().contains('\0')
            {
                return Err("[mcpfs].directory must be a nonempty local path".into());
            }
            if let Some(target) = &mcpfs.target {
                let (destination, _) = self.host(target)?;
                let targets = self.background_targets();
                if !targets.is_empty()
                    && !targets
                        .iter()
                        .any(|target| self.host(target).is_ok_and(|(name, _)| name == destination))
                {
                    return Err("[mcpfs].target must be one of the background destinations".into());
                }
            } else if self.background_targets().len() > 1 {
                return Err(
                    "set [mcpfs].target when publishing to multiple background destinations".into(),
                );
            }
        }
        if self
            .publisher_name
            .as_deref()
            .is_some_and(|name| !valid_publisher(name))
        {
            return Err("publisher_name must be 1-64 ASCII letters, digits, dots, underscores or hyphens, start with a letter, digit or underscore, and must not be default".into());
        }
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
            if host
                .publisher_name
                .as_deref()
                .is_some_and(|name| !valid_publisher(name))
            {
                return Err(format!(
                    "{destination}: invalid publisher_name; choose a name other than default"
                )
                .into());
            }
            validate_mounts(destination, &host.mounts)?;
        }
        if let Some(background) = &self.background {
            if background.target.is_some() == background.targets.is_some() {
                return Err("[background] requires exactly one of target or targets".into());
            }
            let targets = self.background_targets();
            if targets.is_empty() {
                return Err("[background].targets must contain at least one destination".into());
            }
            let mut destinations = BTreeSet::new();
            for target in targets {
                let (destination, _) = self.host(target)?;
                if !destinations.insert(destination) {
                    return Err(format!("duplicate background destination {destination:?}").into());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn background_target(&self) -> Option<&str> {
        let targets = self.background_targets();
        (targets.len() == 1).then(|| targets[0])
    }

    pub(crate) fn mcpfs_directory(&self, destination: &str) -> Result<Option<PathBuf>> {
        let Some(mcpfs) = &self.mcpfs else {
            return Ok(None);
        };
        if let Some(target) = &mcpfs.target
            && self.host(target)?.0 != destination
        {
            return Ok(None);
        }
        Ok(Some(mcpfs.directory.clone()))
    }

    pub(crate) fn background_targets(&self) -> Vec<&str> {
        let Some(background) = &self.background else {
            return Vec::new();
        };
        match &background.targets {
            Some(targets) => targets.iter().map(String::as_str).collect(),
            None => background.target.iter().map(String::as_str).collect(),
        }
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
                let declaration = value.get_ref();
                let reference = declaration.resource();
                (
                    value.span().start,
                    canonical_mount(key),
                    format!("{section} {key:?} = {reference:?}"),
                    MountTarget::Reference(declaration),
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
            let declaration = match target {
                MountTarget::Reference(declaration) => declaration,
                MountTarget::Imported(resource) => {
                    plan.routes
                        .insert(path.to_owned(), Mount::Imported(resource.clone()));
                    continue;
                }
            };
            let reference = declaration.resource();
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
            plan.routes.insert(
                path.to_owned(),
                if declaration.read_only() {
                    mount.with_read_only()
                } else {
                    mount
                },
            );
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
        let read_only: Vec<_> = plan
            .routes
            .iter()
            .filter(|(_, mount)| mount.read_only())
            .map(|(path, _)| path.clone())
            .collect();
        for (path, mount) in &mut plan.routes {
            if read_only.iter().any(|parent| {
                parent == "/"
                    || parent == path
                    || path
                        .strip_prefix(parent.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
            }) {
                *mount = mount.clone().with_read_only();
            }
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
        match self.find_host(target) {
            Some(host) => Ok(host),
            None if valid_destination(target) => Ok((target, &self.default_host)),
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

    #[test]
    fn mount_options_preserve_strings_and_inherit_read_only() {
        let config: Config = toml::from_str(
            r#"
[mounts]
"/safe" = { resource = "meta", read_only = true }
"/safe/tool" = { resource = "!printf", read_only = false }
"/unsafe" = "!printf"
[hosts."alice@server"]
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (name, host) = config.host("alice@server").unwrap();
        let routes = config.mounts_for(name, host).unwrap().routes;
        assert!(routes["/safe"].is_meta());
        assert!(routes["/safe"].read_only());
        assert!(routes["/safe/tool"].read_only());
        assert!(matches!(
            routes["/safe/tool"].resolve().unwrap(),
            Mount::Cli { .. }
        ));
        assert!(!routes["/unsafe"].read_only());
    }

    #[test]
    fn mount_options_reject_missing_and_misspelled_fields() {
        for value in [
            r#"{ read_only = true }"#,
            r#"{ resource = "meta", read_only = "true" }"#,
            r#"{ resource = "meta", readonly = true }"#,
        ] {
            assert!(toml::from_str::<Config>(&format!("[mounts]\n\"/safe\" = {value}\n")).is_err());
        }
    }

    #[test]
    fn receiver_namespaces_cannot_be_mounted_or_imported() {
        for path in [
            "/_hosts",
            "/_host",
            "/_users",
            "/_",
            "/_users/alice",
            "/_/actions",
        ] {
            let config: Config =
                toml::from_str(&format!("[mounts]\n{path:?} = \"meta\"\n")).unwrap();
            assert!(config.validate().is_err(), "{path}");
            let mut plan = super::MountPlan::default();
            assert!(!plan.claim(path, "automatic import".into()));
        }
        assert!(!super::reserved_mount("/_users-not-reserved"));
    }

    #[test]
    fn background_targets_preserve_legacy_and_list_order() {
        let path = std::path::Path::new("config.toml");
        let empty = Config::parse(path, "").unwrap();
        assert!(empty.background_targets().is_empty());
        assert_eq!(empty.background_target(), None);
        for input in [
            "[background]\ntarget = 'alice@one.example'\n",
            "[background]\ntargets = ['alice@one.example']\n",
        ] {
            let config = Config::parse(path, input).unwrap();
            assert_eq!(config.background_targets(), ["alice@one.example"]);
            assert_eq!(config.background_target(), Some("alice@one.example"));
        }
        let config = Config::parse(
            path,
            r#"
[background]
targets = ["second", "alice@one.example"]
[hosts."bob@two.example"]
alias = "second"
"#,
        )
        .unwrap();
        assert_eq!(config.background_targets(), ["second", "alice@one.example"]);
        assert_eq!(config.background_target(), None);
        assert_eq!(config.host("second").unwrap().0, "bob@two.example");
    }

    #[test]
    fn background_rejects_conflicting_missing_and_empty_targets() {
        let path = std::path::Path::new("config.toml");
        for input in [
            "[background]\n",
            "[background]\ntarget = 'alice@one.example'\ntargets = ['bob@two.example']\n",
            "[background]\ntargets = []\n",
            "[background]\ntarget = ''\n",
            "[background]\ntargets = ['alice@one.example', '']\n",
            "[background]\ntargets = ['missing-alias']\n",
            "[background]\ntargets = ['alice@one.example', 7]\n",
        ] {
            assert!(Config::parse(path, input).is_err(), "accepted {input}");
        }
    }

    #[test]
    fn background_rejects_duplicate_resolved_destinations() {
        let path = std::path::Path::new("config.toml");
        for targets in [
            r#"["alice@one.example", "alice@one.example"]"#,
            r#"["phone", "alice@one.example"]"#,
            r#"["alice@one.example", "phone"]"#,
        ] {
            let input = format!(
                "[background]\ntargets = {targets}\n[hosts.\"alice@one.example\"]\nalias = 'phone'\n"
            );
            let error = Config::parse(path, &input).err().expect("duplicate target");
            assert!(
                error
                    .to_string()
                    .contains("duplicate background destination")
            );
        }
        let config = Config::parse(
            path,
            "[background]\ntargets = ['alice@one.example', 'bob@one.example']\n",
        )
        .unwrap();
        assert_eq!(config.background_targets().len(), 2);
    }

    #[test]
    fn publisher_name_inherits_for_configured_and_direct_hosts() {
        let path = std::path::Path::new("config.toml");
        let config = Config::parse(
            path,
            r#"
publisher_name = "pixel-9"
[hosts."alice@one.example"]
alias = "phone"
[hosts."alice@two.example"]
publisher_name = "custom-phone"
"#,
        )
        .unwrap();
        for target in ["phone", "alice@one.example", "alice@direct.example"] {
            assert_eq!(
                config.host(target).unwrap().1.publisher_name.as_deref(),
                Some("pixel-9")
            );
        }
        assert_eq!(
            config
                .host("alice@two.example")
                .unwrap()
                .1
                .publisher_name
                .as_deref(),
            Some("custom-phone")
        );
        let unnamed = Config::parse(path, "[hosts.\"alice@one.example\"]\n").unwrap();
        assert!(
            unnamed
                .host("alice@one.example")
                .unwrap()
                .1
                .publisher_name
                .is_none()
        );
        assert!(
            unnamed
                .host("alice@direct.example")
                .unwrap()
                .1
                .publisher_name
                .is_none()
        );
    }

    #[test]
    fn publisher_name_validation_applies_globally_and_per_host() {
        let path = std::path::Path::new("config.toml");
        for name in [
            String::new(),
            "default".into(),
            "-phone".into(),
            ".phone".into(),
            "my phone".into(),
            "my/phone".into(),
            "手机".into(),
            "a".repeat(65),
        ] {
            for prefix in ["", "[hosts.\"alice@one.example\"]\n"] {
                let input = format!("{prefix}publisher_name = {name:?}\n");
                assert!(Config::parse(path, &input).is_err(), "accepted {input}");
            }
        }
        for name in [
            "Pixel_9-Pro.test".to_owned(),
            "_phone".into(),
            "a".repeat(64),
        ] {
            let input = format!("publisher_name = {name:?}\n");
            Config::parse(path, &input).unwrap();
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod mcpfs_tests;
