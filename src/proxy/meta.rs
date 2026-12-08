//! The mount browser and its single, session-scoped shell tool.

mod downstream;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use axum::{
    body::to_bytes,
    extract::Request,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{sync::Mutex as AsyncMutex, time::Instant};

use super::{
    Proxy,
    mcp::{
        new_id, protocol_version, reply, request_id, rpc_error, session_id, valid_protocol_header,
    },
};
use crate::{
    Result,
    config::{
        Mount, Mounts,
        native::{self, NativeMount, WriteAction},
    },
};
use downstream::Downstream;

const SESSION_LIMIT: usize = 64;
const TOTAL_SESSION_LIMIT: usize = 4096;
const FRAME_LIMIT: usize = 8;
const IDLE_TIMEOUT: Duration = Duration::from_mins(5);
const MESSAGE_LIMIT: usize = 1024 * 1024;
const SKILLS_PATH: &str = "/SKILLS.md";
pub(crate) const SKILLS: &str = include_str!("../../SKILLS.md");
const HELP: &str = "help                         Show this help
read /SKILLS.md              Read the built-in usage guide at the resource-tree root
ls [path]                    List immediate children or show file metadata
read [path]                  Read a mounted UTF-8 file; JSON offset/limit reads a byte range
edit {\"path\":\"…\",\"old_text\":\"…\",\"new_text\":\"…\"}  Change one exact match in a UTF-8 file
write {\"path\":\"…\",\"text\":\"…\"}     Overwrite an existing mounted file
create {\"path\":\"…\",\"text\":\"…\"}    Create a file inside a mounted directory
append {\"path\":\"…\",\"text\":\"…\"}    Append to an existing mounted file
Use {\"path\":\"…\"} with ls, cd, chroot, exec, enter or read to preserve whitespace in filenames.
For edit, include surrounding text if there are multiple matches. Set new_text to an empty string to delete the match.
Add \"encoding\":\"base64\" for binary reads, or give \"base64\" instead of \"text\" with write, create or append.
For ranged reads, use next_offset for the next call; each limit is 1..262144 bytes.
cd [path]                    Change directory; omit path to return to the root
chroot <path>                Set the session root to a directory and enter it
exec [path]                  Replace the current MCP and list its tools; omit path to deselect it
enter <path>                 Enter a mounted MCP and keep the current shell for exit
exit                         Return to the previous shell
call <tool> [JSON object]    Call a tool on the selected MCP
call /mount <tool> [JSON object]  Call a mounted MCP without selecting it
resume <context> <command>   Continue a shell in a new MCP session using the context returned by exec";

pub(super) struct Sessions {
    entries: Mutex<HashMap<String, Entry>>,
    contexts: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    owner: String,
    endpoint: String,
    activity: Instant,
    shell: Arc<AsyncMutex<Shell>>,
}

impl Sessions {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            contexts: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn contains(&self, owner: &str, headers: &HeaderMap) -> bool {
        session_id(headers).ok().flatten().is_some_and(|id| {
            self.entries
                .lock()
                .expect("meta registry poisoned")
                .get(&id)
                .is_some_and(|entry| entry.owner == owner)
        })
    }

    pub(super) fn touch(&self, owner: &str, endpoint: &str, headers: &HeaderMap) -> bool {
        let Ok(Some(id)) = session_id(headers) else {
            return false;
        };
        let mut entries = self.entries.lock().expect("meta registry poisoned");
        let Some(entry) = entries
            .get_mut(&id)
            .filter(|entry| entry.owner == owner && entry.endpoint == endpoint && live(entry))
        else {
            return false;
        };
        entry.activity = Instant::now();
        true
    }

    pub(super) async fn forward(
        &self,
        proxy: &Arc<Proxy>,
        owner: &str,
        request: Request,
        catalog: Option<&Arc<Mounts>>,
    ) -> Response {
        self.forward_with_root(proxy, owner, request, catalog, None)
            .await
    }

    pub(super) async fn forward_internal(&self, proxy: &Arc<Proxy>, request: Request) -> Response {
        self.forward_with_root(proxy, "ssmcp-internal-meta", request, None, Some("/"))
            .await
    }

    async fn forward_with_root(
        &self,
        proxy: &Arc<Proxy>,
        owner: &str,
        request: Request,
        catalog: Option<&Arc<Mounts>>,
        shell_root: Option<&str>,
    ) -> Response {
        if !valid_protocol_header(request.headers()) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let id = match session_id(request.headers()) {
            Ok(id) => id,
            Err(status) => return status.into_response(),
        };
        let path = request.uri().path().to_owned();
        let method = request.method().clone();
        let shell = if let Some(id) = &id {
            let mut entries = self.entries.lock().expect("meta registry poisoned");
            let Some(entry) = entries
                .get_mut(id)
                .filter(|entry| entry.owner == owner && entry.endpoint == path && live(entry))
            else {
                return StatusCode::NOT_FOUND.into_response();
            };
            entry.activity = Instant::now();
            if method == Method::DELETE {
                entries.remove(id);
                return StatusCode::NO_CONTENT.into_response();
            }
            Some(entry.shell.clone())
        } else {
            None
        };
        if method == Method::GET {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "POST, DELETE")],
            )
                .into_response();
        }
        if method != Method::POST {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let Ok(body) = to_bytes(request.into_body(), MESSAGE_LIMIT).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let Ok(message) = serde_json::from_slice::<Value>(&body) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let Ok(rpc_id) = request_id(&message) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let method = message["method"].as_str().unwrap_or_default();
        let id = message["id"].clone();

        let Some(shell) = shell else {
            if method != "initialize" || rpc_id.is_none() {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let Some(requested) = message["params"]["protocolVersion"].as_str() else {
                return rpc_error(id, -32602, "protocolVersion is required");
            };
            let version = protocol_version(requested);
            let Ok(session) = new_id() else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            };
            let mut entries = self.entries.lock().expect("meta registry poisoned");
            self.reap(&mut entries);
            if entries.len() >= TOTAL_SESSION_LIMIT
                || entries
                    .values()
                    .filter(|entry| entry.owner == owner)
                    .count()
                    >= SESSION_LIMIT
            {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let entry = Entry {
                owner: owner.to_owned(),
                shell: Arc::new(AsyncMutex::new(Shell::new(
                    shell_root.unwrap_or(&path).to_owned(),
                ))),
                endpoint: path,
                activity: Instant::now(),
            };
            entries.insert(session.clone(), entry);
            return reply(
                Ok(Some(json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {
                        "protocolVersion": version,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "ssmcp-meta", "version": env!("CARGO_PKG_VERSION")}
                    }
                }))),
                Some(session),
            );
        };

        if rpc_id.is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        let result = match method {
            "ping" => json!({}),
            "tools/list" => json!({"tools": [{
                "name": "shell",
                    "description": "Run one SSMCP shell command. Read /SKILLS.md once for the fast path. For a known device, list /_hosts/DEVICE directly. Prefer a listed p2mcp mount to control Codex or another harness. Reuse discovered schemas and returned contexts; use help for syntax.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"command": {"type": "string", "description": "One shell command"}},
                    "required": ["command"],
                    "additionalProperties": false
                }
            }]}),
            "tools/call" => {
                let params = &message["params"];
                if params["name"] != "shell" {
                    return rpc_error(id, -32602, "unknown tool");
                }
                let Some(command) = params["arguments"]["command"].as_str() else {
                    return rpc_error(id, -32602, "command must be a string");
                };
                match self
                    .run_shell(proxy, owner, &path, shell, command, catalog)
                    .await
                {
                    Ok(result) => result,
                    Err(error) => json!({
                        "content": [{"type": "text", "text": error.to_string()}],
                        "isError": true
                    }),
                }
            }
            _ => return rpc_error(id, -32601, "method not found"),
        };
        reply(
            Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))),
            None,
        )
    }

    fn reap(&self, entries: &mut HashMap<String, Entry>) {
        entries.retain(|_, entry| live(entry));
    }

    async fn run_shell(
        &self,
        proxy: &Arc<Proxy>,
        owner: &str,
        endpoint: &str,
        mut shared: Arc<AsyncMutex<Shell>>,
        command: &str,
        catalog: Option<&Arc<Mounts>>,
    ) -> Result<Value> {
        let command = command.trim();
        let (verb, rest) = split(command);
        let command = if verb == "resume" {
            let (context, command) = split(rest);
            if context.is_empty() || command.is_empty() {
                return Err("usage: resume <context> <command>".into());
            }
            let mut contexts = self
                .contexts
                .lock()
                .expect("shell context registry poisoned");
            let entry = contexts
                .get_mut(context)
                .filter(|entry| entry.owner == owner && entry.endpoint == endpoint && live(entry))
                .ok_or("shell context is unavailable or expired; run exec again")?;
            entry.activity = Instant::now();
            shared = entry.shell.clone();
            command
        } else {
            command
        };
        let mut shell = shared.lock().await;
        let mut result = shell.run(proxy, command, catalog).await?;
        if matches!(split(command).0, "exec" | "enter" | "cd" | "chroot")
            && (shell.active.is_some()
                || !shell.frames.is_empty()
                || shell.cwd != endpoint
                || shell.root != endpoint
                || shell.context.is_some())
        {
            let mut contexts = self
                .contexts
                .lock()
                .expect("shell context registry poisoned");
            self.reap(&mut contexts);
            if let Some(context) = &shell.context
                && let Some(entry) = contexts.get_mut(context)
            {
                entry.activity = Instant::now();
                result["structuredContent"]["context"] = json!(context);
            } else if contexts.len() < TOTAL_SESSION_LIMIT
                && contexts
                    .values()
                    .filter(|entry| entry.owner == owner)
                    .count()
                    < SESSION_LIMIT
            {
                let context = new_id()?;
                contexts.insert(
                    context.clone(),
                    Entry {
                        owner: owner.to_owned(),
                        endpoint: endpoint.to_owned(),
                        activity: Instant::now(),
                        shell: shared.clone(),
                    },
                );
                result["structuredContent"]["context"] = json!(context);
                shell.context = Some(context);
            } else {
                return Err("too many shell contexts; retry after an idle context expires".into());
            }
            // Meta returns both structured output and its text representation.
            return Ok(output(result["structuredContent"].take()));
        }
        Ok(result)
    }
}

fn live(entry: &Entry) -> bool {
    entry.activity.elapsed() < IDLE_TIMEOUT || entry.shell.try_lock().is_err()
}

pub(super) fn expire_sessions(sessions: Weak<Sessions>) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(30));
        loop {
            timer.tick().await;
            let Some(sessions) = sessions.upgrade() else {
                break;
            };
            let mut entries = sessions.entries.lock().expect("meta registry poisoned");
            sessions.reap(&mut entries);
            drop(entries);
            let mut contexts = sessions
                .contexts
                .lock()
                .expect("shell context registry poisoned");
            sessions.reap(&mut contexts);
        }
    });
}

struct Shell {
    root: String,
    cwd: String,
    active: Option<Downstream>,
    context: Option<String>,
    frames: Vec<Frame>,
}

struct Frame {
    root: String,
    cwd: String,
    active: Option<Downstream>,
}

impl Shell {
    fn new(root: String) -> Self {
        Self {
            cwd: root.clone(),
            root,
            active: None,
            context: None,
            frames: Vec::new(),
        }
    }

    async fn run(
        &mut self,
        proxy: &Arc<Proxy>,
        command: &str,
        catalog: Option<&Arc<Mounts>>,
    ) -> Result<Value> {
        let mounts = catalog.map_or(&proxy.mounts, Arc::as_ref);
        let (verb, arg) = split(command.trim());
        match (verb, arg) {
            ("help", "") => Ok(json!({"content": [{"type": "text", "text": HELP}]})),
            ("ls", input) => {
                let path = self.resolve(&path_arg(input)?)?;
                let proxy = proxy.clone();
                let root = self.root.clone();
                let catalog = catalog.cloned();
                tokio::task::spawn_blocking(move || {
                    let mounts = catalog.as_deref().unwrap_or(&proxy.mounts);
                    list(&proxy, mounts, &root, &path)
                })
                .await?
            }
            ("read", input) => {
                let query = if input.starts_with('{') {
                    serde_json::from_str::<ReadFile>(input)?
                } else {
                    ReadFile::plain(input)
                };
                let path = self.resolve(&query.path)?;
                let range = query.range();
                let chunk = if path == SKILLS_PATH {
                    query.slice(SKILLS.as_bytes())?
                } else {
                    let (mount, relative) = native_target(proxy, &path).ok_or("file not found")?;
                    let mount = mount.clone();
                    let relative = relative.to_owned();
                    tokio::task::spawn_blocking(move || match range {
                        Some((offset, limit)) => mount.read_range(&relative, offset, limit),
                        None => mount.read(&relative).map(whole_chunk),
                    })
                    .await??
                };
                render_read(self.relative(&path), query, chunk)
            }
            ("edit", input) => {
                let arguments: EditFile = serde_json::from_str(input)?;
                let path = self.resolve(&arguments.path)?;
                if is_guide_path(&path) {
                    return Err("the built-in usage guide is read-only".into());
                }
                if proxy.read_only(&path) {
                    return Err("mount is read-only".into());
                }
                let (mount, relative) = native_target(proxy, &path).ok_or("file not found")?;
                let mount = mount.clone();
                let relative = relative.to_owned();
                tokio::task::spawn_blocking(move || {
                    mount.write(
                        &relative,
                        WriteAction::Edit {
                            old: &arguments.old_text,
                            new: &arguments.new_text,
                        },
                    )
                })
                .await??;
                Ok(output(
                    json!({"path": self.relative(&path), "status": "edited"}),
                ))
            }
            (verb @ ("write" | "create" | "append"), input) => {
                let arguments: WriteFile = serde_json::from_str(input)?;
                let bytes = match (arguments.text, arguments.base64) {
                    (Some(text), None) => text.into_bytes(),
                    (None, Some(base64)) => data_encoding::BASE64.decode(base64.as_bytes())?,
                    _ => return Err("provide exactly one of text or base64".into()),
                };
                let path = self.resolve(&arguments.path)?;
                if is_guide_path(&path) {
                    return Err("the built-in usage guide is read-only".into());
                }
                if proxy.read_only(&path) {
                    return Err("mount is read-only".into());
                }
                let (mount, relative) = native_target(proxy, &path).ok_or("file not found")?;
                let mount = mount.clone();
                let relative = relative.to_owned();
                let create = verb == "create";
                let append = verb == "append";
                let status = if create {
                    "created"
                } else if append {
                    "appended"
                } else {
                    "written"
                };
                let appended = tokio::task::spawn_blocking(move || -> Result<_> {
                    if append {
                        return mount.append(&relative, &bytes).map(Some);
                    }
                    let action = if create {
                        WriteAction::Create(&bytes)
                    } else {
                        WriteAction::Replace(&bytes)
                    };
                    mount.write(&relative, action)?;
                    Ok(None)
                })
                .await??;
                let mut result = json!({"path": self.relative(&path), "status": status});
                if let Some((written, size)) = appended {
                    result["bytes_written"] = json!(written);
                    result["size"] = json!(size);
                }
                Ok(output(result))
            }
            ("cd", path) => {
                let directory = if path.is_empty() {
                    self.root.clone()
                } else {
                    self.resolve(&path_arg(path)?)?
                };
                require_directory(proxy, mounts, &directory).await?;
                self.cwd = directory;
                Ok(output(self.location()))
            }
            ("chroot", path) if !path.is_empty() => {
                let directory = self.resolve(&path_arg(path)?)?;
                require_directory(proxy, mounts, &directory).await?;
                self.cwd = directory.clone();
                self.root = directory;
                self.active = None;
                Ok(output(self.location()))
            }
            ("exec", "") => {
                self.active = None;
                Ok(output(self.location()))
            }
            ("enter", "") => Err("usage: enter <path>".into()),
            ("exec" | "enter", target) => {
                if verb == "enter" && self.frames.len() >= FRAME_LIMIT {
                    return Err("shell nesting limit reached; use exit to return one level".into());
                }
                let path = self.resolve(&path_arg(target)?)?;
                let mount = mounts.get(&path).ok_or("mount not found")?;
                if matches!(mount.unrestricted(), Mount::Native(native) if !native.is_directory()) {
                    return Err("use read for a mounted file".into());
                }
                let (cwd, active, tools) = if mount.is_meta() {
                    (path, None, None)
                } else {
                    let mut selected = Downstream::connect(proxy, path).await?;
                    let tools = selected.tools().await?;
                    (self.cwd.clone(), Some(selected), Some(tools))
                };
                if verb == "enter" {
                    self.frames.push(Frame {
                        root: self.root.clone(),
                        cwd: self.cwd.clone(),
                        active: self.active.take(),
                    });
                }
                self.cwd = cwd;
                self.active = active;
                let mut location = self.location();
                if let Some(tools) = tools {
                    location["tools"] = tools;
                }
                Ok(output(location))
            }
            ("exit", "") => {
                let frame = self.frames.pop().ok_or("already at the outermost shell")?;
                self.root = frame.root;
                self.cwd = frame.cwd;
                self.active = frame.active;
                self.validate_active(proxy)?;
                Ok(output(self.location()))
            }
            ("call", arg) => {
                let (mount, call) =
                    split_direct_call(arg).map_or((None, arg), |(path, call)| (Some(path), call));
                let (tool, data) = split(call);
                if tool.is_empty() {
                    return Err(
                        "usage: call <tool> [JSON object] or call /mount <tool> [JSON object]"
                            .into(),
                    );
                }
                let arguments = if data.is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(data)?
                };
                if !arguments.is_object() {
                    return Err("tool arguments must be a JSON object".into());
                }
                if let Some(target) = mount {
                    let path = self.resolve(target)?;
                    let mount = mounts.get(&path).ok_or("mount not found")?;
                    if matches!(mount.unrestricted(), Mount::Native(native) if !native.is_directory())
                    {
                        return Err("use read for a mounted file".into());
                    }
                    if mount.is_meta() {
                        return Err("direct call requires a mounted MCP, not a directory".into());
                    }
                    let mut downstream = Downstream::connect(proxy, path).await?;
                    return downstream.call(tool, arguments).await;
                }
                self.validate_active(proxy)?;
                self.active
                    .as_mut()
                    .ok_or("select a mounted MCP with exec first, or use resume <context> call <tool> from a new session")?
                    .call(tool, arguments)
                    .await
            }
            _ => Err("unknown command or invalid arguments; run help".into()),
        }
    }

    fn validate_active(&mut self, proxy: &Proxy) -> Result<()> {
        if let Some(active) = &self.active
            && let Err(error) = active.validate_mount(proxy)
        {
            self.active = None;
            return Err(error);
        }
        Ok(())
    }

    fn location(&self) -> Value {
        json!({
            "root": self.root,
            "cwd": self.relative(&self.cwd),
            "active": self.active.as_ref().map(|active| self.relative(&active.path))
        })
    }

    fn relative<'a>(&self, path: &'a str) -> &'a str {
        if self.root == "/" {
            path
        } else {
            match path.strip_prefix(&self.root) {
                Some("") => "/",
                Some(relative) => relative,
                None => unreachable!("shell paths stay inside their root"),
            }
        }
    }

    fn resolve(&self, path: &str) -> Result<String> {
        let mut result = if path.starts_with('/') {
            self.root.clone()
        } else {
            self.cwd.clone()
        };
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." if result.len() > self.root.len() => {
                    let end = result.rfind('/').expect("absolute mount path");
                    result.truncate(end.max(1));
                }
                ".." => {}
                segment if native::valid_segment(segment) => {
                    if result != "/" {
                        result.push('/');
                    }
                    result.push_str(segment);
                }
                _ => return Err("invalid mount path".into()),
            }
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePath {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteFile {
    path: String,
    text: Option<String>,
    base64: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditFile {
    path: String,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFile {
    path: String,
    #[serde(default)]
    encoding: ReadEncoding,
    offset: Option<u64>,
    limit: Option<usize>,
}

impl ReadFile {
    fn plain(path: &str) -> Self {
        Self {
            path: path.into(),
            encoding: ReadEncoding::Text,
            offset: None,
            limit: None,
        }
    }

    fn range(&self) -> Option<(u64, usize)> {
        (self.offset.is_some() || self.limit.is_some()).then(|| {
            (
                self.offset.unwrap_or(0),
                self.limit.unwrap_or(native::FILE_LIMIT),
            )
        })
    }

    fn slice(&self, bytes: &[u8]) -> Result<native::ReadChunk> {
        Ok(match self.range() {
            Some((offset, limit)) => native::read_range(
                std::io::Cursor::new(bytes),
                bytes.len() as u64,
                offset,
                limit,
            )?,
            None => whole_chunk(bytes.to_vec()),
        })
    }
}

fn whole_chunk(bytes: Vec<u8>) -> native::ReadChunk {
    native::ReadChunk {
        size: bytes.len() as u64,
        bytes,
        offset: 0,
    }
}

pub(crate) fn read_text_file(path: &str, args: Option<&Value>, text: &str) -> Result<Value> {
    let query = match args {
        Some(args) => ReadFile::deserialize(args)?,
        None => ReadFile::plain(path),
    };
    let chunk = query.slice(text.as_bytes())?;
    render_read(path, query, chunk)
}

fn render_read(path: &str, query: ReadFile, mut chunk: native::ReadChunk) -> Result<Value> {
    let ranged = query.range().is_some();
    if matches!(query.encoding, ReadEncoding::Text)
        && let Err(error) = std::str::from_utf8(&chunk.bytes)
    {
        if ranged
            && error.error_len().is_none()
            && chunk.offset + (chunk.bytes.len() as u64) < chunk.size
        {
            // Leave an incomplete final code point for the next byte offset.
            chunk.bytes.truncate(error.valid_up_to());
            if chunk.bytes.is_empty() {
                return Err("limit is too small for the next UTF-8 character; increase it".into());
            }
        } else {
            return Err(
                "not UTF-8 or offset is inside a character; use next_offset or base64 encoding"
                    .into(),
            );
        }
    }
    let next_offset = chunk.offset + chunk.bytes.len() as u64;
    let (field, content) = match query.encoding {
        ReadEncoding::Text => ("text", String::from_utf8(chunk.bytes)?),
        ReadEncoding::Base64 => ("base64", data_encoding::BASE64.encode(&chunk.bytes)),
    };
    let mut structured = json!({"path": path});
    structured[field] = json!(content);
    if ranged {
        structured["offset"] = json!(chunk.offset);
        structured["next_offset"] = json!(next_offset);
        structured["size"] = json!(chunk.size);
        structured["eof"] = json!(next_offset == chunk.size);
    }
    Ok(json!({
        "content": [{"type": "text", "text": content}],
        "structuredContent": structured
    }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum ReadEncoding {
    #[default]
    Text,
    Base64,
}

fn path_arg(input: &str) -> Result<String> {
    if input.starts_with('{') {
        return Ok(serde_json::from_str::<FilePath>(input)?.path);
    }
    Ok(input.to_owned())
}

pub(super) fn native_target<'a, 'p>(
    proxy: &'a Proxy,
    path: &'p str,
) -> Option<(&'a Arc<NativeMount>, &'p str)> {
    if is_guide_path(path) {
        return None;
    }
    let mut parent = path;
    loop {
        match proxy.mounts.get(parent).map(Mount::unrestricted) {
            Some(Mount::Native(mount)) => {
                return Some((mount, path[parent.len()..].trim_start_matches('/')));
            }
            Some(_) => return None,
            None => {}
        }
        if parent == "/" {
            return None;
        }
        parent = &parent[..parent.rfind('/')?.max(1)];
    }
}

async fn require_directory(proxy: &Proxy, mounts: &Mounts, path: &str) -> Result<()> {
    let directory = if let Some((mount, tail)) = native_target(proxy, path) {
        let mount = mount.clone();
        let tail = tail.to_owned();
        tokio::task::spawn_blocking(move || {
            mount.info(&tail).is_ok_and(|info| info.kind == "directory")
        })
        .await?
    } else {
        is_virtual_directory(mounts, path)
    };
    if directory {
        Ok(())
    } else {
        Err("directory not found".into())
    }
}

fn list(proxy: &Proxy, mounts: &Mounts, root: &str, path: &str) -> Result<Value> {
    if path == SKILLS_PATH {
        return Ok(output(json!({"path": path, "entries": [guide_entry()]})));
    }
    let relative = |path: &str| {
        let local = &path[if root == "/" { 0 } else { root.len() }..];
        if local.is_empty() {
            "/".to_owned()
        } else {
            local.to_owned()
        }
    };
    let make_native = |entry: &str, name: &str, info: native::Info| {
        let mut data = json!(info);
        data["name"] = json!(name);
        data["path"] = json!(relative(entry));
        data["resourceType"] = data["kind"].clone();
        data["readOnly"] = json!(proxy.read_only(entry));
        if proxy.read_only(entry) {
            data["nativePermissions"] = data["permissions"].clone();
            data["permissions"] = json!("read-only");
        }
        data
    };
    let mut entries: Vec<Value> = if let Some((mount, tail)) = native_target(proxy, path) {
        let info = mount.info(tail).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "directory not found".into()
            } else {
                crate::Error::from(error)
            }
        })?;
        if info.kind == "file" {
            vec![make_native(
                path,
                path.rsplit('/').next().unwrap_or(path),
                info,
            )]
        } else {
            let prefix = prefix(path);
            mount
                .entries(tail)?
                .into_iter()
                .map(|(name, info)| make_native(&format!("{prefix}{name}"), &name, info))
                .collect()
        }
    } else {
        if !is_virtual_directory(mounts, path) {
            return Err("directory not found".into());
        }
        let prefix = prefix(path);
        mounts.range(prefix.clone()..)
            .map_while(|(path, mount)| path.strip_prefix(&prefix).map(|name| (path, name, mount)))
            .filter(|(_, name, _)| !name.is_empty() && !name.contains('/'))
            .map(|(path, name, mount)| {
                if let Mount::Native(native) = mount.unrestricted() {
                    return match native.info("") {
                        Ok(info) => make_native(path, name, info),
                        Err(_) => {
                            let kind = if native.is_directory() { "directory" } else { "file" };
                            json!({"name": name, "kind": kind, "resourceType": kind, "path": relative(path), "readOnly": proxy.read_only(path)})
                        }
                    };
                }
                let kind = if is_virtual_directory(mounts, path) { "directory" } else { "mcp" };
                let resource_type = match mount.unrestricted() {
                    Mount::Meta => "meta",
                    Mount::Skills => "skills",
                    Mount::Skill(_) => "skill",
                    Mount::Cli { .. } => "cli2mcp",
                    _ => "mcp",
                };
                json!({"name": name, "kind": kind, "resourceType": resource_type, "path": relative(path), "endpoint": proxy.published_endpoint(path), "readOnly": proxy.read_only(path), "permissions": if proxy.read_only(path) { "read-only" } else { "read-write" }})
            }).collect()
    };
    if path == "/" {
        entries.retain(|entry| entry["name"] != "SKILLS.md");
        entries.push(guide_entry());
        entries.sort_unstable_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    }
    Ok(output(json!({"path": relative(path), "entries": entries})))
}

pub(crate) fn is_guide_path(path: &str) -> bool {
    path == SKILLS_PATH
        || path
            .strip_prefix(SKILLS_PATH)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn guide_entry() -> Value {
    json!({
        "name": "SKILLS.md", "kind": "file", "resourceType": "file",
        "path": SKILLS_PATH, "permissions": "read-only",
        "size": SKILLS.len(), "modifiedAt": null
    })
}

pub(crate) fn split_direct_call(argument: &str) -> Option<(&str, &str)> {
    let (path, call) = split(argument);
    // Keep slash-prefixed tool names valid in the existing call <tool> [JSON] form.
    (path.starts_with('/') && !call.is_empty() && !call.starts_with('{')).then_some((path, call))
}

fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

fn prefix(path: &str) -> String {
    if path == "/" {
        path.to_owned()
    } else {
        format!("{path}/")
    }
}

fn is_virtual_directory(mounts: &Mounts, path: &str) -> bool {
    if path == "/" || mounts.get(path).is_some_and(Mount::is_meta) {
        return true;
    }
    let prefix = prefix(path);
    mounts
        .range(prefix.clone()..)
        .next()
        .is_some_and(|(mount, _)| mount.starts_with(&prefix))
}

fn output(value: Value) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "structuredContent": value})
}

#[cfg(test)]
mod read_only_tests {
    use super::*;

    #[tokio::test]
    async fn readonly_native_mount_lists_and_reads_but_blocks_all_writes() {
        let directory =
            std::env::temp_dir().join(format!("ssmcp-mount-readonly-{}", new_id().unwrap()));
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("note.txt"), "original").unwrap();
        let native = NativeMount::open(&directory, true, false).unwrap();
        let proxy = Proxy::new(
            Mounts::from([
                ("/".into(), Mount::Meta),
                (
                    "/docs".into(),
                    Mount::ReadOnly(Arc::new(Mount::Native(Arc::new(native)))),
                ),
            ]),
            Arc::default(),
        );
        let mut shell = Shell::new("/".into());
        let listing = shell.run(&proxy, "ls /docs", None).await.unwrap();
        assert_eq!(
            listing["structuredContent"]["entries"][0]["permissions"],
            "read-only"
        );
        assert_eq!(listing["structuredContent"]["entries"][0]["readOnly"], true);
        let read = shell
            .run(&proxy, "read /docs/note.txt", None)
            .await
            .unwrap();
        assert_eq!(read["structuredContent"]["text"], "original");
        for command in [
            r#"write {"path":"/docs/note.txt","text":"changed"}"#,
            r#"append {"path":"/docs/note.txt","text":"changed"}"#,
            r#"edit {"path":"/docs/note.txt","old_text":"original","new_text":"changed"}"#,
            r#"create {"path":"/docs/new.txt","text":"changed"}"#,
        ] {
            let error = shell.run(&proxy, command, None).await.unwrap_err();
            assert!(error.to_string().contains("read-only"), "{error}");
        }
        assert_eq!(
            std::fs::read_to_string(directory.join("note.txt")).unwrap(),
            "original"
        );
        assert!(!directory.join("new.txt").exists());
        // Release capability directory handles before deleting the Windows fixture.
        drop(shell);
        drop(proxy);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn shell_cannot_execute_a_readonly_mcp_directly_or_after_selection() {
        let proxy = Proxy::new(
            Mounts::from([
                ("/".into(), Mount::Meta),
                (
                    "/tool".into(),
                    Mount::ReadOnly(Arc::new(Mount::Cli {
                        program: "ssmcp-program-that-must-not-run".into(),
                        cwd: std::env::temp_dir(),
                    })),
                ),
            ]),
            Arc::default(),
        );
        let mut shell = Shell::new("/".into());
        let error = shell
            .run(
                &proxy,
                "call /tool ssmcp-program-that-must-not-run {}",
                None,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("read-only"), "{error}");
        shell.run(&proxy, "exec /tool", None).await.unwrap();
        let error = shell
            .run(&proxy, "call ssmcp-program-that-must-not-run {}", None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("read-only"), "{error}");
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

    fn text_range(text: &str, offset: u64, limit: usize) -> Result<Value> {
        read_text_file(
            "/note",
            Some(&json!({"path": "/note", "offset": offset, "limit": limit})),
            text,
        )
    }

    #[test]
    fn unicode_ranges_advance_only_over_complete_characters() {
        let text = "A你🙂Z";
        let mut offset = 0;
        let mut rebuilt = String::new();
        for (limit, expected, next) in [(3, "A", 1), (4, "你", 4), (4, "🙂", 8), (4, "Z", 9)] {
            let result = text_range(text, offset, limit).unwrap();
            let data = &result["structuredContent"];
            assert_eq!(data["text"], expected);
            assert_eq!(data["offset"], offset);
            assert_eq!(data["next_offset"], next);
            assert_eq!(data["size"], 9);
            assert_eq!(data["eof"], next == 9);
            rebuilt.push_str(data["text"].as_str().unwrap());
            offset = next;
        }
        assert_eq!(rebuilt, text);
        assert!(text_range(text, 1, 1).is_err());
        assert!(text_range(text, 2, 4).is_err());
        let eof = text_range(text, 9, 1).unwrap();
        assert_eq!(eof["structuredContent"]["text"], "");
        assert_eq!(eof["structuredContent"]["eof"], true);
    }

    #[test]
    fn ranges_reject_invalid_utf8_without_losing_bytes() {
        for bytes in [vec![0xff, 0x61], vec![0x61, 0xe4, 0xbd]] {
            let query: ReadFile = serde_json::from_value(json!({
                "path": "/binary", "offset": 0, "limit": 16
            }))
            .unwrap();
            assert!(render_read("/binary", query, whole_chunk(bytes)).is_err());
        }
        let query: ReadFile = serde_json::from_value(json!({
            "path": "/binary", "encoding": "base64", "offset": 1, "limit": 2
        }))
        .unwrap();
        let chunk = query.slice(&[0, 0xff, 0x80, 42]).unwrap();
        let result = render_read("/binary", query, chunk).unwrap();
        assert_eq!(result["structuredContent"]["base64"], "/4A=");
        assert_eq!(result["structuredContent"]["next_offset"], 3);
        assert_eq!(result["structuredContent"]["eof"], false);
    }

    #[test]
    fn guide_and_native_reads_share_parameter_validation() {
        for args in [
            json!({"path": "/note", "limit": 0}),
            json!({"path": "/note", "limit": native::FILE_LIMIT + 1}),
            json!({"path": "/note", "offset": -1}),
            json!({"path": "/note", "offset": 4}),
            json!({"path": "/note", "limit": 1.5}),
            json!({"path": "/note", "unknown": true}),
        ] {
            assert!(read_text_file("/note", Some(&args), "abc").is_err());
        }
        let plain = read_text_file("/note", None, "abc").unwrap();
        assert_eq!(
            plain["structuredContent"],
            json!({"path": "/note", "text": "abc"})
        );
    }
}
