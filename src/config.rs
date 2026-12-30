pub(crate) mod commands;
pub(crate) mod editor;
pub(crate) mod environment;
mod imports;
pub(crate) mod native;
pub(crate) mod plugin;
mod plugin_wasm;
pub(crate) mod sources;
#[cfg(target_os = "linux")]
pub(crate) mod system;
mod validation;
#[allow(unused_imports)]
pub(crate) use validation::normalize_prefix;

pub(crate) use validation::{
    HOSTNAME_PUBLISHER, canonical_mount, reserved_mount, split_destination, valid_destination,
    valid_mount, valid_name, valid_publisher, valid_publisher_setting,
};
use validation::{https_port, valid_upstream};

use axum::http::{HeaderMap, Uri};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::Result;
use environment::Environment;

#[derive(Deserialize)]
pub(crate) struct Config {
    #[serde(skip)]
    origins: BTreeMap<Vec<String>, PathBuf>,
    pub(crate) windows_terminal: Option<WindowsTerminal>,
    background: Option<Background>,
    #[serde(default)]
    transfer: Transfer,
    #[serde(default)]
    routing: Routing,
    local: Option<Local>,
    mcpfs: Option<Mcpfs>,
    prefix: Option<String>,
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

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WindowsTerminal {
    pub(crate) cmd: bool,
    pub(crate) powershell: bool,
}

#[derive(Deserialize)]
struct Background {
    target: Option<String>,
    targets: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Local {
    pub(crate) listen: Option<SocketAddr>,
    pub(crate) unix: Option<PathBuf>,
    pub(crate) unix_mode: Option<String>,
    pub(crate) token_env: Option<String>,
    pub(crate) target: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mcpfs {
    directory: PathBuf,
    target: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Host {
    #[serde(skip)]
    pub(crate) transfer: Transfer,
    #[serde(default)]
    alias: Option<String>,
    pub(crate) token_env: Option<String>,
    pub(crate) lan_token_file: Option<PathBuf>,
    pub(crate) consumer_profile: Option<String>,
    #[serde(rename = "publisher")]
    _legacy_publisher: Option<serde::de::IgnoredAny>,
    pub(crate) prefix: Option<String>,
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Compression {
    Auto,
    Off,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Transfer {
    pub(crate) compression: Compression,
    pub(crate) streaming_sha256: bool,
}

impl Transfer {
    const DEFAULT: Self = Self {
        compression: Compression::Auto,
        streaming_sha256: true,
    };
}

impl Default for Transfer {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Routing {
    prefer_lan: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self { prefer_lan: true }
    }
}

const DEFAULT_HOST: Host = Host {
    transfer: Transfer::DEFAULT,
    alias: None,
    token_env: None,
    lan_token_file: None,
    consumer_profile: None,
    _legacy_publisher: None,
    prefix: None,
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
    #[serde(default)]
    source: String,
    mode: Option<ModeSpec>,
    temporary: Option<native::TemporaryFile>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ModeSpec {
    Octal(String),
    Integer(u16),
}

impl ModeSpec {
    fn bits(&self) -> Result<u16> {
        let mode = match self {
            Self::Integer(mode) => *mode,
            Self::Octal(mode)
                if (3..=4).contains(&mode.len())
                    && mode.bytes().all(|digit| (b'0'..=b'7').contains(&digit)) =>
            {
                u16::from_str_radix(mode, 8)?
            }
            _ => {
                return Err(
                    "mode must be an octal string such as 0750 or a TOML 0o750 integer".into(),
                );
            }
        };
        if mode > 0o777 {
            return Err(
                "mode must contain only user, group and other rwx bits (0000..0777)".into(),
            );
        }
        Ok(mode)
    }
}

impl MountSpec {
    fn temporary(&self) -> Option<native::TemporaryFile> {
        match self {
            Self::Options(options) => options.temporary,
            Self::Reference(_) => None,
        }
    }
    fn resource(&self) -> &str {
        match self {
            Self::Reference(source) => source,
            Self::Options(options) => &options.source,
        }
    }

    fn mode(&self) -> Result<u16> {
        match self {
            Self::Options(options) => options.mode.as_ref().map_or(Ok(0o777), ModeSpec::bits),
            Self::Reference(_) => Ok(0o777),
        }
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
    Directory,
    Http { uri: Uri, headers: HeaderMap },
    Stdio(Stdio),
    Imported(Arc<imports::Resource>),
    Native(Arc<native::NativeMount>),
    Network(Arc<crate::network::Policy>),
    Mode { mount: Arc<Mount>, mode: u16 },
}

impl Mount {
    pub(crate) fn unrestricted(&self) -> &Self {
        match self {
            Self::Mode { mount, .. } => mount.unrestricted(),
            _ => self,
        }
    }

    /// Export ceiling. A directory's bits apply to that directory, not its children.
    pub(crate) fn mode(&self) -> u16 {
        match self {
            Self::Mode { mount, mode } => mount.mode() & mode,
            _ => 0o777,
        }
    }

    pub(crate) fn with_mode(self, mode: u16) -> Self {
        Self::Mode {
            mount: Arc::new(self),
            mode: mode & 0o777,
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

fn local_path(base: &Path, reference: &str) -> Result<PathBuf> {
    if let Ok(relative) = Path::new(reference).strip_prefix("~") {
        let home = home_dir().ok_or("cannot expand ~ in a local resource path")?;
        Ok(home.join(relative))
    } else {
        Ok(base.join(reference))
    }
}

fn open_native(base: &Path, path: &str) -> Result<Mount> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err("native mount needs a local path".into());
    }
    let mount = native::NativeMount::open_auto(&local_path(base, path)?)
        .map_err(|error| format!("cannot mount local path {path:?}: {error}"))?;
    Ok(Mount::Native(Arc::new(mount)))
}

fn validate_mounts(section: &str, mounts: &MountConfig) -> Result<()> {
    for (path, resource) in mounts {
        let canonical = canonical_mount(path);
        let resource = resource.get_ref().resource();
        if !valid_mount(canonical) {
            return Err(format!("{section} has an invalid mount path {path:?}").into());
        }
        if reserved_mount(canonical) {
            return Err(
                format!("{section} mount {path:?} is reserved for receiver namespaces").into(),
            );
        }
        if resource.contains('\0') {
            return Err(format!("{section} mount {path:?} has an invalid source").into());
        }
        if let Some(name) = resource.strip_prefix("resource:")
            && !valid_mount(name)
        {
            return Err(format!("{section} mount {path:?} has an invalid resource path").into());
        }
        let spec = mounts[path].get_ref();
        let mode = spec.mode()?;
        if spec.temporary().is_some()
            && (!Path::new(resource).is_absolute() || mode != 0o400 || !cfg!(unix))
        {
            return Err(
                "temporary mounts require an absolute native file and mode 0400 on Unix".into(),
            );
        }
    }
    Ok(())
}

impl Config {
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
        if let Some(local) = &mut config.local
            && let Some(unix) = &mut local.unix
        {
            *unix = local_path(
                &config.base,
                unix.to_str().ok_or("[local].unix path must be UTF-8")?,
            )?;
        }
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

    /// Parse a complete in-memory document. TOML diagnostics normally
    /// include a line of input, which may contain private settings.
    pub(crate) fn parse(path: &Path, contents: &str) -> Result<Self> {
        let warnings = collect_unknown_field_warnings(path, contents);
        let config: Self =
            toml::from_str(contents).map_err(|e| document_error(path, contents, e.span()))?;
        for warning in warnings {
            eprintln!("ssmcp: warning: {warning}");
        }
        config.finish()
    }

    fn finish(mut self) -> Result<Self> {
        let config = &mut self;
        if let Some(prefix) = config.prefix.take() {
            let normalized = validation::normalize_prefix(&prefix)?;
            config.publisher_name = Some(normalized.clone());
            config.prefix = Some(normalized);
        }
        config.default_host.prefix = config.prefix.clone();
        config.default_host.publisher_name = config.publisher_name.clone();
        config.default_host.transfer = config.transfer;
        for host in config.hosts.values_mut() {
            host.transfer = config.transfer;
            if let Some(prefix) = host.prefix.take() {
                let normalized = validation::normalize_prefix(&prefix)?;
                host.publisher_name = Some(normalized.clone());
                host.prefix = Some(normalized);
            } else if host.publisher_name.is_none() {
                host.publisher_name = config.publisher_name.clone();
            }
        }
        config.validate()?;
        Ok(self)
    }

    fn validate(&self) -> Result<()> {
        if let Some(local) = &self.local {
            if local.listen.is_none() && local.unix.is_none() {
                return Err("[local] requires listen and/or unix".into());
            }
            if let Some(unix) = &local.unix {
                if !cfg!(unix) {
                    return Err("[local].unix requires a Unix operating system".into());
                }
                if unix.as_os_str().is_empty() || unix.to_string_lossy().contains('\0') {
                    return Err("[local].unix must be a nonempty local path".into());
                }
            }
            if let Some(mode) = &local.unix_mode {
                if local.unix.is_none() {
                    return Err("[local].unix_mode requires [local].unix".into());
                }
                crate::client::local::parse_unix_mode(mode)?;
            }
            if let Some(addr) = local.listen
                && !addr.ip().is_loopback()
                && local.token_env.is_none()
            {
                return Err(
                    "[local].token_env is required when [local].listen is not a loopback address"
                        .into(),
                );
            }
            if let Some(token_env) = &local.token_env
                && !environment::valid_name(token_env)
            {
                return Err(format!("invalid [local].token_env name {token_env:?}").into());
            }
            if let Some(target) = &local.target {
                self.host(target)?;
            }
        }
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
            .is_some_and(|name| !valid_publisher_setting(name))
        {
            return Err("publisher_name must be ${HOSTNAME} or 1-64 ASCII letters, digits, dots, underscores or hyphens, start with a letter, digit or underscore, and must not be default".into());
        }
        validate_mounts("[mounts]", &self.mounts)?;
        for (resource, declaration) in &self.resources {
            if !valid_mount(resource) {
                return Err(format!("invalid resource path {resource:?}").into());
            }
            if declaration["type"].as_str().is_some_and(|kind| {
                matches!(kind, "cli" | "skill" | "skills" | "file" | "directory")
            }) {
                return Err(format!(
                    "resource {resource:?}: mount its local path directly with source and mode"
                )
                .into());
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
            if let Some(profile) = &host.consumer_profile
                && (profile.len() > 64 || !valid_name(profile) || host.lan_token_file.is_some())
            {
                return Err(format!("{destination}: consumer_profile must be a 1-64 character local OAuth profile, unavailable for LAN tokens").into());
            }
            if host.server_port == 0 {
                return Err(format!("{destination} needs a nonzero server_port").into());
            }
            if host
                .publisher_name
                .as_deref()
                .is_some_and(|name| !valid_publisher_setting(name))
            {
                return Err(format!(
                    "{destination}: invalid publisher_name; use ${{HOSTNAME}} or choose a name other than default"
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

    pub(crate) fn local(&self) -> Option<&Local> {
        self.local.as_ref()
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

    pub(crate) fn prefer_lan_route(&self) -> bool {
        self.routing.prefer_lan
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

    /// Resolve local mounts without authorization, publishing or network IO.
    pub(crate) fn local_mounts(&self, target: Option<&str>) -> Result<MountPlan> {
        match target {
            Some(target) => {
                let (destination, host) = self.host(target)?;
                self.mounts_for(destination, host)
            }
            None => self.mounts_for("", &DEFAULT_HOST),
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
            // A missing/replaced/expired temporary source must not break the
            // rest of the device's configuration or reserve another mount.
            let temporary = match target {
                MountTarget::Reference(spec) => spec.temporary().map(|identity| {
                    native::NativeMount::open_temporary(Path::new(spec.resource()), identity)
                }),
                _ => None,
            };
            if temporary.as_ref().is_some_and(|result| result.is_err()) {
                continue;
            }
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
            let mount = match temporary {
                Some(Ok(native)) => Mount::Native(Arc::new(native)),
                _ => self.resolve_mount(path, reference)?,
            };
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
            if path == "/$$skills" && matches!(&mount, Mount::Native(dir) if dir.is_directory()) {
                plan.notices.push(format!(
                    "{source} publishes a local directory separately from the relay's /_skills. Remove this mount from the configuration if it is no longer needed."
                ));
            }
            let mode = declaration.mode()?;
            plan.routes.insert(
                path.to_owned(),
                if mode == 0o777 {
                    mount
                } else {
                    mount.with_mode(mode)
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
            plan.routes.entry(directory).or_insert(Mount::Directory);
        }
        Ok(plan)
    }

    fn resolve_mount(&self, path: &str, reference: &str) -> Result<Mount> {
        if reference.is_empty() {
            return Ok(Mount::Directory);
        }
        let Some(resource) = reference.strip_prefix("resource:") else {
            return open_native(&self.base, reference);
        };
        if let Some(service) = self.resources.get(resource) {
            if service["type"].as_str() == Some("network") {
                if path != crate::network::PATH {
                    return Err("network resources must be mounted at /network".into());
                }
                return crate::network::Policy::parse(service.clone())
                    .map(|policy| Mount::Network(Arc::new(policy)));
            }
            if service["type"].as_str().is_some_and(|kind| {
                matches!(kind, "cli" | "skill" | "skills" | "file" | "directory")
            }) {
                return Err(format!(
                    "resource {resource:?}: mount its local path directly with source and mode"
                )
                .into());
            }
            return Ok(Mount::Imported(Arc::new(imports::Resource::new(
                service.clone(),
                self.base.clone(),
                self.environment.clone(),
            ))));
        }
        if self.catalog.contains_key(resource) {
            return imports::resolve(&self.catalog, resource);
        }
        Err(format!("mount {path:?} references unknown resource {resource:?}").into())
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

fn collect_unknown_field_warnings(path: &Path, contents: &str) -> Vec<String> {
    const CONFIG_KEYS: &[&str] = &[
        "windows_terminal",
        "background",
        "transfer",
        "routing",
        "local",
        "mcpfs",
        "prefix",
        "publisher_name",
        "imports",
        "resources",
        "mounts",
        "hosts",
    ];
    const BACKGROUND_KEYS: &[&str] = &["target", "targets"];
    const HOST_KEYS: &[&str] = &[
        "alias",
        "token_env",
        "lan_token_file",
        "consumer_profile",
        "publisher",
        "prefix",
        "publisher_name",
        "tunnel_connect",
        "server_port",
        "ca_file",
        "mounts",
    ];
    let Ok(value) = toml::from_str::<toml::Value>(contents) else {
        return Vec::new();
    };
    let Some(table) = value.as_table() else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for key in table.keys() {
        if !CONFIG_KEYS.contains(&key.as_str()) {
            warnings.push(format!(
                "{}: ignoring unknown config field `{key}`",
                path.display()
            ));
        }
    }
    if let Some(bg) = table.get("background").and_then(toml::Value::as_table) {
        for key in bg.keys() {
            if !BACKGROUND_KEYS.contains(&key.as_str()) {
                warnings.push(format!(
                    "{}: ignoring unknown [background] field `{key}`",
                    path.display()
                ));
            }
        }
    }
    if let Some(hosts) = table.get("hosts").and_then(toml::Value::as_table) {
        for (host_name, host_val) in hosts {
            if let Some(host_tbl) = host_val.as_table() {
                for key in host_tbl.keys() {
                    if !HOST_KEYS.contains(&key.as_str()) {
                        warnings.push(format!(
                            "{}: ignoring unknown [hosts.{host_name:?}] field `{key}`",
                            path.display()
                        ));
                    }
                }
            }
        }
    }
    warnings
}

pub(crate) fn document_error(
    path: &Path,
    text: &str,
    span: Option<std::ops::Range<usize>>,
) -> String {
    let mut message = format!("{}: invalid TOML syntax or setting", path.display());
    if let Some(span) = span {
        let before = &text.as_bytes()[..span.start.min(text.len())];
        let line = before.iter().filter(|&&byte| byte == b'\n').count() + 1;
        message.push_str(&format!(" at line {line}"));
    }
    message
}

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
        return Ok(PathBuf::from(path).join("ssmcp").join("config.toml"));
    }
    let home = home_dir().ok_or("cannot determine the config directory; use -F FILE")?;
    Ok(home.join(".config").join("ssmcp").join("config.toml"))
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
    fn user_can_mount_agents_and_skills_files_at_root() {
        let mut plan = super::MountPlan::default();
        for path in ["/AGENTS.md", "/SKILLS.md", "/docs/AGENTS.md"] {
            let config: Config = toml::from_str(&format!("[mounts]\n{path:?} = \"\"\n")).unwrap();
            config.validate().unwrap();
            assert!(plan.claim(path, "user mount".into()));
        }
    }

    #[test]
    fn alias_and_destination_resolve_to_the_same_mounts() {
        let config: Config = toml::from_str(
            r#"
[hosts."alice@server"]
alias = "dev"
[hosts."alice@server".mounts]
"/notes" = "resource:/notes"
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
"/notes" = "resource:/local-notes"
"/shared" = "resource:/shared"

[hosts."alice@local"]

[hosts."alice@remote"]
[hosts."alice@remote".mounts]
"/notes" = "resource:/remote-notes"
"/remote" = "resource:/remote-notes"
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
        assert!(plan.conflicts[0].contains(r#"[mounts] "/notes" = "resource:/local-notes""#));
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
"/notes/" = ""
[mounts]
"/notes" = "resource:/notes"
[hosts."bob@server".mounts]
"/notes/" = ""
[resources."/notes"]
url = "http://127.0.0.1:4100/mcp"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (name, host) = config.host("alice@server").unwrap();
        let plan = config.mounts_for(name, host).unwrap();
        assert!(matches!(plan.routes["/notes"], Mount::Directory));
        assert!(plan.conflicts[0].contains(r#""/notes/" = """#));
        let (name, host) = config.host("bob@server").unwrap();
        let plan = config.mounts_for(name, host).unwrap();
        assert!(matches!(
            plan.routes["/notes"].resolve().unwrap(),
            Mount::Http { .. }
        ));
    }

    #[test]
    fn ambiguous_aliases_and_nonlocal_upstreams_are_rejected() {
        let input = r#"
[hosts."alice@server"]
alias = "dev"
[hosts."alice@server".mounts]
"/" = "resource:/notes"
[hosts."bob@server"]
alias = "dev"
[hosts."bob@server".mounts]
"/" = "resource:/notes"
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
    fn mount_modes_apply_to_the_node_without_changing_child_modes() {
        let config: Config = toml::from_str(
            r#"
[mounts]
"/safe" = { mode = "0500" }
"/safe/tool" = { source = "resource:/tools", mode = "0100" }
"/ordinary" = "resource:/tools"
[resources."/tools"]
url = "http://127.0.0.1:4100/mcp"
[hosts."alice@server"]
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (name, host) = config.host("alice@server").unwrap();
        let routes = config.mounts_for(name, host).unwrap().routes;
        assert!(matches!(routes["/safe"].unrestricted(), Mount::Directory));
        assert_eq!(routes["/safe"].mode(), 0o500);
        assert_eq!(routes["/safe/tool"].mode(), 0o100);
        assert_eq!(routes["/ordinary"].mode(), 0o777);
        assert!(matches!(
            routes["/safe/tool"].resolve().unwrap(),
            Mount::Http { .. }
        ));
    }

    #[test]
    fn legacy_skills_mount_is_diagnosed_without_hiding_user_files() {
        let scratch = super::native::tests::Scratch::new();
        std::fs::create_dir(scratch.0.join("skills")).unwrap();
        let config = Config::load_snapshot(
            &scratch.0.join("config.toml"),
            &super::sources::Snapshot {
                contents: r#"[mounts]
"/project/$$skills" = "skills"
[hosts."alice@server".mounts]
"/$$skills" = "skills"
"#
                .into(),
                fragments: Vec::new(),
            },
            super::environment::Environment::default(),
        )
        .unwrap();
        let local = config.local_mounts(None).unwrap();
        assert!(local.notices.is_empty());
        assert!(local.routes.contains_key("/project/$$skills"));
        let plan = config.local_mounts(Some("alice@server")).unwrap();
        assert!(plan.routes.contains_key("/$$skills"));
        assert_eq!(plan.notices.len(), 1);
        assert!(plan.notices[0].contains("alice@server"));
        assert!(plan.notices[0].contains("/_skills"));
    }

    #[test]
    fn mounts_infer_local_files_and_directories_without_name_prefixes() {
        let scratch = super::native::tests::Scratch::new();
        std::fs::create_dir(scratch.0.join("skills")).unwrap();
        std::fs::write(scratch.0.join("skills/SKILL.md"), "ordinary file").unwrap();
        let input = r#"[mounts]
"/skills" = "skills"
"/!notes" = { source = "skills/SKILL.md", mode = 0o400 }
"/$$folder" = { mode = "0700" }
"#;
        let config = Config::load_snapshot(
            &scratch.0.join("config.toml"),
            &super::sources::Snapshot {
                contents: input.into(),
                fragments: Vec::new(),
            },
            super::environment::Environment::default(),
        )
        .unwrap();
        let (name, host) = config.host("alice@server").unwrap();
        let routes = config.mounts_for(name, host).unwrap().routes;
        assert!(
            matches!(routes["/skills"].unrestricted(), Mount::Native(native) if native.is_directory())
        );
        assert!(
            matches!(routes["/!notes"].unrestricted(), Mount::Native(native) if !native.is_directory())
        );
        assert!(matches!(
            routes["/$$folder"].unrestricted(),
            Mount::Directory
        ));
        assert_eq!(routes["/!notes"].mode(), 0o400);
    }

    #[cfg(unix)]
    #[test]
    fn resource_sources_are_explicit_even_when_a_local_path_has_the_same_name() {
        let scratch = super::native::tests::Scratch::new();
        let native = scratch.0.join("notes");
        std::fs::write(&native, "ordinary local file").unwrap();
        let source = native.to_str().unwrap();
        let input = format!(
            "[mounts]\n\"/native\" = {source:?}\n\"/service\" = \"resource:{source}\"\n[resources.{source:?}]\nurl = \"http://127.0.0.1:4100/mcp\"\n"
        );
        let config = Config::load_snapshot(
            &scratch.0.join("config.toml"),
            &super::sources::Snapshot {
                contents: input,
                fragments: Vec::new(),
            },
            super::environment::Environment::default(),
        )
        .unwrap();
        let mounts = config.local_mounts(None).unwrap().routes;
        assert!(matches!(mounts["/native"].unrestricted(), Mount::Native(_)));
        assert!(matches!(
            mounts["/service"].resolve().unwrap(),
            Mount::Http { .. }
        ));
    }

    #[test]
    fn local_mounts_are_offline_and_do_not_select_a_background_identity() {
        let config = Config::parse(
            std::path::Path::new("config.toml"),
            r#"
[background]
target = "alice@server"
[mounts]
"/shared" = { mode = "0500" }
[hosts."alice@server".mounts]
"/host-only" = {}
"#,
        )
        .unwrap();
        let common = config.local_mounts(None).unwrap().routes;
        assert!(common.contains_key("/shared"));
        assert!(!common.contains_key("/host-only"));
        let selected = config.local_mounts(Some("alice@server")).unwrap().routes;
        assert!(selected.contains_key("/shared"));
        assert!(selected.contains_key("/host-only"));
    }

    #[test]
    fn mount_options_reject_old_kinds_and_invalid_modes() {
        for value in [
            r#"{ read_only = true }"#,
            r#"{ resource = "meta" }"#,
            r#"{ source = "", readonly = true }"#,
            r#"{ source = "", mode = true }"#,
        ] {
            assert!(toml::from_str::<Config>(&format!("[mounts]\n\"/safe\" = {value}\n")).is_err());
        }
        for value in [r#""4788""#, r#""4755""#, "512", "-1", r#""rwx""#] {
            let input = format!("[mounts]\n\"/safe\" = {{ mode = {value} }}\n");
            assert!(
                Config::parse(std::path::Path::new("config.toml"), &input).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn receiver_namespaces_cannot_be_mounted_or_imported() {
        for path in [
            "/_host",
            "/_users",
            "/_",
            "/_users/alice",
            "/_skills",
            "/_skills/example/SKILL.md",
            "/_/actions",
            "/_custom",
            "/_users-not-reserved",
        ] {
            let config: Config = toml::from_str(&format!("[mounts]\n{path:?} = \"\"\n")).unwrap();
            assert!(config.validate().is_err(), "{path}");
            let mut plan = super::MountPlan::default();
            assert!(!plan.claim(path, "automatic import".into()));
        }
        assert!(super::reserved_mount("/_users-not-reserved"));
        assert!(!super::reserved_mount("/docs/_child"));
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
    fn hostname_placeholder_inherits_without_collapsing_multiple_accounts() {
        let config = Config::parse(
            std::path::Path::new("config.toml"),
            r#"
publisher_name = "${HOSTNAME}"
[background]
targets = ["alice@one.example", "bob@one.example", "alice@two.example"]
[hosts."alice@one.example"]
alias = "home"
[hosts."bob@one.example"]
alias = "work"
[hosts."alice@two.example"]
publisher_name = "studio"
"#,
        )
        .unwrap();
        for (target, expected, name) in [
            ("home", "alice@one.example", super::HOSTNAME_PUBLISHER),
            ("work", "bob@one.example", super::HOSTNAME_PUBLISHER),
            ("alice@two.example", "alice@two.example", "studio"),
        ] {
            let (destination, host) = config.host(target).unwrap();
            assert_eq!(destination, expected);
            assert_eq!(host.publisher_name.as_deref(), Some(name));
        }
    }

    #[test]
    fn publisher_name_validation_applies_globally_and_per_host() {
        let path = std::path::Path::new("config.toml");
        for name in [
            String::new(),
            "default".into(),
            "_phone".into(),
            "-phone".into(),
            ".phone".into(),
            "my phone".into(),
            "my/phone".into(),
            "${OTHER}".into(),
            "prefix-${HOSTNAME}".into(),
            "手机".into(),
            "a".repeat(65),
        ] {
            for prefix in ["", "[hosts.\"alice@one.example\"]\n"] {
                let input = format!("{prefix}publisher_name = {name:?}\n");
                assert!(Config::parse(path, &input).is_err(), "accepted {input}");
            }
        }
        for name in [
            "${HOSTNAME}".to_owned(),
            "Pixel_9-Pro.test".to_owned(),
            "a".repeat(64),
        ] {
            let input = format!("publisher_name = {name:?}\n");
            Config::parse(path, &input).unwrap();
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod mcpfs_tests;
