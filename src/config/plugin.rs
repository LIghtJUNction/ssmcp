//! Managed, reviewable local plugin manifests. This module never installs
//! packages, starts processes, contacts a registry, or modifies relay settings.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use axum::body::Body;
use hyper::{Method, Request, StatusCode, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Position;

use super::{
    Config, default_path, editor, environment::Environment, imports, sources, valid_mount,
};
use crate::Result;

const REGISTRY: &str = include_str!("../../plugins/registry.json");
const LIMIT: u64 = 128 * 1024;
const REGISTRY_LIMIT: usize = 1024 * 1024;
const REGISTRY_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const HEADER: &str = "# ssmcp-plugin-v1 ";
const HELP: &str = r#"Usage: ssmcp [-F FILE] plugin COMMAND [OPTIONS]

  search [QUERY] [--transport T] [--tag TAG]
                                  Search the bundled or external registry
  list                            List installed plugins and whether enabled
  inspect ID|MANIFEST             Print the full manifest, including commands
  inspect ID --registry           Preview the bundled manifest
  inspect ID --update             Preview update including retained reviewed settings
  inspect ID --fingerprint        Return manifest and canonical SHA-256 fingerprint together
  config ID [--registry]          Discover typed, safe local settings and resource capabilities
  runtimes                        Discover platform-specific runtime companions (no mutation)
  init ID                         Print a developer manifest template
  validate MANIFEST               Validate a manifest (no changes)
  validate --registry-file FILE   Validate an entire registry JSON file
  publish MANIFEST                Print reviewed registry-ready JSON; no upload
  publish MANIFEST --package      Print manifest, SHA-256 fingerprint & registry diff
  publish MANIFEST --into-registry FILE
                                  Validate and insert/update manifest in a local registry JSON
  install ID|MANIFEST [--enable]   Install disabled unless explicitly enabled
  install-reviewed ID FINGERPRINT     Install disabled only if exact bundled manifest is still current
  enable ID --yes                 Activate after reviewing the manifest
  disable ID                      Disable without deleting its configuration
  configure ID KEY OLD NEW        Compare-and-set a typed setting of a disabled reviewed plugin
  configure-port p2mcp OLD NEW    Compatible alias for configure p2mcp port OLD NEW
  enable-reviewed ID FINGERPRINT --yes  Enable only if exact reviewed preset still matches
  enable-exact ID FINGERPRINT --yes   Enable an installed local manifest only if the exact user-reviewed content still matches
  update ID [MANIFEST] [--yes]      Update from bundled registry or a local file
                                  (enabled plugin updates require --yes)
  update-reviewed ID FINGERPRINT [--yes]  Update only if exact planned registry manifest is still current
  remove ID                       Remove the managed fragment
  wasm COMMAND [OPTIONS]          Manage server-side wasmcp plugin manifests & registries
  --system                        Select /etc/ssmcp/config.toml, not -F FILE
  --registry-file FILE            Use a local registry JSON file instead of bundled
  --registry-url HTTPS_URL        Fetch a read-only HTTPS registry JSON (explicit opt-in)
  --registry-sha256 HEX           Verify SHA-256 of --registry-file or --registry-url
  --json                          Explicitly request normal JSON output

Plugins contain only namespaced mount and MCP resource declarations in a
single managed .d fragment. Review all executable commands before activation:
they run as the publisher user, inherit its process environment, and are not
sandboxed. Enabling or updating an
active plugin may cause an existing publisher to reload and use the resource.
These commands themselves never start a process, install a package, connect
to a relay, grant another account access, or execute installation scripts.
To publish a plugin, use init/publish and submit the reviewed manifest to
the registry repository for inclusion. Download an external manifest as a
local file and review it before installing. Registry built into this binary."#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    id: String,
    name: String,
    version: String,
    description: String,
    homepage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    license: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    config: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    schema_version: u32,
    plugins: Vec<Manifest>,
}

impl Manifest {
    fn validate(&self) -> Result<toml::Table> {
        if self.schema_version != 1 {
            return Err("unsupported plugin schema_version (expected 1)".into());
        }
        check_id(&self.id)?;
        if self.name.trim().is_empty()
            || self.name.len() > 128
            || self.description.trim().is_empty()
            || self.description.len() > 4096
            || self.name.chars().any(char::is_control)
            || self
                .description
                .chars()
                .any(|c| c.is_control() && c != '\n')
        {
            return Err("invalid plugin name or description".into());
        }
        if self.version.is_empty()
            || self.version.len() > 64
            || !self
                .version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        {
            return Err("plugin version must be a nonempty version token".into());
        }
        let homepage = url::Url::parse(&self.homepage).map_err(|_| "invalid plugin homepage")?;
        if homepage.scheme() != "https"
            || homepage.host_str().is_none()
            || !homepage.username().is_empty()
            || homepage.password().is_some()
            || self.homepage.len() > 2048
        {
            return Err("plugin homepage must be an HTTPS URL without credentials".into());
        }
        for (field, value) in [("author", &self.author), ("license", &self.license)] {
            if let Some(text) = value
                && (text.trim().is_empty()
                    || text.len() > 128
                    || text.chars().any(char::is_control))
            {
                return Err(format!("invalid plugin {field}").into());
            }
        }
        if self.tags.len() > 16 {
            return Err("plugin may declare at most 16 tags".into());
        }
        let mut seen_tags = BTreeSet::new();
        for tag in &self.tags {
            check_tag(tag)?;
            if !seen_tags.insert(tag.as_str()) {
                return Err(format!("duplicate plugin tag {tag:?}").into());
            }
        }
        if self.config.is_empty()
            || self.config.len() as u64 > LIMIT / 2
            || self.config.contains('\0')
        {
            return Err("plugin config is empty or exceeds the size limit".into());
        }
        // Do not let a plugin explicitly expand a publisher's environment into
        // an argument or URL, read a bearer token file, or redefine host policy.
        let fields: toml::Table =
            toml::from_str(&self.config).map_err(|_| "plugin config must be valid TOML")?;
        if fields.len() != 2 || !fields.contains_key("mounts") || !fields.contains_key("resources")
        {
            return Err("plugin config must contain only [mounts] and [resources]".into());
        }
        let mounts = table(&fields, "mounts")?;
        let resources = table(&fields, "resources")?;
        if mounts.is_empty() || resources.is_empty() {
            return Err("plugin must declare at least one mount and resource".into());
        }
        let paths: Vec<_> = mounts.keys().collect();
        let mut referenced = BTreeSet::new();
        for (path, source) in mounts {
            check_namespace(&self.id, path)?;
            // Nested mounts over another MCP service are ambiguous.
            if paths
                .iter()
                .any(|other| *other != path && descendant(path, other))
            {
                return Err("plugin mounts must not overlap one another".into());
            }
            let reference = source
                .as_str()
                .ok_or("plugin mounts must use resource: references")?;
            let resource = reference.strip_prefix("resource:").ok_or(
                "plugin mounts must use resource: references, not local files or commands",
            )?;
            check_namespace(&self.id, resource)?;
            if !resources.contains_key(resource) {
                return Err("plugin mount references a resource outside its manifest".into());
            }
            referenced.insert(resource);
        }
        for (path, declaration) in resources {
            check_namespace(&self.id, path)?;
            if !referenced.contains(path.as_str()) {
                return Err("every plugin resource must have a mount".into());
            }
            let spec = declaration
                .as_table()
                .ok_or("plugin resource must be a table")?;
            let kind = spec
                .get("type")
                .and_then(toml::Value::as_str)
                .ok_or("plugin resource requires explicit type")?;
            let allowed: &[&str] = match kind {
                "stdio" => &["type", "command", "args"],
                "streamable-http" | "http" => &["type", "url"],
                _ => {
                    return Err(
                        "plugins only support stdio and loopback Streamable HTTP resources".into(),
                    );
                }
            };
            if spec.keys().any(|name| !allowed.contains(&name.as_str())) {
                return Err(
                    "plugin resource contains unsupported fields (no env, cwd, headers or tokens)"
                        .into(),
                );
            }
            if kind == "stdio" {
                let command = spec
                    .get("command")
                    .and_then(toml::Value::as_str)
                    .ok_or("stdio resource requires a command")?;
                if command.trim().is_empty() || unsafe_string(command) {
                    return Err("invalid stdio command".into());
                }
                if let Some(args) = spec.get("args") {
                    for arg in args.as_array().ok_or("stdio args must be an array")? {
                        if unsafe_string(arg.as_str().ok_or("stdio args must be strings")?) {
                            return Err("plugin arguments must not interpolate environment variables or contain control characters".into());
                        }
                    }
                }
            } else {
                let url = spec
                    .get("url")
                    .and_then(toml::Value::as_str)
                    .ok_or("HTTP resource requires a URL")?;
                if unsafe_string(url) {
                    return Err("invalid plugin resource URL".into());
                }
            }
            let value = serde_json::to_value(declaration)?;
            // Reuse the actual resource parser without any environment/token
            // fields. This validates URI, arguments and transport semantics.
            imports::read_mount(&value, Path::new("."), &Environment::default())?;
        }
        Config::parse(Path::new("<plugin>"), &self.config)
            .map_err(|_| "invalid SSMCP plugin configuration")?;
        if self.serialized()?.len() as u64 > LIMIT {
            return Err("plugin record exceeds the size limit".into());
        }
        Ok(fields)
    }

    fn serialized(&self) -> Result<String> {
        // The TOML fragment is the only durable record. JSON encodes embedded
        // newlines, leaving metadata in one comment ignored by TOML readers.
        Ok(format!(
            "{HEADER}{}\n{}",
            serde_json::to_string(self)?,
            self.config
        ))
    }
}

fn unsafe_string(value: &str) -> bool {
    value.contains("${") || value.chars().any(char::is_control)
}

fn table<'a>(fields: &'a toml::Table, name: &str) -> Result<&'a toml::Table> {
    fields
        .get(name)
        .and_then(toml::Value::as_table)
        .ok_or_else(|| format!("plugin {name} must be a table").into())
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id.as_bytes()[0].is_ascii_lowercase()
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || id.ends_with('-')
    {
        return Err("plugin id must start with a lowercase ASCII letter, use lowercase letters/digits/hyphens, and be at most 64 characters".into());
    }
    Ok(())
}

fn check_tag(tag: &str) -> Result<()> {
    let bytes = tag.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || bytes[0] == b'-'
        || bytes[bytes.len() - 1] == b'-'
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return Err("plugin tag must be 1-32 lowercase ASCII letters, digits and hyphens".into());
    }
    Ok(())
}

fn descendant(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn owns(id: &str, path: &str) -> bool {
    let root = format!("/{id}");
    path == root || descendant(path, &root)
}

fn check_namespace(id: &str, path: &str) -> Result<()> {
    if !valid_mount(path) || !owns(id, path) {
        return Err(format!("plugin {id:?} paths must remain within /{id}").into());
    }
    Ok(())
}

fn p2mcp_manifest(port: u16) -> Result<Manifest> {
    if port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    let mut manifest = registry()?.remove("p2mcp").ok_or("missing p2mcp preset")?;
    manifest.config = manifest
        .config
        .replace(":7330/mcp", &format!(":{port}/mcp"));
    manifest.validate()?;
    Ok(manifest)
}

// Only the bundled preset, or the exact same p2mcp manifest with a custom
// literal loopback port, may be shown/activated by the privileged menu.
pub(crate) fn reviewed_preset(value: &Value) -> bool {
    let Ok(manifest) = serde_json::from_value::<Manifest>(value.clone()) else {
        return false;
    };
    if let Ok(registry) = registry()
        && registry.get(&manifest.id) == Some(&manifest)
    {
        return true;
    }
    p2mcp_port(&manifest).is_some()
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) fn reviewed_port(value: &Value) -> Option<u16> {
    p2mcp_port(&serde_json::from_value(value.clone()).ok()?)
}

fn p2mcp_config_port(manifest: &Manifest) -> Option<u16> {
    if manifest.id != "p2mcp" {
        return None;
    }
    let table = manifest.validate().ok()?;
    let url = url::Url::parse(
        table
            .get("resources")?
            .as_table()?
            .get("/p2mcp")?
            .as_table()?
            .get("url")?
            .as_str()?,
    )
    .ok()?;
    let port = url.port_or_known_default()?;
    // The exact safe configuration is compatible across registry metadata
    // versions. This never grants review status to an older manifest.
    (p2mcp_manifest(port).ok()?.config == manifest.config).then_some(port)
}

fn p2mcp_port(manifest: &Manifest) -> Option<u16> {
    let port = p2mcp_config_port(manifest)?;
    (p2mcp_manifest(port).ok().as_ref() == Some(manifest)).then_some(port)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

pub(super) fn verify_sha256(bytes: &[u8], expected: &str) -> Result<String> {
    let normalized = expected.trim().to_ascii_lowercase();
    if normalized.len() != 64
        || !normalized
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("registry SHA-256 must be a 64-character hex digest".into());
    }
    let actual = sha256_hex(bytes);
    if actual != normalized {
        return Err(
            format!("registry SHA-256 mismatch: expected {normalized}, got {actual}").into(),
        );
    }
    Ok(actual)
}

fn parse_registry_bytes(
    bytes: &[u8],
    label: &str,
) -> Result<(Registry, BTreeMap<String, Manifest>)> {
    if bytes.len() > REGISTRY_LIMIT {
        return Err(format!("{label} registry exceeds 1 MiB size limit").into());
    }
    let registry: Registry = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid {label} registry JSON: {error}"))?;
    if registry.schema_version != 1 {
        return Err(format!("unsupported {label} registry schema").into());
    }
    let mut map = BTreeMap::new();
    for plugin in &registry.plugins {
        plugin.validate()?;
        if map.insert(plugin.id.clone(), plugin.clone()).is_some() {
            return Err(format!("duplicate plugin id {:?} in {label} registry", plugin.id).into());
        }
    }
    Ok((registry, map))
}

pub(super) fn read_registry_file_bytes(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err("registry path must be a regular file, not a symlink or directory".into());
    }
    if metadata.len() as usize > REGISTRY_LIMIT {
        return Err("registry file exceeds 1 MiB size limit".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(REGISTRY_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > REGISTRY_LIMIT {
        return Err("registry file exceeds 1 MiB size limit".into());
    }
    Ok(bytes)
}

fn validate_registry_url(raw: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(raw).map_err(|_| "invalid registry URL")?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || raw.len() > 2048
    {
        return Err("registry URL must be an HTTPS URL without credentials".into());
    }
    Ok(parsed)
}

async fn fetch_https_registry_async(raw: &str) -> Result<Vec<u8>> {
    let parsed = validate_registry_url(raw)?;
    let host = parsed
        .host_str()
        .ok_or("registry URL missing host")?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let stream = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|error| format!("failed to connect to registry host: {error}"))?;
    let tls = ClientConfig::builder_with_provider(Arc::new(crate::tls_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| "registry TLS configuration failed")?
        .with_root_certificates(RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ))
        .with_no_client_auth();
    let server_name = ServerName::try_from(host).map_err(|_| "invalid registry TLS server name")?;
    let stream = TlsConnector::from(Arc::new(tls))
        .connect(server_name, stream)
        .await
        .map_err(|error| format!("registry TLS verification failed: {error}"))?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| format!("registry HTTP handshake failed: {error}"))?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    });
    let request = Request::builder()
        .method(Method::GET)
        .uri(&parsed[Position::BeforePath..Position::AfterQuery])
        .header(
            header::HOST,
            &parsed[Position::BeforeHost..Position::AfterPort],
        )
        .header(header::ACCEPT, "application/json")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(
            header::USER_AGENT,
            format!("ssmcp/{}", env!("CARGO_PKG_VERSION")),
        )
        .header(header::CONNECTION, "close")
        .body(Body::empty())
        .map_err(|_| "invalid registry HTTP request")?;
    let response = sender
        .send_request(request)
        .await
        .map_err(|error| format!("registry HTTP request failed: {error}"))?;
    if response.status().is_redirection() {
        driver.abort();
        return Err("registry redirects are not accepted; provide the direct HTTPS URL".into());
    }
    if response.status() != StatusCode::OK {
        driver.abort();
        return Err(format!("registry returned HTTP {}", response.status().as_u16()).into());
    }
    let bytes = axum::body::to_bytes(Body::new(response.into_body()), REGISTRY_LIMIT)
        .await
        .map_err(|_| "failed to read registry response or exceeded 1 MiB limit")?;
    driver.abort();
    Ok(bytes.to_vec())
}

pub(super) fn fetch_https_registry(raw: &str) -> Result<Vec<u8>> {
    validate_registry_url(raw)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(REGISTRY_FETCH_TIMEOUT, fetch_https_registry_async(raw))
            .await
            .map_err(|_| "registry fetch timed out".into())
            .and_then(|result| result)
    })
}

fn registry() -> Result<BTreeMap<String, Manifest>> {
    Ok(parse_registry_bytes(REGISTRY.as_bytes(), "bundled")?.1)
}

fn load_registry(options: &Options) -> Result<(BTreeMap<String, Manifest>, &'static str)> {
    if let Some(path) = &options.registry_file {
        let bytes = read_registry_file_bytes(Path::new(path))?;
        if let Some(expected) = &options.registry_sha256 {
            verify_sha256(&bytes, expected)?;
        }
        return Ok((parse_registry_bytes(&bytes, "file")?.1, "file"));
    }
    if let Some(url) = &options.registry_url {
        let bytes = fetch_https_registry(url)?;
        if let Some(expected) = &options.registry_sha256 {
            verify_sha256(&bytes, expected)?;
        }
        return Ok((parse_registry_bytes(&bytes, "url")?.1, "url"));
    }
    Ok((registry()?, "bundled"))
}

fn read_regular(path: &Path) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > LIMIT {
        return Err(format!(
            "{} must be a regular plugin file within the size limit",
            path.display()
        )
        .into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err("plugin file must be regular".into());
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err("plugin file exceeds the size limit".into());
    }
    Ok(Some(text))
}

fn manifest_file(path: &Path) -> Result<Manifest> {
    let contents = read_regular(path)?.ok_or("plugin manifest not found")?;
    let manifest: Manifest = serde_json::from_str(&contents)?;
    manifest.validate()?;
    Ok(manifest)
}

fn from_operand(operand: &str, registry: &BTreeMap<String, Manifest>) -> Result<Manifest> {
    if let Some(plugin) = registry.get(operand) {
        return Ok(plugin.clone());
    }
    manifest_file(Path::new(operand))
}

fn declared_mounts(manifest: &Manifest) -> Vec<String> {
    toml::from_str::<toml::Table>(&manifest.config)
        .ok()
        .and_then(|t| t.get("mounts").and_then(toml::Value::as_table).cloned())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn declared_transports(manifest: &Manifest) -> Vec<String> {
    let mut transports = BTreeSet::new();
    if let Ok(fields) = toml::from_str::<toml::Table>(&manifest.config)
        && let Some(resources) = fields.get("resources").and_then(toml::Value::as_table)
    {
        for resource in resources.values() {
            if let Some(kind) = resource.get("type").and_then(toml::Value::as_str) {
                transports.insert(if kind == "http" {
                    "streamable-http".to_owned()
                } else {
                    kind.to_owned()
                });
            }
        }
    }
    transports.into_iter().collect()
}

fn normalize_transport_filter(raw: &str) -> Result<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "stdio" => Ok("stdio".into()),
        "streamable-http" | "http" => Ok("streamable-http".into()),
        _ => Err("unsupported --transport filter (expected stdio or streamable-http)".into()),
    }
}

fn search_rank(manifest: &Manifest, query: &str, transports: &[String]) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let id = manifest.id.to_ascii_lowercase();
    let name = manifest.name.to_ascii_lowercase();
    let description = manifest.description.to_ascii_lowercase();
    let author = manifest
        .author
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let tags: Vec<String> = manifest
        .tags
        .iter()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let haystack = format!(
        "{id} {name} {description} {author} {} {}",
        tags.join(" "),
        transports.join(" ")
    );
    if !query
        .split_whitespace()
        .all(|token| haystack.contains(token))
    {
        return None;
    }
    if id == query {
        Some(0)
    } else if id.starts_with(query) {
        Some(1)
    } else if name.contains(query) || tags.iter().any(|t| t == query) {
        Some(2)
    } else {
        Some(3)
    }
}

fn summary(manifest: &Manifest) -> Value {
    json!({"id":manifest.id, "name":manifest.name, "version":manifest.version,
        "description":manifest.description,"homepage":manifest.homepage,
        "author":manifest.author, "license":manifest.license,
        "tags":manifest.tags, "transports":declared_transports(manifest),
        "mounts":declared_mounts(manifest),
        "fingerprint":fingerprint(manifest).ok(),
        "kind":"mcp-resource", "runtime_status":"not_checked",
        "configurable":p2mcp_port(manifest).is_some()})
}

/// The CLI is the source of truth for safe editable fields. No raw command,
/// arguments, environment, token reference or path is returned by this view.
fn configuration_view(
    manifest: &Manifest,
    registry: &BTreeMap<String, Manifest>,
    source: &str,
    enabled: Option<bool>,
) -> Result<Value> {
    let fields = manifest.validate()?;
    let resources = table(&fields, "resources")?;
    let mut transports = BTreeSet::new();
    for resource in resources.values() {
        let kind = resource
            .get("type")
            .and_then(toml::Value::as_str)
            .ok_or("missing resource type")?;
        transports.insert(if kind == "http" {
            "streamable-http"
        } else {
            kind
        });
    }
    let mut settings = Vec::new();
    if let Some(port) = p2mcp_port(manifest) {
        let default = registry
            .get("p2mcp")
            .and_then(p2mcp_port)
            .ok_or("invalid registry default")?;
        settings.push(json!({
            "key":"port","type":"integer","minimum":1,"maximum":65535,
            "value":port,"default":default,"mutable_when_disabled":true,
            "description":"Loopback p2mcp HTTP listener port."
        }));
    }
    let reviewed = registry.get(&manifest.id) == Some(manifest) || p2mcp_port(manifest).is_some();
    Ok(json!({
        "schema_version":1,"id":manifest.id,"version":manifest.version,
        "kind":"mcp-resource","source":source,"enabled":enabled,
        "reviewed_registry_variant":reviewed,"fields":settings,
        "capabilities":{
            "transport":transports,
            "runtime_status":"not_checked",
            "installs_program":false,"executes_install_scripts":false,
            "starts_upstream_on_install":false,"requires_activation_review":true,
            "stdio_runs_as_publisher":transports.contains("stdio"),
            "sandboxed":false,
        }
    }))
}

/// Retain the reviewed, typed port when refreshing the bundled preset rather
/// than silently pointing an existing installation at a different listener.
fn registry_update_manifest(
    id: &str,
    old: Option<&Manifest>,
    registry: &BTreeMap<String, Manifest>,
) -> Result<Manifest> {
    let manifest = registry.get(id).cloned().ok_or("not in bundled registry")?;
    if let Some(port) = old.and_then(p2mcp_config_port) {
        return p2mcp_manifest(port);
    }
    Ok(manifest)
}

fn fingerprint(manifest: &Manifest) -> Result<String> {
    let canonical = serde_json::to_vec(manifest)?;
    Ok(data_encoding::HEXLOWER
        .encode(ring::digest::digest(&ring::digest::SHA256, &canonical).as_ref()))
}

fn exact_review(operand: &str, expected: &Manifest) -> Result<()> {
    if operand.len() != 64
        || !operand
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("invalid review fingerprint; inspect with --fingerprint again (never pass manifest JSON as an argument)".into());
    }
    if operand != fingerprint(expected)? {
        return Err("reviewed plugin changed; inspect again".into());
    }
    Ok(())
}

struct Installed {
    path: PathBuf,
    enabled: bool,
    manifest: Manifest,
    contents: String,
}

fn record(path: &Path, enabled: bool, id: &str) -> Result<Option<Installed>> {
    let Some(contents) = read_regular(path)? else {
        return Ok(None);
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::symlink_metadata(path)?;
        // SAFETY: geteuid takes no arguments and has no side effects.
        if metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
        {
            return Err(
                "managed fragment must be private, caller-owned and not hard-linked".into(),
            );
        }
    }
    let (head, body) = contents
        .split_once('\n')
        .ok_or("plugin fragment missing metadata")?;
    let payload = head
        .strip_prefix(HEADER)
        .ok_or("not a managed plugin fragment; refusing to overwrite it")?;
    let manifest: Manifest = serde_json::from_str(payload)?;
    manifest.validate()?;
    if manifest.id != id || manifest.config != body {
        return Err(
            "plugin fragment was modified; review and restore the original or manage it manually"
                .into(),
        );
    }
    Ok(Some(Installed {
        path: path.to_owned(),
        enabled,
        manifest,
        contents,
    }))
}

fn paths(directory: &Path, id: &str) -> (PathBuf, PathBuf) {
    (
        directory.join(format!("plugin-{id}.toml")),
        directory.join(format!("plugin-{id}.toml.disabled")),
    )
}

fn installed(directory: &Path, id: &str) -> Result<Option<Installed>> {
    check_id(id)?;
    let (active, inactive) = paths(directory, id);
    let active = record(&active, true, id)?;
    let inactive = record(&inactive, false, id)?;
    match (active, inactive) {
        (Some(_), Some(_)) => Err(
            "both enabled and disabled plugin fragments exist; resolve the conflict manually"
                .into(),
        ),
        (a, b) => Ok(a.or(b)),
    }
}

fn ensure_directory(directory: &Path, create: bool) -> Result<bool> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(directory) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            fs::symlink_metadata(directory)?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!(
            "{} must be a real directory, not a symlink",
            directory.display()
        )
        .into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid is an infallible process identity lookup.
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
            return Err(format!(
                "{} must be caller-owned and not writable by group/others",
                directory.display()
            )
            .into());
        }
    }
    Ok(true)
}

fn list(directory: &Path) -> Result<Value> {
    let mut ids = BTreeSet::new();
    if ensure_directory(directory, false)? {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(id) = name.to_str().and_then(|name| {
                let name = name.strip_prefix("plugin-")?;
                name.strip_suffix(".toml.disabled")
                    .or_else(|| name.strip_suffix(".toml"))
            }) && check_id(id).is_ok()
            {
                ids.insert(id.to_owned());
            }
        }
    }
    let rows = ids
        .into_iter()
        .map(|id| {
            let plugin = installed(directory, &id)?.ok_or("plugin fragment changed on disk")?;
            let mut row = summary(&plugin.manifest);
            row["enabled"] = json!(plugin.enabled);
            row["path"] = json!(plugin.path);
            Ok(row)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"plugins":rows}))
}

fn reject_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            Err(format!("{} must be a regular file, not a symlink", path.display()).into())
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Parse merged config, inspect all host scopes and read configured MCP imports
/// without resolving any resource credentials, starting a command or network IO.
fn load_candidate(main: &Path, snapshot: &sources::Snapshot) -> Result<Config> {
    let config = Config::load_snapshot(main, snapshot, Environment::default())
        .map_err(|_| "invalid effective configuration; use ssmcp config validate or inspect its configured imports")?;
    if !config.import_notices.is_empty() {
        return Err(
            "cannot verify conflicts because a configured MCP import is unavailable".into(),
        );
    }
    Ok(config)
}

fn check_collision(config: &Config, id: &str) -> Result<()> {
    for (path, spec) in config
        .mounts
        .iter()
        .chain(config.hosts.values().flat_map(|h| h.mounts.iter()))
    {
        let mount = super::canonical_mount(path);
        let reference = spec.get_ref().resource();
        if owns(id, mount)
            || (mount == "/" && !reference.is_empty())
            || reference
                .strip_prefix("resource:")
                .is_some_and(|path| owns(id, path))
        {
            return Err(format!("plugin namespace /{id} conflicts with an existing mount").into());
        }
    }
    for resource in config.resources.keys().chain(config.catalog.keys()) {
        if owns(id, resource) {
            return Err(format!(
                "plugin namespace /{id} conflicts with an existing resource or import"
            )
            .into());
        }
    }
    Ok(())
}

fn check_dependents(config: &Config, id: &str) -> Result<()> {
    for spec in config
        .mounts
        .values()
        .chain(config.hosts.values().flat_map(|h| h.mounts.values()))
    {
        if spec
            .get_ref()
            .resource()
            .strip_prefix("resource:")
            .is_some_and(|path| owns(id, path))
        {
            return Err("another mount depends on this plugin; remove that reference first".into());
        }
    }
    Ok(())
}

fn validate_effective(main: &Path, config: &Config) -> Result<()> {
    let mut plans = vec![config.local_mounts(None)];
    for target in config.hosts.keys() {
        plans.push(config.local_mounts(Some(target)));
    }
    for plan in plans {
        let plan = plan.map_err(|_| format!("cannot resolve all mounts for {}", main.display()))?;
        if !plan.conflicts.is_empty() {
            return Err("effective mount plan contains conflicts; resolve them before changing an active plugin".into());
        }
    }
    Ok(())
}

fn without(snapshot: &sources::Snapshot, path: &Path) -> sources::Snapshot {
    let mut candidate = snapshot.clone();
    candidate.fragments.retain(|(file, _)| file != path);
    candidate
}

fn validate_change(
    main: &Path,
    snapshot: &sources::Snapshot,
    old: Option<&Installed>,
    new: Option<&Manifest>,
    enabled: bool,
) -> Result<()> {
    let mut candidate = old
        .filter(|old| old.enabled)
        .map_or_else(|| snapshot.clone(), |old| without(snapshot, &old.path));
    let baseline = load_candidate(main, &candidate)?;

    if let Some(new) = new {
        new.validate()?;
        check_collision(&baseline, &new.id)?;
        // Validate the proposed enabled configuration even for a disabled
        // install, but the disabled file is never part of the live snapshot.
        candidate.fragments.push((
            paths(&sources::directory(main), &new.id).0,
            new.serialized()?,
        ));
        candidate.fragments.sort_by(|a, b| a.0.cmp(&b.0));
        let effective = load_candidate(main, &candidate)?;
        validate_effective(main, &effective)?;
        if !enabled && old.is_some_and(|old| old.enabled) {
            check_dependents(&baseline, &new.id)?;
        }
    } else if let Some(old) = old.filter(|old| old.enabled) {
        check_dependents(&baseline, &old.manifest.id)?;
        validate_effective(main, &baseline)?;
    }
    Ok(())
}

// Atomically publish a new file without replacing an existing path. The
// temporary file is in the same directory and never has an active .toml suffix.
fn create_record(target: &Path, contents: &str) -> Result<()> {
    let directory = target.parent().ok_or("missing fragment directory")?;
    let mut nonce = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
        .map_err(|_| "cannot create temporary file name")?;
    let temp = directory.join(format!(
        ".ssmcp-plugin-{}.tmp",
        data_encoding::HEXLOWER.encode(&nonce)
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| -> io::Result<()> {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&temp, target)?;
        Ok(())
    })();
    // Once the target has been atomically linked, the install is durable.
    // A failed temp cleanup must not turn successful publication into a false
    // failure; hidden .tmp files are never loaded as configuration.
    let cleanup = fs::remove_file(&temp);
    result?;
    if let Err(error) = cleanup {
        eprintln!("plugin record published; temporary-file cleanup failed: {error}");
    }
    sync_directory(directory)
}

fn sync_directory(directory: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(directory)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

fn review(manifest: &Manifest, enabled: bool) -> Result<()> {
    eprintln!(
        "Plugin {} configuration ({}) fingerprint: {}",
        manifest.id,
        if enabled {
            "explicit activation"
        } else {
            "disabled staging"
        },
        fingerprint(manifest)?
    );
    Ok(())
}

fn receipt(manifest: &Manifest, enabled: bool, path: &Path, changed: bool, action: &str) -> Value {
    json!({"action":action,"id":manifest.id,"version":manifest.version,"path":path,
        "enabled":enabled,"changed":changed})
}

#[derive(Default)]
struct Options {
    system: bool,
    yes: bool,
    enable: bool,
    registry: bool,
    update_preview: bool,
    fingerprint: bool,
    package: bool,
    registry_file: Option<String>,
    registry_url: Option<String>,
    registry_sha256: Option<String>,
    transport: Option<String>,
    tag: Option<String>,
    into_registry: Option<String>,
    operands: Vec<String>,
}

pub(super) fn next_flag_value(args: &[OsString], index: &mut usize, flag: &str) -> Result<String> {
    *index += 1;
    let value = args
        .get(*index)
        .ok_or_else(|| format!("missing value for {flag}"))?
        .to_str()
        .ok_or("plugin arguments must be UTF-8")?;
    Ok(value.to_owned())
}

fn options(action: &str, args: &[OsString]) -> Result<Options> {
    let mut options = Options::default();
    let mut positional = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index]
            .to_str()
            .ok_or("plugin arguments must be UTF-8")?;
        match arg {
            _ if positional => options.operands.push(arg.to_owned()),
            "--" => positional = true,
            "--system" if !options.system => options.system = true,
            "--json" => {}
            "--fingerprint" if action == "inspect" && !options.fingerprint => {
                options.fingerprint = true
            }
            "--yes"
                if matches!(
                    action,
                    "enable" | "update" | "enable-reviewed" | "enable-exact" | "update-reviewed"
                ) && !options.yes =>
            {
                options.yes = true
            }
            "--enable" if action == "install" && !options.enable => options.enable = true,
            "--registry"
                if matches!(action, "inspect" | "config")
                    && !options.registry
                    && !options.update_preview =>
            {
                options.registry = true
            }
            "--update" if action == "inspect" && !options.update_preview && !options.registry => {
                options.update_preview = true
            }
            "--registry-file"
                if matches!(
                    action,
                    "search" | "inspect" | "install" | "update" | "publish" | "validate"
                ) && options.registry_file.is_none()
                    && options.registry_url.is_none() =>
            {
                options.registry_file = Some(next_flag_value(args, &mut index, "--registry-file")?);
            }
            "--registry-url"
                if matches!(
                    action,
                    "search" | "inspect" | "install" | "update" | "publish"
                ) && options.registry_url.is_none()
                    && options.registry_file.is_none() =>
            {
                options.registry_url = Some(next_flag_value(args, &mut index, "--registry-url")?);
            }
            "--registry-sha256"
                if matches!(
                    action,
                    "search" | "inspect" | "install" | "update" | "publish" | "validate"
                ) && options.registry_sha256.is_none() =>
            {
                options.registry_sha256 =
                    Some(next_flag_value(args, &mut index, "--registry-sha256")?);
            }
            "--transport" if action == "search" && options.transport.is_none() => {
                let raw = next_flag_value(args, &mut index, "--transport")?;
                options.transport = Some(normalize_transport_filter(&raw)?);
            }
            "--tag" if action == "search" && options.tag.is_none() => {
                let raw = next_flag_value(args, &mut index, "--tag")?;
                let normalized = raw.trim().to_ascii_lowercase();
                check_tag(&normalized)?;
                options.tag = Some(normalized);
            }
            "--package"
                if action == "publish" && !options.package && options.into_registry.is_none() =>
            {
                options.package = true;
            }
            "--into-registry"
                if action == "publish" && options.into_registry.is_none() && !options.package =>
            {
                options.into_registry = Some(next_flag_value(args, &mut index, "--into-registry")?);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown plugin option {flag:?}").into());
            }
            operand => options.operands.push(operand.to_owned()),
        }
        index += 1;
    }
    if options.registry_sha256.is_some()
        && options.registry_file.is_none()
        && options.registry_url.is_none()
    {
        return Err("--registry-sha256 requires --registry-file or --registry-url".into());
    }
    let count = options.operands.len();
    let expected = match action {
        "list" | "runtimes" => count == 0,
        "search" => count <= 1,
        "validate" => {
            if options.registry_file.is_some() {
                count == 0
            } else {
                count == 1
            }
        }
        "update" => (1..=2).contains(&count),
        "configure-port" => count == 3,
        "configure" => count == 4,
        "enable-reviewed" | "enable-exact" | "install-reviewed" | "update-reviewed" => count == 2,
        "inspect" | "config" | "init" | "publish" | "install" | "enable" | "disable" | "remove" => {
            count == 1
        }
        _ => return Err("unknown plugin command; use ssmcp plugin --help".into()),
    };
    if !expected {
        return Err("wrong number of plugin arguments; use ssmcp plugin --help".into());
    }
    Ok(options)
}

pub(crate) fn command(args: &[OsString], explicit: Option<&Path>) -> Result<ExitCode> {
    if args.is_empty() || matches!(args, [arg] if arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let action = args[0].to_str().ok_or("plugin command must be UTF-8")?;
    if action == "wasm" {
        return super::plugin_wasm::command(&args[1..]);
    }
    let options = options(action, &args[1..])?;
    if options.system && explicit.is_some() {
        return Err("choose -F FILE or --system".into());
    }
    if action == "runtimes" {
        #[cfg(target_os = "android")]
        let output = crate::client::android::runtime_plugin::cli_view();
        #[cfg(not(target_os = "android"))]
        let output = json!({"runtimes": [], "supported":false, "platform":std::env::consts::OS});
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(ExitCode::SUCCESS);
    }
    let main = super::commands::absolute(if options.system {
        PathBuf::from(super::SYSTEM_PATH)
    } else {
        explicit.map(Path::to_owned).map_or_else(default_path, Ok)?
    })?;
    let directory = sources::directory(&main);
    if explicit.is_some()
        && matches!(
            action,
            "install"
                | "enable"
                | "disable"
                | "update"
                | "remove"
                | "configure-port"
                | "configure"
                | "enable-reviewed"
                | "enable-exact"
                | "install-reviewed"
                | "update-reviewed"
        )
        && !main.is_file()
    {
        return Err("explicit -F FILE must select an existing main configuration file".into());
    }
    let (registry, registry_source) = if action == "validate" && options.registry_file.is_some() {
        (BTreeMap::new(), "file")
    } else {
        load_registry(&options)?
    };
    let output = match action {
        "search" => {
            let query = options
                .operands
                .first()
                .map_or(String::new(), |s| s.trim().to_ascii_lowercase());
            let mut matched: Vec<(u8, &Manifest)> = registry
                .values()
                .filter_map(|manifest| {
                    let transports = declared_transports(manifest);
                    if let Some(expected) = &options.transport
                        && !transports.iter().any(|t| t == expected)
                    {
                        return None;
                    }
                    if let Some(expected_tag) = &options.tag
                        && !manifest
                            .tags
                            .iter()
                            .any(|t| t.eq_ignore_ascii_case(expected_tag))
                    {
                        return None;
                    }
                    let rank = search_rank(manifest, &query, &transports)?;
                    Some((rank, manifest))
                })
                .collect();
            matched.sort_by(|(a_rank, a), (b_rank, b)| a_rank.cmp(b_rank).then(a.id.cmp(&b.id)));
            let plugins: Vec<Value> = matched.into_iter().map(|(_, m)| summary(m)).collect();
            json!({
                "plugins": plugins,
                "total": plugins.len(),
                "source": registry_source
            })
        }
        "list" => list(&directory)?,
        "config" => {
            let id = &options.operands[0];
            check_id(id)?;
            let local = if !options.registry && ensure_directory(&directory, false)? {
                installed(&directory, id)?
            } else {
                None
            };
            if let Some(plugin) = local {
                configuration_view(
                    &plugin.manifest,
                    &registry,
                    "installed",
                    Some(plugin.enabled),
                )?
            } else {
                let manifest = registry
                    .get(id)
                    .ok_or("plugin is neither installed nor in the bundled registry")?;
                configuration_view(manifest, &registry, "registry", None)?
            }
        }
        "inspect" => {
            let operand = &options.operands[0];
            let manifest = if options.update_preview {
                check_id(operand)?;
                let local = if ensure_directory(&directory, false)? {
                    installed(&directory, operand)?
                } else {
                    None
                };
                registry_update_manifest(operand, local.as_ref().map(|p| &p.manifest), &registry)?
            } else if options.registry
                || options.registry_file.is_some()
                || options.registry_url.is_some()
            {
                check_id(operand)?;
                registry
                    .get(operand)
                    .cloned()
                    .ok_or("plugin is not in the selected registry")?
            } else if check_id(operand).is_ok() && ensure_directory(&directory, false)? {
                installed(&directory, operand)?
                    .map(|p| p.manifest)
                    .map_or_else(|| from_operand(operand, &registry), Ok)?
            } else {
                from_operand(operand, &registry)?
            };
            if options.fingerprint {
                json!({"fingerprint": fingerprint(&manifest)?, "manifest": manifest})
            } else {
                serde_json::to_value(manifest)?
            }
        }
        "validate" => {
            if let Some(reg_path) = &options.registry_file {
                let bytes = read_registry_file_bytes(Path::new(reg_path))?;
                let digest = if let Some(expected) = &options.registry_sha256 {
                    verify_sha256(&bytes, expected)?
                } else {
                    sha256_hex(&bytes)
                };
                let (parsed, map) = parse_registry_bytes(&bytes, "file")?;
                let ids: Vec<&str> = parsed.plugins.iter().map(|p| p.id.as_str()).collect();
                json!({
                    "valid": true,
                    "schema_version": parsed.schema_version,
                    "count": map.len(),
                    "sha256": digest,
                    "ids": ids
                })
            } else {
                let manifest = manifest_file(Path::new(&options.operands[0]))?;
                json!({"valid":true,"id":manifest.id,"version":manifest.version})
            }
        }
        "publish" => {
            let manifest = manifest_file(Path::new(&options.operands[0]))?;
            if let Some(target_path) = &options.into_registry {
                let target = Path::new(target_path);
                let mut reg = match fs::symlink_metadata(target) {
                    Ok(meta) => {
                        if !meta.file_type().is_file() {
                            return Err("target registry path must be a regular file".into());
                        }
                        let bytes = read_registry_file_bytes(target)?;
                        parse_registry_bytes(&bytes, "target")?.0
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Registry {
                        schema_version: 1,
                        plugins: Vec::new(),
                    },
                    Err(error) => return Err(error.into()),
                };
                let mut previous_version = None;
                let mut changed = true;
                if let Some(existing) = reg.plugins.iter_mut().find(|p| p.id == manifest.id) {
                    previous_version = Some(existing.version.clone());
                    if *existing == manifest {
                        changed = false;
                    } else {
                        *existing = manifest.clone();
                    }
                } else {
                    reg.plugins.push(manifest.clone());
                }
                let mut serialized = serde_json::to_string_pretty(&reg)?;
                serialized.push('\n');
                parse_registry_bytes(serialized.as_bytes(), "updated")?;
                if changed {
                    if let Some(parent) = target.parent()
                        && !parent.as_os_str().is_empty()
                    {
                        fs::create_dir_all(parent)?;
                    }
                    editor::replace(target, &serialized)?;
                }
                json!({
                    "action": "publish-into-registry",
                    "id": manifest.id,
                    "version": manifest.version,
                    "previous_version": previous_version,
                    "fingerprint": fingerprint(&manifest)?,
                    "registry_path": target,
                    "changed": changed,
                    "count": reg.plugins.len()
                })
            } else if options.package {
                let existing = registry.get(&manifest.id);
                let status = match existing {
                    None => "new",
                    Some(old) if old == &manifest => "unchanged",
                    Some(_) => "update",
                };
                json!({
                    "manifest": manifest,
                    "fingerprint": fingerprint(&manifest)?,
                    "mounts": declared_mounts(&manifest),
                    "transports": declared_transports(&manifest),
                    "registry_source": registry_source,
                    "registry_status": status,
                    "existing_version": existing.map(|m| m.version.as_str()),
                    "install_command": format!("ssmcp plugin install ./{}.json", manifest.id)
                })
            } else {
                serde_json::to_value(manifest)?
            }
        }
        "init" => {
            let id = &options.operands[0];
            check_id(id)?;
            serde_json::to_value(Manifest {
                schema_version: 1,
                id: id.clone(),
                name: id.clone(),
                version: "0.1.0".into(),
                description: "Describe the MCP service and installation requirements".into(),
                homepage: "https://example.com/".into(),
                author: None,
                license: None,
                tags: vec!["stdio".into()],
                config: format!(
                    "[mounts]\n\"/{id}\" = \"resource:/{id}\"\n\n[resources.\"/{id}\"]\ntype = \"stdio\"\ncommand = \"my-mcp-server\"\nargs = []\n"
                ),
            })?
        }
        _ => mutate(action, &options, &main, &directory, &registry)?,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(ExitCode::SUCCESS)
}

fn mutate(
    action: &str,
    options: &Options,
    main: &Path,
    directory: &Path,
    registry: &BTreeMap<String, Manifest>,
) -> Result<Value> {
    let is_install = matches!(action, "install" | "install-reviewed");
    let install = if action == "install-reviewed" {
        let id = &options.operands[0];
        check_id(id)?;
        let manifest = registry
            .get(id)
            .ok_or("plugin is not in the bundled registry")?;
        exact_review(&options.operands[1], manifest)?;
        Some(manifest.clone())
    } else if action == "install" {
        Some(from_operand(&options.operands[0], registry)?)
    } else {
        check_id(&options.operands[0])?;
        None
    };
    let id = install
        .as_ref()
        .map_or(options.operands[0].as_str(), |m| m.id.as_str());
    if matches!(action, "enable" | "enable-reviewed" | "enable-exact") && !options.yes {
        return Err("review ssmcp plugin inspect ID, then explicitly pass --yes to enable; executable resources run as the publisher user".into());
    }
    reject_symlink(main)?;
    let parent = main.parent().ok_or("missing configuration directory")?;
    if parent.is_symlink() {
        return Err("configuration parent must not be a symbolic link".into());
    }
    if is_install {
        fs::create_dir_all(parent)?;
    }
    if !ensure_directory(parent, false)? {
        return Err("configuration directory does not exist".into());
    }
    reject_symlink(&main.with_extension("toml.lock"))?;
    let _lock = editor::lock(main)?;
    let present = ensure_directory(directory, false)?;
    if !present && !is_install {
        return Err("plugin is not installed".into());
    }
    let old = installed(directory, id)?;
    let (active, inactive) = paths(directory, id);
    if is_install && old.is_some() {
        return Err("plugin is already installed; use update".into());
    }
    if !is_install && old.is_none() {
        return Err("plugin is not installed".into());
    }
    let snapshot = sources::Snapshot::read(main)?;
    let output = match action {
        "install" | "install-reviewed" => {
            let manifest = install.as_ref().ok_or("missing install manifest")?;
            let enabled = options.enable;
            validate_change(main, &snapshot, None, Some(manifest), enabled)?;
            ensure_directory(directory, true)?;
            let target = if enabled { &active } else { &inactive };
            if installed(directory, id)?.is_some() || sources::Snapshot::read(main)? != snapshot {
                return Err("configuration changed on disk; retry".into());
            }
            review(manifest, enabled)?;
            create_record(target, &manifest.serialized()?)?;
            receipt(manifest, enabled, target, true, action)
        }
        "enable" | "disable" | "enable-reviewed" | "enable-exact" => {
            let old = old.as_ref().ok_or("missing plugin")?;
            if action == "enable-reviewed" {
                exact_review(&options.operands[1], &old.manifest)?;
                if !reviewed_preset(&serde_json::to_value(&old.manifest)?) {
                    return Err("reviewed plugin changed; inspect again".into());
                }
            }
            if action == "enable-exact" {
                exact_review(&options.operands[1], &old.manifest)?;
            }
            let enabled = action != "disable";
            if old.enabled == enabled {
                receipt(&old.manifest, old.enabled, &old.path, false, action)
            } else {
                let target = if enabled { &active } else { &inactive };
                if enabled {
                    validate_change(main, &snapshot, Some(old), Some(&old.manifest), true)?;
                } else {
                    validate_change(main, &snapshot, Some(old), None, false)?;
                }
                if read_regular(&old.path)?.as_deref() != Some(&old.contents)
                    || !matches!(fs::symlink_metadata(target), Err(ref error) if error.kind() == io::ErrorKind::NotFound)
                    || sources::Snapshot::read(main)? != snapshot
                {
                    return Err("configuration changed on disk; retry".into());
                }
                if enabled {
                    review(&old.manifest, true)?;
                }
                fs::rename(&old.path, target)?;
                sync_directory(directory)?;
                receipt(&old.manifest, enabled, target, true, action)
            }
        }
        "configure-port" | "configure" => {
            let old = old.as_ref().ok_or("missing plugin")?;
            let (key, expected, value) = if action == "configure" {
                (
                    options.operands[1].as_str(),
                    &options.operands[2],
                    &options.operands[3],
                )
            } else {
                ("port", &options.operands[1], &options.operands[2])
            };
            if key != "port" || id != "p2mcp" {
                return Err("unsupported plugin setting; inspect plugin config first".into());
            }
            let expected: u16 = expected
                .parse()
                .map_err(|_| "expected port must be an integer between 1 and 65535")?;
            let port: u16 = value
                .parse()
                .map_err(|_| "port must be an integer between 1 and 65535")?;
            if old.enabled || p2mcp_port(&old.manifest) != Some(expected) {
                return Err("disable and inspect the reviewed p2mcp preset first".into());
            }
            let manifest = p2mcp_manifest(port)?;
            validate_change(main, &snapshot, Some(old), Some(&manifest), false)?;
            if read_regular(&old.path)?.as_deref() != Some(&old.contents)
                || sources::Snapshot::read(main)? != snapshot
            {
                return Err("configuration changed on disk; retry".into());
            }
            let changed = old.manifest != manifest;
            if changed {
                editor::replace(&old.path, &manifest.serialized()?)?;
            }
            receipt(&manifest, false, &old.path, changed, action)
        }
        "update" | "update-reviewed" => {
            let old = old.as_ref().ok_or("missing plugin")?;
            let manifest = if action == "update-reviewed" {
                let planned = registry_update_manifest(id, Some(&old.manifest), registry)?;
                exact_review(&options.operands[1], &planned)?;
                planned
            } else if let Some(file) = options.operands.get(1) {
                manifest_file(Path::new(file))?
            } else {
                registry_update_manifest(id, Some(&old.manifest), registry)
                    .map_err(|_| "not in bundled registry; supply a local manifest")?
            };
            if manifest.id != id {
                return Err("updated manifest id must match the installed plugin id".into());
            }
            if old.manifest == manifest {
                receipt(&old.manifest, old.enabled, &old.path, false, action)
            } else {
                if old.enabled && !options.yes {
                    return Err(
                        "review updated manifest and pass --yes to replace an active plugin".into(),
                    );
                }
                validate_change(main, &snapshot, Some(old), Some(&manifest), old.enabled)?;
                if read_regular(&old.path)?.as_deref() != Some(&old.contents)
                    || sources::Snapshot::read(main)? != snapshot
                {
                    return Err("configuration changed on disk; retry".into());
                }
                review(&manifest, old.enabled)?;
                editor::replace(&old.path, &manifest.serialized()?)?;
                receipt(&manifest, old.enabled, &old.path, true, action)
            }
        }
        "remove" => {
            let old = old.as_ref().ok_or("missing plugin")?;
            if old.enabled {
                validate_change(main, &snapshot, Some(old), None, false)?;
            }
            if read_regular(&old.path)?.as_deref() != Some(&old.contents)
                || sources::Snapshot::read(main)? != snapshot
            {
                return Err("configuration changed on disk; retry".into());
            }
            fs::remove_file(&old.path)?;
            sync_directory(directory)?;
            receipt(&old.manifest, false, &old.path, true, action)
        }
        _ => unreachable!("validated plugin action"),
    };
    if output["enabled"] == true && output["changed"] == true {
        eprintln!(
            "Plugin enabled: an existing publisher may reload it. Tools run with the publisher's OS permissions."
        );
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(config: &str) -> Manifest {
        Manifest {
            schema_version: 1,
            id: "test-tool".into(),
            name: "Test".into(),
            version: "1.0.0".into(),
            description: "fixture".into(),
            homepage: "https://example.com/".into(),
            author: None,
            license: None,
            tags: Vec::new(),
            config: config.into(),
        }
    }

    const VALID: &str = "[mounts]\n\"/test-tool\"=\"resource:/test-tool\"\n[resources.\"/test-tool\"]\ntype=\"stdio\"\ncommand=\"test-server\"\nargs=[]\n";

    #[test]
    fn registry_manifests_validate() {
        let registry = registry().unwrap();
        assert!(registry.contains_key("p2mcp"));
        assert!(registry.contains_key("desktop-commander"));
    }

    #[test]
    fn version_refresh_retains_safe_port_without_reviewing_old_metadata() {
        let registry = registry().unwrap();
        let mut old = p2mcp_manifest(7399).unwrap();
        old.version = "0.9.0".into();
        assert_eq!(p2mcp_port(&old), None);
        assert!(!reviewed_preset(&serde_json::to_value(&old).unwrap()));
        let refreshed = registry_update_manifest("p2mcp", Some(&old), &registry).unwrap();
        assert_eq!(refreshed.version, registry["p2mcp"].version);
        assert_eq!(p2mcp_port(&refreshed), Some(7399));
    }

    #[test]
    fn http_plugins_require_literal_loopback_without_query_credentials_or_fragment() {
        for (url, valid) in [
            ("http://localhost:7330/mcp", true),
            ("http://127.0.0.1:7330/mcp", true),
            ("http://[::1]:7330/mcp", true),
            ("https://127.0.0.1:7330/mcp", false),
            ("http://example.com:7330/mcp", false),
            ("http://127.0.0.1:7330/mcp?secret=query", false),
            ("http://127.0.0.1:7330/mcp#fragment", false),
            ("http://user:password@127.0.0.1:7330/mcp", false),
            ("http://127.0.0.1:0/mcp", false),
        ] {
            let config = VALID.replace(
                "type=\"stdio\"\ncommand=\"test-server\"\nargs=[]",
                &format!("type=\"streamable-http\"\nurl={url:?}"),
            );
            assert_eq!(manifest(&config).validate().is_ok(), valid, "{url}");
        }
    }

    #[test]
    fn manifest_rejects_non_plugin_permissions_and_credentials() {
        assert!(manifest(VALID).validate().is_ok());
        for config in [
            VALID.replace("/test-tool", "/other"),
            VALID.replace("resource:/test-tool", "/etc"),
            format!("{VALID}\nenv_vars=[\"TOKEN\"]\n"),
            format!("{VALID}\ncwd=\"/home\"\n"),
            VALID.replace("test-server", "${TOKEN}"),
            VALID.replace("stdio", "network"),
            format!("{VALID}\n[hosts.\"a@example.com\"]\n"),
            VALID.replace("resource:/test-tool", "resource:/test-tool/sub"),
            VALID.replace(
                "type=\"stdio\"\ncommand=\"test-server\"\nargs=[]",
                "type=\"streamable-http\"\nurl=\"https://example.com/mcp\"",
            ),
        ] {
            assert!(manifest(&config).validate().is_err(), "{config}");
        }
        for id in ["../escape", "test/other", "_users", "Bad", "test-", ""] {
            assert!(check_id(id).is_err(), "{id}");
        }
    }

    #[test]
    fn bundled_registry_includes_expanded_official_presets() {
        let registry = registry().unwrap();
        for id in [
            "p2mcp",
            "desktop-commander",
            "mcp-memory",
            "mcp-sequential-thinking",
            "mcp-fetch",
            "mcp-git",
        ] {
            let plugin = registry.get(id).expect(id);
            assert!(!plugin.tags.is_empty(), "{id} should declare tags");
            assert!(!declared_transports(plugin).is_empty());
        }
    }

    #[test]
    fn manifest_validates_tags_and_rejects_duplicates_or_bad_format() {
        let mut ok = manifest(VALID);
        ok.tags = vec!["coding".into(), "mcp-2".into()];
        assert!(ok.validate().is_ok());

        let mut dup = manifest(VALID);
        dup.tags = vec!["coding".into(), "coding".into()];
        assert!(dup.validate().is_err());

        for bad in ["", "Upper", "-lead", "trail-", "bad space", "a/b"] {
            let mut m = manifest(VALID);
            m.tags = vec![bad.into()];
            assert!(m.validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn search_ranking_prefers_exact_and_prefix_matches_and_multi_token() {
        let reg = registry().unwrap();
        let p2mcp = &reg["p2mcp"];
        let git = &reg["mcp-git"];
        assert_eq!(
            search_rank(p2mcp, "p2mcp", &declared_transports(p2mcp)),
            Some(0)
        );
        assert_eq!(
            search_rank(p2mcp, "p2m", &declared_transports(p2mcp)),
            Some(1)
        );
        assert_eq!(
            search_rank(git, "git stdio", &declared_transports(git)),
            Some(3)
        );
        assert_eq!(
            search_rank(p2mcp, "git stdio", &declared_transports(p2mcp)),
            None
        );
    }

    #[test]
    fn registry_url_rejects_non_https_and_credentials() {
        assert!(validate_registry_url("https://example.com/registry.json").is_ok());
        assert!(validate_registry_url("http://example.com/registry.json").is_err());
        assert!(validate_registry_url("https://user:pass@example.com/registry.json").is_err());
        assert!(verify_sha256(b"hello", "not-a-digest").is_err());
        let expected = sha256_hex(b"hello");
        assert_eq!(verify_sha256(b"hello", &expected).unwrap(), expected);
    }
}
