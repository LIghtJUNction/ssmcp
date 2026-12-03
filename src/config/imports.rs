use axum::http::{HeaderMap, HeaderName, HeaderValue, Uri, header};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use super::{Mount, Stdio, home_dir, valid_mount, valid_upstream};
use crate::Result;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Import {
    path: PathBuf,
    prefix: String,
    mount: Option<toml::Spanned<bool>>,
}

impl Import {
    pub(super) fn mount_order(&self) -> Option<usize> {
        let enabled = self.mount.as_ref().filter(|value| *value.get_ref())?;
        Some(enabled.span().start)
    }

    pub(super) fn source(&self) -> String {
        format!("[[imports]] path={:?} prefix={:?}", self.path, self.prefix)
    }
}

pub(super) type Catalog = BTreeMap<String, Arc<Resource>>;

pub(crate) struct Resource {
    declaration: Value,
    directory: PathBuf,
    resolved: OnceLock<Mount>,
}

impl Resource {
    pub(crate) fn resolve(&self) -> Result<&Mount> {
        if let Some(mount) = self.resolved.get() {
            return Ok(mount);
        }
        let mount = read_mount(&self.declaration, &self.directory)?;
        Ok(self.resolved.get_or_init(|| mount))
    }
}

impl Resource {
    pub(super) fn declaration(&self) -> &Value {
        &self.declaration
    }
}

pub(super) fn load(base: &Path, imports: &[Import]) -> Result<Catalog> {
    let mut catalog = Catalog::new();
    for import in imports {
        if !valid_mount(&import.prefix) {
            return Err(format!("invalid import prefix {:?}", import.prefix).into());
        }
        let file = if let Ok(relative) = import.path.strip_prefix("~") {
            home_dir()
                .ok_or("cannot expand ~ in an import path")?
                .join(relative)
        } else {
            base.join(&import.path)
        };
        let input =
            fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        let servers =
            read_servers(&file, &input).map_err(|error| format!("{}: {error}", file.display()))?;
        let prefix = import.prefix.trim_end_matches('/');
        let directory = file.parent().unwrap_or(base);
        for (name, server) in servers {
            let resource = format!("{prefix}/{name}");
            if !name.contains('/') && valid_mount(&resource) && enabled(&server) {
                catalog.insert(
                    resource,
                    Arc::new(Resource {
                        declaration: server,
                        directory: directory.to_owned(),
                        resolved: OnceLock::new(),
                    }),
                );
            }
        }
    }
    Ok(catalog)
}

pub(super) fn resolve(catalog: &Catalog, resource: &str) -> Result<Mount> {
    let server = catalog
        .get(resource)
        .ok_or_else(|| format!("unknown imported resource {resource:?}"))?;
    Ok(Mount::Imported(server.clone()))
}

fn enabled(server: &Value) -> bool {
    server.get("enabled").and_then(Value::as_bool) != Some(false)
        && server.get("disabled").and_then(Value::as_bool) != Some(true)
}

fn read_servers(path: &Path, input: &str) -> Result<serde_json::Map<String, Value>> {
    let servers = match path.extension().and_then(|extension| extension.to_str()) {
        Some("toml") => {
            let document: toml::Value =
                toml::from_str(input).map_err(|error: toml::de::Error| {
                    format!(
                        "invalid TOML (byte {})",
                        error.span().map_or(0, |span| span.start)
                    )
                })?;
            let servers = document
                .get("mcp_servers")
                .ok_or("missing [mcp_servers] table")?;
            serde_json::to_value(servers)?
        }
        Some("json") => {
            let mut document: Value = serde_json::from_str(input).map_err(|error| {
                format!(
                    "invalid JSON at line {}, column {}",
                    error.line(),
                    error.column()
                )
            })?;
            let root = document.as_object_mut().ok_or("expected a JSON object")?;
            root.remove("mcpServers")
                .or_else(|| root.remove("servers"))
                .ok_or("missing mcpServers or servers object")?
        }
        _ => return Err("expected a .toml or .json import".into()),
    };
    match servers {
        Value::Object(servers) => Ok(servers),
        _ => Err("MCP servers must be an object or table".into()),
    }
}

pub(super) fn read_mount(server: &Value, directory: &Path) -> Result<Mount> {
    let transport = server
        .get("type")
        .map(|kind| kind.as_str().ok_or("transport type must be a string"))
        .transpose()?;
    if transport == Some("stdio") || (transport.is_none() && server.get("command").is_some()) {
        return read_stdio(server, directory).map(Mount::Stdio);
    }
    if transport.is_some_and(|kind| !matches!(kind, "http" | "streamable-http")) {
        return Err("expected a stdio or Streamable HTTP server".into());
    }
    if server.get("http_headers_helper").is_some() {
        return Err("command-based header helpers are unsupported".into());
    }
    let url = server
        .get("httpUrl")
        .or_else(|| server.get("url"))
        .and_then(Value::as_str)
        .ok_or("missing HTTP URL")?;
    let url = expand(url)?;
    if url.contains('#') {
        return Err("HTTP URL has a fragment".into());
    }
    let mut uri: Uri = url.parse().map_err(|_| "invalid HTTP URL")?;
    if let Some(authority) = uri.authority()
        && authority.host().eq_ignore_ascii_case("localhost")
        && (authority.as_str().eq_ignore_ascii_case("localhost") || authority.port_u16().is_some())
        && !authority.as_str().contains('@')
    {
        let port = authority.port_u16();
        let mut parts = uri.into_parts();
        parts.authority = Some(match port {
            Some(port) => format!("127.0.0.1:{port}").parse()?,
            None => "127.0.0.1".parse()?,
        });
        uri = Uri::from_parts(parts)?;
    }
    if !valid_upstream(&uri) {
        return Err("requires a loopback HTTP URL without a query".into());
    }

    let mut headers = HeaderMap::new();
    for field in ["headers", "http_headers", "env_http_headers"] {
        if let Some(values) = server.get(field) {
            let values = values
                .as_object()
                .ok_or("request headers must be an object")?;
            for (name, value) in values {
                let value = value
                    .as_str()
                    .ok_or("request header values must be strings")?;
                let value = if field == "env_http_headers" {
                    read_env(value, None)?
                } else {
                    expand(value)?
                };
                insert_header(
                    &mut headers,
                    HeaderName::from_bytes(name.as_bytes())?,
                    &value,
                )?;
            }
        }
    }
    let token_file = server.get("bearer_token_file");
    if token_file.is_some() && server.get("bearer_token_env_var").is_some() {
        return Err("choose either bearer_token_file or bearer_token_env_var".into());
    }
    if let Some(path) = token_file {
        let path = PathBuf::from(expanded_string(path)?);
        let path = if let Ok(relative) = path.strip_prefix("~") {
            home_dir()
                .ok_or("cannot determine the bearer token home directory")?
                .join(relative)
        } else {
            directory.join(path)
        };
        insert_header(
            &mut headers,
            header::AUTHORIZATION,
            &format!("Bearer {}", private_token(&path)?),
        )?;
    }
    if let Some(token) = server.get("bearer_token_env_var") {
        let name = token
            .as_str()
            .ok_or("bearer_token_env_var must be a string")?;
        let token = read_env(name, None)?;
        insert_header(
            &mut headers,
            header::AUTHORIZATION,
            &format!("Bearer {token}"),
        )?;
    }
    Ok(Mount::Http { uri, headers })
}

fn private_token(path: &Path) -> Result<String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|error| {
        format!(
            "could not open bearer token file {}: {error}",
            path.display()
        )
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err("bearer token file must be a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no arguments and has no side effects.
        let uid = unsafe { libc::geteuid() };
        if metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
            return Err("bearer token file must be private and owned by the publisher user".into());
        }
    }
    let mut token = String::new();
    file.take(4097).read_to_string(&mut token)?;
    let token = token.strip_suffix('\n').unwrap_or(&token);
    let token = token.strip_suffix('\r').unwrap_or(token);
    if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid bearer token file contents".into());
    }
    Ok(token.to_owned())
}

fn read_stdio(server: &Value, directory: &Path) -> Result<Stdio> {
    let command = expanded_string(server.get("command").ok_or("missing stdio command")?)?;
    if command.is_empty() {
        return Err("empty stdio command".into());
    }
    let args = match server.get("args") {
        Some(args) => args
            .as_array()
            .ok_or("stdio args must be an array")?
            .iter()
            .map(expanded_string)
            .collect::<Result<Vec<_>>>()?,
        None => Vec::new(),
    };
    let env = match server.get("env") {
        Some(env) => env
            .as_object()
            .ok_or("stdio env must be an object")?
            .iter()
            .map(|(name, value)| {
                if !valid_env_name(name) {
                    return Err("invalid stdio environment variable name".into());
                }
                Ok((name.clone(), expanded_string(value)?))
            })
            .collect::<Result<BTreeMap<_, _>>>()?,
        None => BTreeMap::new(),
    };
    let cwd = match server.get("cwd") {
        Some(cwd) => directory.join(expanded_string(cwd)?),
        None => directory.to_owned(),
    };
    let command = if Path::new(&command).components().count() > 1 {
        cwd.join(command).into_os_string()
    } else {
        command.into()
    };
    Ok(Stdio {
        command,
        args,
        env,
        cwd,
    })
}

fn expanded_string(value: &Value) -> Result<String> {
    let value = expand(value.as_str().ok_or("expected a string")?)?;
    if value.contains('\0') {
        return Err("a stdio setting contains a NUL character".into());
    }
    Ok(value)
}

fn insert_header(headers: &mut HeaderMap, name: HeaderName, value: &str) -> Result<()> {
    if matches!(
        name.as_str(),
        "host"
            | "origin"
            | "connection"
            | "content-length"
            | "expect"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "mcp-session-id"
            | "mcp-protocol-version"
            | "last-event-id"
    ) {
        return Err("imported header conflicts with HTTP or MCP routing".into());
    }
    let mut value = HeaderValue::from_str(value)?;
    value.set_sensitive(true);
    headers.insert(name, value);
    Ok(())
}

fn expand(mut input: &str) -> Result<String> {
    let mut output = String::new();
    while let Some((before, tail)) = input.split_once("${") {
        output.push_str(before);
        let (expression, rest) = tail
            .split_once('}')
            .ok_or("unfinished environment reference")?;
        let (name, fallback) = expression
            .split_once(":-")
            .map_or((expression, None), |(name, value)| (name, Some(value)));
        output.push_str(&read_env(name, fallback)?);
        input = rest;
    }
    output.push_str(input);
    Ok(output)
}

fn read_env(name: &str, fallback: Option<&str>) -> Result<String> {
    if !valid_env_name(name) {
        return Err("invalid environment variable reference".into());
    }
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => fallback
            .map(str::to_owned)
            .ok_or_else(|| format!("environment variable {name} is unset").into()),
        Err(env::VarError::NotUnicode(_)) => {
            Err(format!("environment variable {name} is not valid UTF-8").into())
        }
    }
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
