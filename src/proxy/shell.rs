//! The mount browser and its single, session-scoped shell tool.
mod read;
#[cfg(test)]
use read::read_text_file;
#[cfg(test)]
use read::whole_chunk;
pub(crate) use read::{ReadFile, render_read};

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
        self, new_id, protocol_version, reply, request_id, rpc_error, session_id,
        valid_protocol_header,
    },
};
use crate::{
    Result,
    config::{
        Mount, Mounts,
        native::{self, WriteAction},
    },
};

const SESSION_LIMIT: usize = 256;
const TOTAL_SESSION_LIMIT: usize = 4096;
const IDLE_TIMEOUT: Duration = Duration::from_secs(3600);
const MESSAGE_LIMIT: usize = 1024 * 1024;
const HELP: &str = "help                         Show this help\nls [PATH]                    List a directory or inspect a file\nstat PATH                    Show file/directory metadata and octal mode\nread/cat PATH                Read a file; executable MCP files contain their JSON schema\nexec PATH [JSON]             Execute a file with a JSON argument object\nexec {\"path\":\"…\",\"args\":{…}}  Execute a path containing spaces\ncd [PATH]                    Change directory; omit PATH to return to the root\npwd                          Show the current directory\nchroot PATH                  Limit this session to a subtree\nwrite {\"path\":\"…\",\"text\":\"…\"} Atomically replace an existing file\ncreate {\"path\":\"…\",\"text\":\"…\"} Atomically create a new file\nappend {\"path\":\"…\",\"text\":\"…\"} Append to a file\nedit {\"path\":\"…\",\"old_text\":\"…\",\"new_text\":\"…\"} Replace one exact match\nmkdir PATH                   Create a new directory inside a writable mount\nmv {\"path\":\"…\",\"to\":\"…\"}     Rename or move a file or directory within a mount\nrm {\"path\":\"…\",\"recursive\":false} Remove a file or directory inside a writable mount\nUse {\"path\":\"…\"} with ls, stat, cd, chroot or read for paths containing spaces.\nBinary read: {\"path\":\"…\",\"encoding\":\"base64\",\"offset\":0,\"limit\":262144}.\nBinary writes: supply base64 instead of text. Ranged reads return next_offset and eof.\nFiles need r for reads, w for writes and x for execution. Directories need x for lookup,\nr+x for listing, and w+x for atomic create/replace. Execute does not require w.\nresume CONTEXT COMMAND       Resume a saved cwd/root in a new MCP session";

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
                .expect("shell registry poisoned")
                .get(&id)
                .is_some_and(|entry| entry.owner == owner && live(entry))
        })
    }

    pub(super) fn touch(&self, owner: &str, endpoint: &str, headers: &HeaderMap) -> bool {
        let Ok(Some(id)) = session_id(headers) else {
            return false;
        };
        let mut entries = self.entries.lock().expect("shell registry poisoned");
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
        self.forward_with_root(proxy, "ssmcp-internal-filesystem", request, None, Some("/"))
            .await
    }

    pub(super) async fn forward_local(&self, proxy: &Arc<Proxy>, request: Request) -> Response {
        self.forward_with_root(proxy, "ssmcp-local", request, None, Some("/"))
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
        if request.method() != Method::POST && !valid_protocol_header(request.headers()) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let id = match session_id(request.headers()) {
            Ok(id) => id,
            Err(status) => return status.into_response(),
        };
        let path = request.uri().path().to_owned();
        let method = request.method().clone();
        let shell = if let Some(id) = &id {
            let mut entries = self.entries.lock().expect("shell registry poisoned");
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
        let (parts, body) = request.into_parts();
        let Ok(body) = to_bytes(body, MESSAGE_LIMIT).await else {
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

        let modern = match mcp::modern(&parts.headers, &message) {
            Ok(value) => value,
            Err(response) => return *response,
        };
        let shell = if modern {
            Some(Arc::new(AsyncMutex::new(Shell::new(
                shell_root.unwrap_or(&path).to_owned(),
            ))))
        } else {
            shell
        };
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
            let mut entries = self.entries.lock().expect("shell registry poisoned");
            self.reap(&mut entries);
            if entries
                .values()
                .filter(|entry| entry.owner == owner)
                .count()
                >= SESSION_LIMIT
                && let Some(oldest) = entries
                    .iter()
                    .filter(|(_, entry)| entry.owner == owner && entry.shell.try_lock().is_ok())
                    .min_by_key(|(_, entry)| entry.activity)
                    .map(|(id, _)| id.clone())
            {
                entries.remove(&oldest);
            }
            if entries.len() >= TOTAL_SESSION_LIMIT
                && let Some(oldest) = entries
                    .iter()
                    .filter(|(_, entry)| entry.shell.try_lock().is_ok())
                    .min_by_key(|(_, entry)| entry.activity)
                    .map(|(id, _)| id.clone())
            {
                entries.remove(&oldest);
            }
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
                        "serverInfo": mcp::server_info(version == "2025-11-25")
                    }
                }))),
                Some(session),
            );
        };

        if rpc_id.is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        let result = match method {
            "server/discover" if modern => mcp::discover(),
            "ping" => json!({}),
            "tools/list" => {
                json!({"tools": [crate::shell_program::tool(), crate::wait_event::tool()]})
            }
            "tools/call" => {
                let params = &message["params"];
                let tool_name = params["name"].as_str().unwrap_or_default();
                if tool_name == "wait_event" {
                    let wait_req = match crate::wait_event::Request::parse(&params["arguments"]) {
                        Ok(req) => req,
                        Err(error) => return rpc_error(id, -32602, &error),
                    };
                    if modern
                        && shell_root.is_some()
                        && let Some(cwd) = params["_meta"]["app.ssmcp/cwd"].as_str()
                    {
                        let cd = format!("cd {}", json!({"path":cwd}));
                        let changed = shell.lock().await.run(proxy, &cd, catalog).await;
                        if !changed.is_ok_and(|result| {
                            result["isError"] != true && result["structuredContent"]["cwd"] == cwd
                        }) {
                            return rpc_error(id, -32602, "Device working directory unavailable");
                        }
                    }
                    let result = crate::wait_event::run(wait_req, |cmd| {
                        let cmd = cmd.to_owned();
                        let shell = shell.clone();
                        let path = path.clone();
                        async move {
                            self.run_shell(proxy, owner, &path, shell, &cmd, catalog)
                                .await
                                .map_err(|error| error.to_string())
                        }
                    })
                    .await;
                    let mut result = result;
                    if shell_root.is_none()
                        && let Some(format) = mcp::terminal::Format::requested(&message)
                    {
                        format.apply(&mut result);
                    }
                    return mcp::success(&message, result);
                }
                if tool_name != "shell" {
                    return rpc_error(id, -32602, "unknown tool");
                }
                let command = match crate::shell_program::tool_command(&params["arguments"]) {
                    Ok(command) => command,
                    Err(error) => return rpc_error(id, -32602, error),
                };
                if modern
                    && shell_root.is_some()
                    && let Some(cwd) = params["_meta"]["app.ssmcp/cwd"].as_str()
                {
                    let cd = format!("cd {}", json!({"path":cwd}));
                    let changed = shell.lock().await.run(proxy, &cd, catalog).await;
                    if !changed.is_ok_and(|result| {
                        result["isError"] != true && result["structuredContent"]["cwd"] == cwd
                    }) {
                        return rpc_error(id, -32602, "Device working directory unavailable");
                    }
                }
                match self
                    .run_shell(proxy, owner, &path, shell, &command, catalog)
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
        let mut result = result;
        if shell_root.is_none()
            && let Some(format) = mcp::terminal::Format::requested(&message)
        {
            format.apply(&mut result);
        }
        mcp::success(&message, result)
    }

    fn reap(&self, entries: &mut HashMap<String, Entry>) {
        entries.retain(|_, entry| live(entry));
    }

    async fn run_shell(
        &self,
        proxy: &Arc<Proxy>,
        owner: &str,
        endpoint: &str,
        shared: Arc<AsyncMutex<Shell>>,
        command: &str,
        catalog: Option<&Arc<Mounts>>,
    ) -> Result<Value> {
        let command = command.trim_start();
        let (verb, rest) = split(command);
        if verb == "resume" && crate::shell_program::is_batch_command(command) {
            return Err(
                "batch requires the authenticated root shell; resumed sessions are unsupported"
                    .into(),
            );
        }
        let (selected, command) = if verb == "resume" {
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
                .ok_or("shell context is unavailable or expired; use an absolute path")?;
            entry.activity = Instant::now();
            (entry.shell.clone(), command)
        } else {
            (shared.clone(), command)
        };
        // A saved context may narrow this caller's root, but cannot undo chroot.
        // Lock both shells in address order so two sessions can resume one
        // another without deadlocking, and keep the caller confined throughout
        // the operation.
        let current;
        let mut shell;
        if Arc::ptr_eq(&shared, &selected) {
            current = None;
            shell = selected.lock().await;
        } else if (Arc::as_ptr(&shared) as usize) < (Arc::as_ptr(&selected) as usize) {
            current = Some(shared.lock().await);
            shell = selected.lock().await;
        } else {
            shell = selected.lock().await;
            current = Some(shared.lock().await);
        }
        if current
            .as_ref()
            .is_some_and(|current| !within_root(&current.root, &shell.root))
            || !within_root(&shell.root, &shell.cwd)
        {
            return Err("saved context is outside the current root; start a new session".into());
        }
        let mut result = shell.run(proxy, command, catalog).await?;
        if matches!(split(command).0, "cd" | "chroot")
            && result["structuredContent"]["cwd"].is_string()
            && (shell.cwd != endpoint || shell.root != endpoint || shell.context.is_some())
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
                        shell: selected.clone(),
                    },
                );
                result["structuredContent"]["context"] = json!(context);
                shell.context = Some(context);
            } else {
                return Err("too many shell contexts; retry after an idle context expires".into());
            }
            // Return both structured output and its text representation.
            return Ok(output(result["structuredContent"].take()));
        }
        Ok(result)
    }
}

fn within_root(root: &str, path: &str) -> bool {
    root == "/"
        || path == root
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| suffix.starts_with('/'))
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
            let mut entries = sessions.entries.lock().expect("shell registry poisoned");
            sessions.reap(&mut entries);
            if entries.capacity() > entries.len().saturating_mul(2) + 64 {
                entries.shrink_to_fit();
            }
            drop(entries);
            let mut contexts = sessions
                .contexts
                .lock()
                .expect("shell context registry poisoned");
            sessions.reap(&mut contexts);
            if contexts.capacity() > contexts.len().saturating_mul(2) + 64 {
                contexts.shrink_to_fit();
            }
        }
    });
}

pub(super) struct Shell {
    root: String,
    cwd: String,
    context: Option<String>,
    filesystem: super::filesystem::Filesystem,
}

impl Shell {
    pub(super) fn new(root: String) -> Self {
        Self {
            cwd: root.clone(),
            root,
            context: None,
            filesystem: super::filesystem::Filesystem::default(),
        }
    }

    pub(super) async fn run(
        &mut self,
        proxy: &Arc<Proxy>,
        command: &str,
        catalog: Option<&Arc<Mounts>>,
    ) -> Result<Value> {
        let command = crate::shell_program::expand(command);
        if let Some(mut program) = crate::shell_program::Program::parse(&command)? {
            if program.is_batch() && self.root != "/" {
                return Err("batch requires the authenticated root shell".into());
            }
            // Navigation inside a list is local to this call, including on cancellation.
            let mut scoped = Self::new(self.root.clone());
            scoped.cwd.clone_from(&self.cwd);
            while let Some(cmd) = program.next_command()? {
                let operation = Box::pin(scoped.run_one(proxy, &cmd, catalog));
                let result = match program.await_stage(operation).await {
                    Ok(result) => {
                        result.unwrap_or_else(|error| super::local::tool_error(error.to_string()))
                    }
                    Err(_) => crate::shell_program::Program::stage_timeout(),
                };
                program.record(&cmd, result)?;
            }
            return Ok(program.finish());
        }
        self.run_one(proxy, &command, catalog).await
    }

    async fn run_one(
        &mut self,
        proxy: &Arc<Proxy>,
        command: &str,
        catalog: Option<&Arc<Mounts>>,
    ) -> Result<Value> {
        let mounts = catalog.map_or(&proxy.mounts, Arc::as_ref);
        let (verb, arg) = split(command.trim());
        match (verb, arg) {
            ("help", "") => Ok(
                json!({"content":[{"type":"text","text":format!("{HELP}\n{}",crate::shell_program::HELP)}]}),
            ),
            ("pwd", "") => Ok(output(self.location())),
            ("echo", input) => {
                let text = crate::shell_program::echo_text(input)?;
                Ok(json!({
                    "content": [{"type": "text", "text": text}],
                    "structuredContent": {"text": text}
                }))
            }
            ("touch", input) if !input.is_empty() => {
                let path = self.resolve(&path_arg(input)?)?;
                if self.filesystem.stat(proxy, mounts, &path).await.is_ok() {
                    return Ok(output(
                        json!({"path":self.relative(&path),"status":"exists"}),
                    ));
                }
                if !direct_file(mounts, &path) {
                    self.filesystem
                        .check(proxy, mounts, super::filesystem::parent(&path), 0o300)
                        .await?;
                }
                let (mount, relative) =
                    native_target(proxy, &path).ok_or("file is not writable")?;
                let mount = mount.clone();
                let relative = relative.to_owned();
                tokio::task::spawn_blocking(move || mount.create_with_mode(&relative, &[], None))
                    .await??;
                Ok(output(
                    json!({"path":self.relative(&path),"status":"created"}),
                ))
            }
            ("ls" | "stat", input) => {
                let path = self.resolve(&path_arg(input)?)?;
                let mut result = if verb == "ls" {
                    self.filesystem.list(proxy, mounts, &path).await?
                } else {
                    self.filesystem.stat(proxy, mounts, &path).await?
                };
                self.relative_metadata(&mut result);
                if let Some(entries) = result["entries"].as_array_mut() {
                    for entry in entries {
                        self.relative_metadata(entry);
                    }
                }
                Ok(output(result))
            }
            ("read" | "cat", input) => {
                let query = if input.starts_with('{') {
                    serde_json::from_str::<ReadFile>(input)?
                } else {
                    let unquoted = crate::shell_program::unquote_path(input)?;
                    ReadFile::plain(&unquoted)
                };
                let path = self.resolve(&query.path)?;
                let chunk = self
                    .filesystem
                    .read(proxy, mounts, &path, query.range())
                    .await?;
                render_read(self.relative(&path), query, chunk)
            }
            ("edit", input) => {
                let arguments: EditFile = serde_json::from_str(input)?;
                let path = self.resolve(&arguments.path)?;
                self.filesystem.check(proxy, mounts, &path, 0o200).await?;
                if !direct_file(mounts, &path) {
                    self.filesystem
                        .check(proxy, mounts, super::filesystem::parent(&path), 0o300)
                        .await?;
                }
                let (mount, relative) =
                    native_target(proxy, &path).ok_or("file is not writable")?;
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
                    json!({"path":self.relative(&path),"status":"edited"}),
                ))
            }
            (verb @ ("write" | "create" | "append"), input) => {
                let arguments: WriteFile = serde_json::from_str(input)?;
                let mode = arguments
                    .mode
                    .as_deref()
                    .map(|mode| -> Result<u16> {
                        if !(3..=4).contains(&mode.len())
                            || !mode.bytes().all(|byte| (b'0'..=b'7').contains(&byte))
                        {
                            return Err("mode must be an octal string such as 0644".into());
                        }
                        let value = u16::from_str_radix(mode, 8)?;
                        if value > 0o777 {
                            return Err("mode may contain only rwx bits".into());
                        }
                        Ok(value)
                    })
                    .transpose()?;
                if mode.is_some() && verb != "create" {
                    return Err("mode is only accepted by create".into());
                }
                let bytes = match (arguments.text, arguments.base64) {
                    (Some(text), None) => text.into_bytes(),
                    (None, Some(base64)) => data_encoding::BASE64.decode(base64.as_bytes())?,
                    _ => return Err("provide exactly one of text or base64".into()),
                };
                let path = self.resolve(&arguments.path)?;
                let create = verb == "create";
                let append = verb == "append";
                if !create {
                    self.filesystem.check(proxy, mounts, &path, 0o200).await?;
                }
                if !append && !direct_file(mounts, &path) {
                    self.filesystem
                        .check(proxy, mounts, super::filesystem::parent(&path), 0o300)
                        .await?;
                }
                let (mount, relative) =
                    native_target(proxy, &path).ok_or("file is not writable")?;
                let mount = mount.clone();
                let relative = relative.to_owned();
                let appended = tokio::task::spawn_blocking(move || -> Result<_> {
                    if append {
                        return mount.append(&relative, &bytes).map(Some);
                    }
                    if create {
                        mount.create_with_mode(&relative, &bytes, mode)?;
                    } else {
                        mount.write(&relative, WriteAction::Replace(&bytes))?;
                    }
                    Ok(None)
                })
                .await??;
                let mut result = json!({"path":self.relative(&path),"status":match verb {
                    "create"=>"created","append"=>"appended",_=>"written"
                }});
                if let Some((written, size)) = appended {
                    result["bytes_written"] = json!(written);
                    result["size"] = json!(size);
                }
                Ok(output(result))
            }
            ("mkdir", input) if !input.is_empty() => {
                let path = self.resolve(&path_arg(input)?)?;
                if direct_file(mounts, &path) {
                    return Err("mkdir requires a directory mount".into());
                }
                self.filesystem
                    .check(proxy, mounts, super::filesystem::parent(&path), 0o300)
                    .await?;
                let (mount, relative) =
                    native_target(proxy, &path).ok_or("directory is not writable")?;
                if relative.is_empty() {
                    return Err("cannot create mount root".into());
                }
                let mount = mount.clone();
                let relative = relative.to_owned();
                tokio::task::spawn_blocking(move || mount.create_dir(&relative)).await??;
                Ok(output(
                    json!({"path":self.relative(&path),"status":"created"}),
                ))
            }
            ("mv", input) if !input.is_empty() => {
                let arguments = if input.starts_with('{') {
                    serde_json::from_str::<RenameFile>(input)?
                } else {
                    let (raw_from, rest) = crate::shell_program::split_token(input)?;
                    if rest.is_empty() {
                        return Err("usage: mv FROM TO".into());
                    }
                    let (raw_to, trailing) = crate::shell_program::split_token(rest)?;
                    if !trailing.is_empty() {
                        return Err("usage: mv FROM TO".into());
                    }
                    RenameFile {
                        path: crate::shell_program::unquote_path(raw_from)?.into_owned(),
                        to: crate::shell_program::unquote_path(raw_to)?.into_owned(),
                    }
                };
                let from = self.resolve(&arguments.path)?;
                let to = self.resolve(&arguments.to)?;
                if direct_file(mounts, &from) || direct_file(mounts, &to) {
                    return Err("rename requires paths inside a directory mount".into());
                }
                self.filesystem
                    .check(proxy, mounts, super::filesystem::parent(&from), 0o300)
                    .await?;
                self.filesystem
                    .check(proxy, mounts, super::filesystem::parent(&to), 0o300)
                    .await?;
                let (from_mount, from_rel) =
                    native_target(proxy, &from).ok_or("source is not writable")?;
                let (to_mount, to_rel) =
                    native_target(proxy, &to).ok_or("destination is not writable")?;
                if !Arc::ptr_eq(from_mount, to_mount) {
                    return Err("rename requires source and destination in the same mount".into());
                }
                if from_rel.is_empty() || to_rel.is_empty() {
                    return Err("cannot rename a mount root".into());
                }
                let mount = from_mount.clone();
                let from_rel = from_rel.to_owned();
                let to_rel = to_rel.to_owned();
                tokio::task::spawn_blocking(move || mount.rename(&from_rel, &to_rel)).await??;
                Ok(output(
                    json!({"path":self.relative(&from),"to":self.relative(&to),"status":"renamed"}),
                ))
            }
            ("rm", input) if !input.is_empty() => {
                let arguments = if input.starts_with('{') {
                    serde_json::from_str::<RemoveFile>(input)?
                } else {
                    let mut rest = input.trim_start();
                    let mut recursive = false;
                    while rest.starts_with('-') {
                        let (flag, tail) = crate::shell_program::split_token(rest)?;
                        match flag {
                            "-r" | "-R" | "-rf" | "-fr" => recursive = true,
                            "-f" => {}
                            "--" => {
                                rest = tail;
                                break;
                            }
                            _ => return Err("usage: rm [-r] PATH".into()),
                        }
                        rest = tail;
                    }
                    if rest.is_empty() {
                        return Err("usage: rm [-r] PATH".into());
                    }
                    RemoveFile {
                        path: crate::shell_program::unquote_path(rest)?.into_owned(),
                        recursive,
                    }
                };
                let path = self.resolve(&arguments.path)?;
                if direct_file(mounts, &path) {
                    return Err("cannot remove a direct file mount".into());
                }
                self.filesystem
                    .check(proxy, mounts, super::filesystem::parent(&path), 0o300)
                    .await?;
                let (mount, relative) =
                    native_target(proxy, &path).ok_or("path is not writable")?;
                if relative.is_empty() {
                    return Err("cannot remove a mount root".into());
                }
                let mount = mount.clone();
                let relative = relative.to_owned();
                let recursive = arguments.recursive;
                tokio::task::spawn_blocking(move || mount.remove(&relative, recursive)).await??;
                Ok(output(
                    json!({"path":self.relative(&path),"status":"deleted"}),
                ))
            }
            ("cd" | "chroot", input) => {
                let directory = if input.is_empty() {
                    self.root.clone()
                } else {
                    self.resolve(&path_arg(input)?)?
                };
                let info = self
                    .filesystem
                    .check(proxy, mounts, &directory, 0o100)
                    .await?;
                if info["kind"] != "directory" {
                    return Err("not a directory".into());
                }
                self.cwd = directory.clone();
                if verb == "chroot" {
                    self.root = directory;
                }
                Ok(output(self.location()))
            }
            ("exec", input) if !input.is_empty() => {
                let (path, arguments) = crate::shell_program::execution_arguments(input)?;
                let path = self.resolve(&path)?;
                self.filesystem
                    .execute(proxy, mounts, &path, &self.cwd, arguments)
                    .await
            }
            _ => Err("unknown command or invalid arguments; run help".into()),
        }
    }

    fn location(&self) -> Value {
        json!({"root":self.root,"cwd":self.relative(&self.cwd)})
    }

    fn relative_metadata(&self, value: &mut Value) {
        if let Some(path) = value["path"].as_str() {
            value["path"] = json!(self.relative(path).to_owned());
        }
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
                    let end = result.rfind('/').expect("absolute file path");
                    result.truncate(end.max(1));
                }
                ".." => {}
                segment if native::valid_segment(segment) => {
                    if result != "/" {
                        result.push('/');
                    }
                    result.push_str(segment);
                }
                _ => return Err("invalid file path".into()),
            }
        }
        Ok(result)
    }
}

fn direct_file(mounts: &Mounts, path: &str) -> bool {
    matches!(mounts.get(path).map(Mount::unrestricted),Some(Mount::Native(native)) if !native.is_directory())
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
    mode: Option<String>,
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
struct RenameFile {
    path: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveFile {
    path: String,
    #[serde(default)]
    recursive: bool,
}

fn path_arg(input: &str) -> Result<String> {
    if input.starts_with('{') {
        return Ok(serde_json::from_str::<FilePath>(input)?.path);
    }
    Ok(crate::shell_program::unquote_path(input)?.into_owned())
}

pub(super) use super::filesystem::native_target;

fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

fn output(value: Value) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "structuredContent": value})
}

#[cfg(test)]
#[cfg(target_os = "linux")]
#[path = "shell_output_tests.rs"]
mod output_tests;

#[cfg(test)]
mod filesystem_tests {
    use super::*;
    use crate::config::native::NativeMount;

    #[tokio::test]
    async fn root_listing_exposes_only_mounted_native_files() {
        let scratch = crate::config::native::tests::Scratch::new();
        std::fs::write(scratch.0.join("AGENTS.md"), "user file").unwrap();
        let proxy = Proxy::new(Mounts::from([(
            "/".into(),
            Mount::Native(Arc::new(
                NativeMount::open(&scratch.0, true, false).unwrap(),
            )),
        )]));
        let mut shell = Shell::new("/".into());
        let listing = shell.run(&proxy, "ls /", None).await.unwrap();
        let entries = listing["structuredContent"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["path"], "/AGENTS.md");
        let read = shell.run(&proxy, "read /AGENTS.md", None).await.unwrap();
        assert_eq!(read["structuredContent"]["text"], "user file");
        assert!(shell.run(&proxy, "ls /_skills", None).await.is_err());
    }

    #[tokio::test]
    async fn echo_touch_cat_mv_and_rm_flags_work_on_writable_mount() {
        let scratch = crate::config::native::tests::Scratch::new();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/work".into(),
                Mount::Native(Arc::new(
                    NativeMount::open(&scratch.0, true, false).unwrap(),
                ))
                .with_mode(0o700),
            ),
        ]));
        let mut shell = Shell::new("/".into());
        assert_eq!(
            shell
                .run(&proxy, "echo -n 'hello world'", None)
                .await
                .unwrap()["structuredContent"]["text"],
            "hello world"
        );
        let touched = shell
            .run(&proxy, r#"touch "/work/my note.txt""#, None)
            .await
            .unwrap();
        assert_eq!(touched["structuredContent"]["status"], "created");
        let touched_again = shell
            .run(&proxy, r#"touch "/work/my note.txt""#, None)
            .await
            .unwrap();
        assert_eq!(touched_again["structuredContent"]["status"], "exists");
        shell
            .run(
                &proxy,
                r#"write {"path":"/work/my note.txt","text":"abc"}"#,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            shell
                .run(&proxy, r#"cat "/work/my note.txt""#, None)
                .await
                .unwrap()["structuredContent"]["text"],
            "abc"
        );
        shell
            .run(&proxy, r#"mkdir "/work/sub dir""#, None)
            .await
            .unwrap();
        shell
            .run(
                &proxy,
                r#"mv "/work/my note.txt" "/work/sub dir/moved.txt""#,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            shell
                .run(&proxy, r#"cat "/work/sub dir/moved.txt""#, None)
                .await
                .unwrap()["structuredContent"]["text"],
            "abc"
        );
        shell
            .run(&proxy, r#"rm -r "/work/sub dir""#, None)
            .await
            .unwrap();
        assert!(
            shell
                .run(&proxy, r#"stat "/work/sub dir""#, None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn mkdir_rename_and_remove_stay_within_writable_mount() {
        let scratch = crate::config::native::tests::Scratch::new();
        std::fs::write(scratch.0.join("a.txt"), "hello").unwrap();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/docs".into(),
                Mount::Native(Arc::new(
                    NativeMount::open(&scratch.0, true, false).unwrap(),
                )),
            ),
            (
                "/ro".into(),
                Mount::Native(Arc::new(NativeMount::open(&scratch.0, true, true).unwrap())),
            ),
        ]));
        let mut shell = Shell::new("/".into());
        let mk = shell.run(&proxy, "mkdir /docs/sub", None).await.unwrap();
        assert_eq!(mk["structuredContent"]["status"], "created");
        assert!(scratch.0.join("sub").is_dir());

        let mv = shell
            .run(
                &proxy,
                r#"mv {"path":"/docs/a.txt","to":"/docs/sub/b.txt"}"#,
                None,
            )
            .await
            .unwrap();
        assert_eq!(mv["structuredContent"]["status"], "renamed");
        assert_eq!(mv["structuredContent"]["to"], "/docs/sub/b.txt");
        assert!(!scratch.0.join("a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("sub/b.txt")).unwrap(),
            "hello"
        );

        // Collision and read-only mount are rejected.
        std::fs::write(scratch.0.join("c.txt"), "keep").unwrap();
        assert!(
            shell
                .run(
                    &proxy,
                    r#"mv {"path":"/docs/sub/b.txt","to":"/docs/c.txt"}"#,
                    None,
                )
                .await
                .is_err()
        );
        assert!(shell.run(&proxy, "rm /ro/c.txt", None).await.is_err());
        assert!(shell.run(&proxy, "mkdir /ro/denied", None).await.is_err());

        // Non-empty directory requires recursive=true.
        assert!(shell.run(&proxy, "rm /docs/sub", None).await.is_err());
        let rm_dir = shell
            .run(&proxy, r#"rm {"path":"/docs/sub","recursive":true}"#, None)
            .await
            .unwrap();
        assert_eq!(rm_dir["structuredContent"]["status"], "deleted");
        assert!(!scratch.0.join("sub").exists());

        let rm_file = shell.run(&proxy, "rm /docs/c.txt", None).await.unwrap();
        assert_eq!(rm_file["structuredContent"]["status"], "deleted");
        assert!(!scratch.0.join("c.txt").exists());
    }

    #[tokio::test]
    async fn actual_shell_batch_keeps_native_permissions_and_atomic_operations() {
        let scratch = crate::config::native::tests::Scratch::new();
        std::fs::write(scratch.0.join("note"), "original").unwrap();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/docs".into(),
                Mount::Native(Arc::new(
                    NativeMount::open(&scratch.0, true, false).unwrap(),
                )),
            ),
        ]));
        let mut shell = Shell::new("/".into());
        let result = shell.run(&proxy, r#"batch {"commands":["stat /docs/note","read /docs/note","create {\"path\":\"/docs/new\",\"text\":\"created\"}","read /docs/new"]}"#, None).await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(result["structuredContent"]["attempted"], 4);
        assert_eq!(result["structuredContent"]["remaining"], 0);
        assert_eq!(
            result["structuredContent"]["results"][1]["result"]["structuredContent"]["text"],
            "original"
        );
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("new")).unwrap(),
            "created"
        );
        let ro = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/docs".into(),
                Mount::Native(Arc::new(NativeMount::open(&scratch.0, true, true).unwrap())),
            ),
        ]));
        let unavailable = shell.run(&ro, r#"batch {"commands":["read /docs/note","write {\"path\":\"/docs/note\",\"text\":\"forbidden\"}","read /docs/new"]}"#, None).await.unwrap();
        assert_eq!(unavailable["isError"], true, "{unavailable}");
        assert_eq!(unavailable["structuredContent"]["remaining"], 1);
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("note")).unwrap(),
            "original"
        );
        let stopped = shell.run(&proxy, r#"batch {"commands":["read /docs/note","create {\"path\":\"/docs/new\",\"text\":\"replacement\"}","write {\"path\":\"/docs/note\",\"text\":\"must not run\"}"]}"#, None).await.unwrap();
        assert_eq!(stopped["isError"], true, "{stopped}");
        assert_eq!(stopped["structuredContent"]["attempted"], 2);
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("new")).unwrap(),
            "created"
        );
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("note")).unwrap(),
            "original"
        );
    }

    #[tokio::test]
    async fn directory_modes_control_lookup_and_atomic_replacement() {
        let directory = std::env::temp_dir().join(format!("ssmcp-files-{}", new_id().unwrap()));
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("note.txt"), "original").unwrap();
        let make = |mode| {
            Proxy::new(Mounts::from([
                ("/".into(), Mount::Directory),
                (
                    "/docs".into(),
                    Mount::Native(Arc::new(
                        NativeMount::open(&directory, true, false).unwrap(),
                    ))
                    .with_mode(mode),
                ),
            ]))
        };
        let proxy = make(0o500);
        let mut shell = Shell::new("/".into());
        let listing = shell.run(&proxy, "ls /docs", None).await.unwrap();
        assert_eq!(listing["structuredContent"]["kind"], "directory");
        assert_eq!(listing["structuredContent"]["mode"], "0500");
        assert_eq!(listing["structuredContent"]["entries"][0]["kind"], "file");
        assert!(
            listing["structuredContent"]["entries"][0]
                .get("resourceType")
                .is_none()
        );
        assert_eq!(
            shell
                .run(&proxy, "read /docs/note.txt", None)
                .await
                .unwrap()["structuredContent"]["text"],
            "original"
        );
        for command in [
            r#"write {"path":"/docs/note.txt","text":"changed"}"#,
            r#"edit {"path":"/docs/note.txt","old_text":"original","new_text":"changed"}"#,
            r#"create {"path":"/docs/new.txt","text":"changed"}"#,
        ] {
            assert!(
                shell
                    .run(&proxy, command, None)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("permission denied")
            );
        }
        let blocked = make(0o400);
        assert!(
            shell
                .run(&blocked, "read /docs/note.txt", None)
                .await
                .is_err()
        );
        assert!(shell.run(&blocked, "ls /docs", None).await.is_err());
        let lookup = make(0o100);
        assert!(shell.run(&lookup, "ls /docs", None).await.is_err());
        assert_eq!(
            shell
                .run(&lookup, "read /docs/note.txt", None)
                .await
                .unwrap()["structuredContent"]["text"],
            "original"
        );
        drop(shell);
        drop(proxy);
        drop(blocked);
        drop(lookup);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn execution_uses_a_file_path_and_requires_x_without_w() {
        let scratch = crate::config::native::tests::Scratch::new();
        let file = scratch.0.join("tool");
        std::fs::write(&file, "ordinary file contents").unwrap();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/tool".into(),
                Mount::Native(Arc::new(NativeMount::open_auto(&file).unwrap())).with_mode(0o400),
            ),
        ]));
        let mut shell = Shell::new("/".into());
        let metadata = shell.run(&proxy, "stat /tool", None).await.unwrap();
        assert_eq!(metadata["structuredContent"]["kind"], "file");
        assert_eq!(metadata["structuredContent"]["mode"], "0400");
        assert!(
            shell
                .run(&proxy, "exec /tool {}", None)
                .await
                .unwrap_err()
                .to_string()
                .contains("permission denied")
        );
        assert!(
            shell
                .run(&proxy, "exec / {}", None)
                .await
                .unwrap_err()
                .to_string()
                .contains("directory")
        );
        assert!(shell.run(&proxy, "call /tool tool {}", None).await.is_err());
        assert!(shell.run(&proxy, "enter /tool", None).await.is_err());
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let executable = Proxy::new(Mounts::from([
                ("/".into(), Mount::Directory),
                (
                    "/tool".into(),
                    Mount::Native(Arc::new(
                        NativeMount::open_auto(std::path::Path::new("/bin/sh")).unwrap(),
                    ))
                    .with_mode(0o500),
                ),
            ]));
            let result = shell
                .run(
                    &executable,
                    r#"exec {"path":"/tool","args":{"args":["-c","printf done"]}}"#,
                    None,
                )
                .await
                .unwrap();
            assert_eq!(result["structuredContent"]["stdout"], "done");
            assert_eq!(result["structuredContent"]["exitCode"], 0);
        }
    }
}

#[cfg(test)]
mod context_tests {
    use super::*;

    #[tokio::test]
    async fn resume_preserves_chroot_and_reuses_the_saved_context() {
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            ("/work".into(), Mount::Directory),
            ("/work/sub".into(), Mount::Directory),
            ("/worker".into(), Mount::Directory),
        ]));
        let sessions = Sessions::new();
        let broad = Arc::new(AsyncMutex::new(Shell::new("/".into())));
        let saved = sessions
            .run_shell(&proxy, "owner", "/", broad.clone(), "cd /work", None)
            .await
            .unwrap();
        let broad_context = saved["structuredContent"]["context"].as_str().unwrap();
        let confined = Arc::new(AsyncMutex::new(Shell::new("/".into())));
        let saved = sessions
            .run_shell(&proxy, "owner", "/", confined.clone(), "chroot /work", None)
            .await
            .unwrap();
        let confined_context = saved["structuredContent"]["context"].as_str().unwrap();
        let denied = sessions
            .run_shell(
                &proxy,
                "owner",
                "/",
                confined.clone(),
                &format!("resume {broad_context} pwd"),
                None,
            )
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("outside the current root"));
        let resumed = sessions
            .run_shell(
                &proxy,
                "owner",
                "/",
                broad.clone(),
                &format!("resume {confined_context} pwd"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(resumed["structuredContent"]["root"], "/work");
        assert_eq!(resumed["structuredContent"]["cwd"], "/");
        let own_context = sessions
            .run_shell(
                &proxy,
                "owner",
                "/",
                confined.clone(),
                &format!("resume {confined_context} cd /sub"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(own_context["structuredContent"]["cwd"], "/sub");

        let sibling = Arc::new(AsyncMutex::new(Shell::new("/".into())));
        let sibling_saved = sessions
            .run_shell(&proxy, "owner", "/", sibling, "chroot /worker", None)
            .await
            .unwrap();
        let sibling_context = sibling_saved["structuredContent"]["context"]
            .as_str()
            .unwrap();
        assert!(
            sessions
                .run_shell(
                    &proxy,
                    "owner",
                    "/",
                    confined.clone(),
                    &format!("resume {sibling_context} pwd"),
                    None,
                )
                .await
                .is_err()
        );
        assert!(
            sessions
                .run_shell(
                    &proxy,
                    "other-owner",
                    "/",
                    broad,
                    &format!("resume {confined_context} pwd"),
                    None,
                )
                .await
                .is_err()
        );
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
