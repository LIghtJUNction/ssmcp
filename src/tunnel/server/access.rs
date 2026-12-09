use std::{
    collections::HashMap,
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::hosts::{output, send_shell, tool_error};
use super::{
    DEFAULT_PUBLISHER, MCP_SESSION_HEADER, Meter, Publisher, Relay, public_response,
    send_to_publisher,
};
use crate::proxy::{
    MOUNT_CATALOG_MEDIA_TYPE,
    mcp::{PROTOCOLS, reply, request_id, valid_protocol_header},
    split_direct_call,
};

const GUIDE_PATH: &str = "/SKILLS.md";
const MAX_GUIDE: u64 = 64 * 1024;

fn site_guide() -> std::io::Result<String> {
    let Some(path) = std::env::var_os("SSMCP_SKILLS_FILE") else {
        return Ok(crate::proxy::DEFAULT_SKILLS.to_owned());
    };
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(crate::proxy::DEFAULT_SKILLS.to_owned());
        }
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(MAX_GUIDE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_GUIDE || text.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid SKILLS.md",
        ));
    }
    Ok(text)
}

fn read_guide(path: &str, args: Option<&Value>) -> Result<Value, Value> {
    let text = site_guide().map_err(|_| tool_error("SKILLS.md is unavailable"))?;
    crate::proxy::read_text_file(path, args, &text).map_err(|error| tool_error(&error.to_string()))
}

fn guide_entry(path: &str, size: usize) -> Value {
    json!({"name":"SKILLS.md","kind":"file","resourceType":"file","path":path,
        "permissions":"read-only","readOnly":true,"size":size,"modifiedAt":null})
}

const LIMIT: usize = 8 * 1024 * 1024;
const MAX_SESSIONS: usize = 16_384;
const OWNER_SESSION_LIMIT: usize = 128;
const IDLE: Duration = Duration::from_secs(3600);
const CONTEXT_IDLE: Duration = Duration::from_secs(300);
const HELP: &str = "help                         Show this help\nls [path]                    List mounted resources\nread PATH                    Read a mounted file (JSON offset/limit and base64 supported)\nwrite/edit/create/append JSON Change a writable mounted file\nupload/download JSON         Transfer a native file over HTTPS (absolute /_hosts/DEVICE/path, root shell only)\ntransfer SOURCE DESTINATION   Copy a file between devices (JSON supports spaces/overwrite)\ntransfer status/resume/cancel ID; transfer list   Inspect and control background copies\nreceive_file JSON            Receive a platform HTTPS file reference into a device mount\ncd/chroot/exec/enter PATH     Navigate or select a mounted MCP\nexit                         Return to the previous shell\ncall TOOL [JSON]             Call the selected MCP\ncall /PATH TOOL [JSON]       Call a mounted MCP directly\nresume CONTEXT COMMAND       Continue this client's saved shell\nls /_hosts                   List your connected devices\nls /_host                    Browse this session's own device\nls /_users                   List public user names\nls /_users/NAME              Browse a user's permitted ordinary root\nls /_users/NAME/~DEVICE      Browse a specific shared device\naccess JSON                  Request a human-confirmed resource operation\nshare {\"path\":\"/docs\",\"user\":\"alice\",\"permissions\":\"r-x\"}\nlock {\"path\":\"/docs\"}       Request a password; enter it only on the returned web page\nchmod {\"path\":\"/docs\",\"mode\":\"750\"}\nuser {\"visible\":true}        Request public name visibility\nhuman {\"kind\":\"choice\",\"question\":\"Choose\",\"choices\":[\"A\",\"B\"]}\naction ID                    Read an action's status; never returns a password";

#[derive(Default)]
pub(super) struct AccessSessions {
    sessions: Mutex<HashMap<String, Session>>,
    contexts: Mutex<HashMap<String, Session>>,
    raw: Mutex<HashMap<(String, String, String, String), RawSession>>,
}

#[derive(Clone)]
struct Session {
    owner: String,
    client: String,
    endpoint: String,
    activity: Instant,
    shell: Arc<AsyncMutex<Shell>>,
}

fn make_session_room(sessions: &mut HashMap<String, Session>, owner: &str) -> bool {
    if sessions.len() >= MAX_SESSIONS {
        return false;
    }
    if sessions
        .values()
        .filter(|entry| entry.owner == owner)
        .count()
        < OWNER_SESSION_LIMIT
    {
        return true;
    }
    let oldest = sessions
        .iter()
        .filter(|(_, entry)| entry.owner == owner)
        .filter_map(|(id, entry)| {
            entry
                .shell
                .clone()
                .try_lock_owned()
                .ok()
                .map(|guard| (id.clone(), entry.activity, guard))
        })
        .min_by_key(|(_, activity, _)| *activity);
    let Some((id, _, _guard)) = oldest else {
        return false;
    };
    // Keep the selected shell locked until its registry entry is removed.
    // Saved contexts retain their Arc and their original identity bindings.
    sessions.remove(&id);
    true
}

#[derive(Clone)]
struct Shell {
    root: String,
    cwd: String,
    home: Option<String>,
    selected: Option<Selected>,
    frames: Vec<(String, String, Option<Selected>, Option<String>)>,
}

#[derive(Clone)]
struct Selected {
    target: Target,
    context: String,
}

#[derive(Clone)]
struct Target {
    owner: Option<String>,
    key: String,
    device: String,
    path: String,
    display: String,
    projection: bool,
}

struct RawSession {
    activity: Instant,
    owner_key: String,
    device: String,
    path: String,
}

impl RawSession {
    fn new(target: &Target) -> Self {
        Self {
            activity: Instant::now(),
            owner_key: target.key.clone(),
            device: target.device.clone(),
            path: target.path.clone(),
        }
    }

    fn matches(&self, target: &Target) -> bool {
        self.owner_key == target.key && self.device == target.device && self.path == target.path
    }
}

fn raw_shell_is_mcp(catalog: &Value, target: &Target) -> bool {
    if catalog["version"] != 1 {
        return false;
    }
    let Some(entries) = catalog["entries"].as_array() else {
        return false;
    };
    let mut matches = entries.iter().filter(|entry| entry["path"] == target.path);
    matches.next().is_some_and(|entry| entry["kind"] == "mcp") && matches.next().is_none()
}

async fn raw_shell_mount_is_mcp(
    publisher: &Publisher,
    target: &Target,
) -> Result<bool, &'static str> {
    const UNAVAILABLE: &str = "Raw shell mount verification is unavailable; upgrade this device's publisher. Use the account root shell for directories";
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/")
        .header(header::ACCEPT, MOUNT_CATALOG_MEDIA_TYPE)
        .body(Body::empty())
        .expect("valid internal mount catalog request");
    let response = send_to_publisher(publisher, request)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if !response.status().is_success()
        || response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_none_or(|value| value != MOUNT_CATALOG_MEDIA_TYPE)
    {
        return Err(UNAVAILABLE);
    }
    let bytes = to_bytes(response.into_body(), LIMIT)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let catalog: Value = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    if catalog["version"] != 1 || !catalog["entries"].is_array() {
        return Err(UNAVAILABLE);
    }
    Ok(raw_shell_is_mcp(&catalog, target))
}

fn public_target_path(path: &str) -> Result<String, &'static str> {
    let path = normalized("/", "/", path)?;
    if path == "/_" || path.starts_with("/_/") {
        return Err("reserved resource namespace");
    }
    Ok(path)
}

fn random_id(prefix: &str) -> Result<String, StatusCode> {
    let mut bytes = [0; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(format!(
        "{prefix}{}",
        data_encoding::HEXLOWER.encode(&bytes)
    ))
}

fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

fn child(path: &str, name: &str) -> String {
    format!("{}/{name}", path.trim_end_matches('/'))
}

fn normalized(root: &str, cwd: &str, input: &str) -> Result<String, &'static str> {
    if input.len() > 4096
        || input
            .chars()
            .any(|c| c.is_control() || c == '\\' || c == '%')
    {
        return Err("invalid resource path");
    }
    let absolute = input.starts_with('/');
    let input = if root != "/" {
        input
            .strip_prefix(root)
            .filter(|tail| tail.is_empty() || tail.starts_with('/'))
            .unwrap_or(input)
    } else {
        input
    };
    let base = if absolute { root } else { cwd };
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    let floor = root.split('/').filter(|s| !s.is_empty()).count();
    for part in input.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > floor => {
                parts.pop();
            }
            ".." => {}
            value => parts.push(value),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

fn arguments(input: &str) -> Result<(String, Option<Value>), &'static str> {
    if input.starts_with('{') {
        let object: Value = serde_json::from_str(input).map_err(|_| "invalid JSON arguments")?;
        let path = object["path"].as_str().ok_or("provide a path")?.to_owned();
        Ok((path, Some(object)))
    } else {
        Ok((input.to_owned(), None))
    }
}

fn directory_entry(name: &str, path: &str) -> Value {
    json!({"name":name,"path":path,"kind":"directory","resourceType":"meta","endpoint":format!("/mcp{path}")})
}

fn rpc_result(rpc: &Value, result: Value, session: Option<String>) -> Response {
    reply(
        Ok(Some(
            json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}),
        )),
        session,
    )
}

fn rpc_failure(rpc: &Value, message: &str) -> Response {
    reply(
        Ok(Some(
            json!({"jsonrpc":"2.0","id":rpc["id"],"error":{"code":-32600,"message":message}}),
        )),
        None,
    )
}

fn denied(mut decision: Value) -> Value {
    if decision["status"].is_null() {
        decision["status"] = json!("permission_denied");
    }
    let message = decision["reason"].as_str().unwrap_or("Permission denied");
    let mut result = output(decision.clone());
    result["isError"] = json!(true);
    if decision["url"].is_null() {
        result["content"] = json!([{"type":"text","text":message}]);
    }
    result
}

impl Relay {
    fn primary_device(&self, key: &str) -> Option<String> {
        let devices: Vec<_> = self.connected_devices(key).map(|(name, _)| name).collect();
        devices
            .iter()
            .find(|name| name.as_str() == DEFAULT_PUBLISHER)
            .cloned()
            .or_else(|| devices.into_iter().next())
    }

    async fn access_query(
        &self,
        bearer: &HeaderValue,
        mut query: Value,
        client: &str,
    ) -> Result<Value, StatusCode> {
        query["client"] = json!(client);
        self.meter
            .as_ref()
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
            .access(bearer, &query)
            .await
    }

    async fn access_target(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        display: &str,
        home: Option<&str>,
    ) -> Result<Target, Value> {
        let canonical = normalized("/", "/", display).map_err(tool_error)?;
        let display = canonical.as_str();
        let (owner, device, path, projection) = if let Some(rest) = display.strip_prefix("/_users/")
        {
            let (name, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if name.is_empty() || name.starts_with('_') {
                return Err(tool_error("user unavailable"));
            }
            let (device, tail) = if let Some(named) = tail.strip_prefix('~') {
                let (device, tail) = named.split_once('/').unwrap_or((named, ""));
                (Some(device.to_owned()), tail)
            } else {
                (None, tail)
            };
            if tail
                .split('/')
                .next()
                .is_some_and(|part| part.starts_with('_'))
            {
                return Err(tool_error(
                    "reserved directories are outside user projections",
                ));
            }
            (Some(name.to_owned()), device, format!("/{tail}"), true)
        } else if let Some(rest) = display.strip_prefix("/_hosts/") {
            let (device, tail) = rest.split_once('/').unwrap_or((rest, ""));
            (None, Some(device.to_owned()), format!("/{tail}"), false)
        } else if display == "/_host" || display.starts_with("/_host/") {
            (
                None,
                home.map(str::to_owned),
                display
                    .strip_prefix("/_host")
                    .filter(|p| !p.is_empty())
                    .unwrap_or("/")
                    .to_owned(),
                false,
            )
        } else {
            if display
                .split('/')
                .nth(1)
                .is_some_and(|part| part.starts_with('_'))
            {
                return Err(tool_error("reserved resource namespace"));
            }
            (None, home.map(str::to_owned), display.to_owned(), false)
        };
        let path = public_target_path(&path).map_err(tool_error)?;
        let identity = self
            .access_query(bearer, json!({"op":"resolve","owner":owner}), client)
            .await
            .map_err(|_| tool_error("user unavailable or access service unavailable"))?;
        let owner_key = identity["owner_key"]
            .as_str()
            .ok_or_else(|| tool_error("invalid account identity"))?
            .to_owned();
        if owner.is_none() && owner_key != key {
            return Err(tool_error("account identity mismatch"));
        }
        let device = device
            .or_else(|| self.primary_device(&owner_key))
            .ok_or_else(|| tool_error("Device is offline or unavailable"))?;
        if !(device == DEFAULT_PUBLISHER || crate::config::valid_publisher(&device)) {
            return Err(tool_error("invalid device name"));
        }
        Ok(Target {
            owner,
            key: owner_key,
            device,
            path,
            display: display.to_owned(),
            projection,
        })
    }

    async fn access_check(
        &self,
        bearer: &HeaderValue,
        client: &str,
        target: &Target,
        permission: &str,
    ) -> Result<(), Value> {
        let decision = self.access_query(bearer, json!({"op":"check","owner":target.owner,"device":target.device,"path":target.path,"permission":permission}), client).await
            .map_err(|_| tool_error("Access service unavailable; request was not executed"))?;
        if decision["owner_key"] != target.key {
            return Err(tool_error(
                "Resource owner changed; select the resource again",
            ));
        }
        if decision["allowed"] == true {
            Ok(())
        } else {
            Err(denied(decision))
        }
    }

    pub(super) async fn transfer_access_check(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        device: &str,
        path: &str,
        permission: &str,
    ) -> Result<(), Value> {
        if !matches!(permission, "read" | "write" | "create") {
            return Err(tool_error("Invalid transfer permission"));
        }
        let display = format!("/_hosts/{device}{path}");
        let target = self
            .access_target(key, bearer, client, &display, None)
            .await?;
        if target.key != key
            || target.owner.is_some()
            || target.device != device
            || target.path != path
        {
            return Err(tool_error(
                "Transfer target changed; request a new transfer",
            ));
        }
        if permission != "read" {
            let mut parent = target.clone();
            parent.path = path
                .rsplit_once('/')
                .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
                .unwrap_or("/")
                .to_owned();
            self.access_check(bearer, client, &parent, "create").await?;
        }
        self.access_check(bearer, client, &target, permission).await
    }

    async fn access_peer(&self, target: &Target) -> Result<Arc<Publisher>, Value> {
        self.wait_for_named_publisher(&target.key, &target.device)
            .await
            .ok_or_else(|| tool_error("Device is offline or unavailable"))
    }

    async fn access_send(&self, target: &Target, command: &str) -> Result<Value, Value> {
        let peer = self.access_peer(target).await?;
        send_shell(&peer, &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"shell","arguments":{"command":command}}})).await
            .map_err(tool_error)
    }

    async fn access_listing(&self, bearer: &HeaderValue, client: &str, target: &Target) -> Value {
        let mut devices = Vec::new();
        if target.projection
            && target.path == "/"
            && !target.display.split('/').any(|part| part.starts_with('~'))
        {
            for (device, _) in self.connected_devices(&target.key) {
                let mut other = target.clone();
                other.device = device.clone();
                if self
                    .access_check(bearer, client, &other, "inspect")
                    .await
                    .is_ok()
                {
                    devices.push(directory_entry(
                        &format!("~{device}"),
                        &child(&target.display, &format!("~{device}")),
                    ));
                }
            }
        }
        if let Err(error) = self.access_check(bearer, client, target, "list").await {
            return if devices.is_empty() {
                error
            } else {
                output(json!({"path":target.display,"entries":devices}))
            };
        }
        let mut result = match self
            .access_send(target, &format!("ls {}", json!({"path":target.path})))
            .await
        {
            Ok(result) => result,
            Err(error) => return error,
        };
        if result["isError"] == true {
            return result;
        }
        let Some(entries) = result["structuredContent"]["entries"].as_array_mut() else {
            return tool_error("invalid directory response");
        };
        if target.projection {
            entries.retain(|entry| {
                !entry["name"].as_str().is_some_and(|name| {
                    target.path == "/" && (name.starts_with('_') || name.starts_with('~'))
                })
            });
        }
        let decorated = match self.access_query(bearer, json!({"op":"decorate","owner":target.owner,"device":target.device,"path":target.path,"entries":entries}), client).await {
            Ok(value)=>value, Err(_)=>return tool_error("Access service unavailable"),
        };
        let Some(mut entries) = decorated["entries"].as_array().cloned() else {
            return tool_error("invalid permission response");
        };
        for entry in &mut entries {
            let original = entry["path"].as_str().unwrap_or("");
            let name = entry["name"].as_str().unwrap_or("");
            let path = if original == target.path && target.path != "/" {
                target.display.clone()
            } else {
                child(&target.display, name)
            };
            if name == "SKILLS.md"
                && matches!(target.path.as_str(), "/" | GUIDE_PATH)
                && let Ok(guide) = site_guide()
            {
                entry["size"] = json!(guide.len());
            }
            entry["path"] = json!(path);
            if entry.get("endpoint").is_some() {
                entry["endpoint"] = json!(format!("/mcp{path}"));
            }
        }
        if target.display == "/" {
            entries.extend([
                directory_entry("_host", "/_host"),
                directory_entry("_hosts", "/_hosts"),
                directory_entry("_users", "/_users"),
            ]);
        }
        entries.extend(devices);
        output(json!({"path":target.display,"entries":entries}))
    }

    pub(super) async fn access_forward(
        self: &Arc<Self>,
        key: &str,
        mut request: Request,
        billing: Option<(&Meter, HeaderValue)>,
    ) -> Response {
        let Some((_, bearer)) = &billing else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let client = request
            .extensions()
            .get::<super::WorkloadClient>()
            .map(|identity| identity.0.clone())
            .unwrap_or_else(|| {
                data_encoding::HEXLOWER
                    .encode(digest::digest(&digest::SHA256, bearer.as_bytes()).as_ref())
            });
        let endpoint = request.uri().path().to_owned();
        let mut ids = request.headers().get_all(MCP_SESSION_HEADER).iter();
        let first = ids.next();
        let id = first
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if first.is_some() && id.as_ref().is_none_or(|id| id.is_empty() || id.len() > 256) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if ids.next().is_some() || !valid_protocol_header(request.headers()) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let session = id.as_ref().and_then(|id| {
            let mut sessions = self
                .access_sessions
                .sessions
                .lock()
                .expect("access sessions");
            sessions.retain(|_, entry| entry.activity.elapsed() < IDLE);
            let entry = sessions.get_mut(id)?;
            if entry.owner != key || entry.client != client || entry.endpoint != endpoint {
                return None;
            }
            entry.activity = Instant::now();
            Some(entry.clone())
        });
        if id.as_deref().is_some_and(|id| id.starts_with("access-")) && session.is_none() {
            let raw = self.access_sessions.raw.lock().expect("raw sessions");
            let known_upstream = raw
                .get(&(
                    key.to_owned(),
                    client.clone(),
                    endpoint.clone(),
                    id.clone().expect("session id"),
                ))
                .is_some_and(|entry| entry.activity.elapsed() < IDLE);
            if !known_upstream {
                return StatusCode::NOT_FOUND.into_response();
            }
        }
        if request.method() == Method::DELETE && session.is_some() {
            self.access_sessions
                .sessions
                .lock()
                .expect("access sessions")
                .remove(id.as_ref().expect("session id"));
            return StatusCode::NO_CONTENT.into_response();
        }
        if request.method() == Method::GET && session.is_some() {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "POST, DELETE")],
            )
                .into_response();
        }
        let method = request.method().clone();
        let bytes =
            match to_bytes(std::mem::replace(request.body_mut(), Body::empty()), LIMIT).await {
                Ok(bytes) => bytes,
                Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            };
        let rpc = if method == Method::POST {
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) if value.is_object() => value,
                _ => return StatusCode::BAD_REQUEST.into_response(),
            }
        } else {
            Value::Null
        };
        if method == Method::POST && request_id(&rpc).is_err() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if let Some((meter, bearer)) = &billing
            && let Err(status) = meter.reserve(bearer, true, bytes.len()).await
        {
            return status.into_response();
        }
        if let Some(session) = session {
            if rpc["method"] == "notifications/initialized" && rpc.get("id").is_none() {
                return StatusCode::ACCEPTED.into_response();
            }
            if rpc.get("id").is_none() {
                return StatusCode::ACCEPTED.into_response();
            }
            let result = match rpc["method"].as_str() {
                Some("ping") => json!({}),
                Some("tools/list") => {
                    let mut tools = vec![
                        json!({"name":"shell","description":"Browse and operate authorized mounted resources. Human-only operations return a confirmation link.","inputSchema":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false}}),
                    ];
                    if endpoint == "/" {
                        tools.push(super::transfer::receive_descriptor());
                    }
                    json!({"tools":tools})
                }
                Some("tools/call") if rpc["params"]["name"] == "receive_file" => {
                    if endpoint != "/" || session.shell.lock().await.root != "/" {
                        tool_error(
                            "receive_file requires the authenticated account root MCP endpoint",
                        )
                    } else if let Some(audience) = request
                        .extensions()
                        .get::<super::transfer::Audience>()
                        .map(|value| value.0.clone())
                    {
                        self.receive_file(
                            key,
                            bearer,
                            &audience,
                            rpc["params"]["arguments"].clone(),
                        )
                        .await
                    } else {
                        tool_error("File receive authentication context unavailable")
                    }
                }
                Some("tools/call") if rpc["params"]["name"] == "shell" => {
                    let Some(command) = rpc["params"]["arguments"]["command"].as_str() else {
                        return rpc_failure(&rpc, "command is required");
                    };
                    let mut active = session.clone();
                    let (verb, tail) = split(command.trim());
                    let command = if verb == "resume" {
                        let (context, command) = split(tail);
                        let saved = {
                            let mut contexts = self
                                .access_sessions
                                .contexts
                                .lock()
                                .expect("access contexts");
                            contexts.retain(|_, entry| entry.activity.elapsed() < CONTEXT_IDLE);
                            contexts
                                .get_mut(context)
                                .filter(|entry| {
                                    entry.owner == key
                                        && entry.client == client
                                        && entry.endpoint == endpoint
                                })
                                .map(|entry| {
                                    entry.activity = Instant::now();
                                    entry.clone()
                                })
                        };
                        let Some(saved) = saved else {
                            return rpc_result(
                                &rpc,
                                tool_error(
                                    "Shell context unavailable or expired; select the resource again",
                                ),
                                None,
                            );
                        };
                        active = saved;
                        command
                    } else {
                        command
                    };
                    let mut shell = active.shell.lock().await;
                    let result = if let Some((transfer_verb, input)) =
                        super::transfer::command(command)
                    {
                        if verb == "resume" || endpoint != "/" || shell.root != "/" {
                            Err(tool_error(
                                "upload/download/transfer/receive_file require a direct command in the root shell; resumed or chroot sessions are unsupported",
                            ))
                        } else if let Some(audience) = request
                            .extensions()
                            .get::<super::transfer::Audience>()
                            .map(|value| value.0.clone())
                        {
                            Ok(self
                                .transfer_command(key, bearer, &audience, transfer_verb, input)
                                .await)
                        } else {
                            Err(tool_error("Transfer authentication context unavailable"))
                        }
                    } else {
                        self.access_command(key, bearer, &client, &mut shell, command)
                            .await
                    };
                    drop(shell);
                    let mut result = match result {
                        Ok(value) => value,
                        Err(value) => value,
                    };
                    if result["isError"] != true
                        && matches!(
                            split(command).0,
                            "exec" | "enter" | "cd" | "chroot" | "exit"
                        )
                    {
                        let context = match random_id("ctx-") {
                            Ok(id) => id,
                            Err(status) => return status.into_response(),
                        };
                        let mut contexts = self
                            .access_sessions
                            .contexts
                            .lock()
                            .expect("access contexts");
                        contexts.retain(|_, entry| entry.activity.elapsed() < CONTEXT_IDLE);
                        if contexts.len() >= MAX_SESSIONS {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        active.activity = Instant::now();
                        contexts.insert(context.clone(), active);
                        result["structuredContent"]["context"] = json!(context);
                        result = output(result["structuredContent"].take());
                    }
                    result
                }
                _ => return rpc_failure(&rpc, "unsupported MCP method"),
            };
            return public_response(rpc_result(&rpc, result, None), billing).await;
        }
        if method == Method::POST && rpc["method"] == "initialize" && id.is_none() {
            if rpc.get("id").is_none() {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let virtual_root = matches!(endpoint.as_str(), "/" | "/_hosts" | "/_users" | "/_host")
                || endpoint
                    .strip_prefix("/_hosts/")
                    .is_some_and(|tail| !tail.contains('/'))
                || endpoint
                    .strip_prefix("/_users/")
                    .is_some_and(|tail| !tail.contains('/'));
            let directory = if virtual_root {
                true
            } else {
                match self
                    .access_target(key, bearer, &client, &endpoint, None)
                    .await
                {
                    Ok(target) => {
                        if let Err(error) =
                            self.access_check(bearer, &client, &target, "inspect").await
                        {
                            return rpc_result(&rpc, error, None);
                        }
                        self.access_send(&target, &format!("ls {}", json!({"path":target.path})))
                            .await
                            .is_ok_and(|result| {
                                result["isError"] != true
                                    && result["structuredContent"]["entries"].is_array()
                            })
                    }
                    Err(error) => return rpc_result(&rpc, error, None),
                }
            };
            if directory {
                let id = match random_id("access-") {
                    Ok(id) => id,
                    Err(status) => return status.into_response(),
                };
                let mut sessions = self
                    .access_sessions
                    .sessions
                    .lock()
                    .expect("access sessions");
                sessions.retain(|_, entry| entry.activity.elapsed() < IDLE);
                if !make_session_room(&mut sessions, key) {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                let home = endpoint
                    .strip_prefix("/_hosts/")
                    .and_then(|tail| tail.split('/').next())
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.primary_device(key));
                sessions.insert(
                    id.clone(),
                    Session {
                        owner: key.to_owned(),
                        client,
                        endpoint: endpoint.clone(),
                        activity: Instant::now(),
                        shell: Arc::new(AsyncMutex::new(Shell {
                            root: endpoint.clone(),
                            cwd: endpoint,
                            home,
                            selected: None,
                            frames: Vec::new(),
                        })),
                    },
                );
                let version = rpc["params"]["protocolVersion"]
                    .as_str()
                    .filter(|v| PROTOCOLS.contains(v))
                    .unwrap_or(PROTOCOLS[0]);
                return rpc_result(
                    &rpc,
                    json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"ssmcp-meta","version":env!("CARGO_PKG_VERSION")}}),
                    Some(id),
                );
            }
        }
        *request.body_mut() = Body::from(bytes);
        self.access_raw(key, bearer, &client, request, &rpc, billing.clone())
            .await
    }

    async fn access_raw(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        mut request: Request,
        rpc: &Value,
        billing: Option<(&Meter, HeaderValue)>,
    ) -> Response {
        if !matches!(
            *request.method(),
            Method::GET | Method::POST | Method::DELETE
        ) {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, POST, DELETE")],
            )
                .into_response();
        }
        let endpoint = request.uri().path().to_owned();
        let target = match self
            .access_target(key, bearer, client, &endpoint, None)
            .await
        {
            Ok(target) => target,
            Err(error) => return rpc_result(rpc, error, None),
        };
        let permission = match rpc["method"].as_str() {
            Some(
                "initialize"
                | "ping"
                | "tools/list"
                | "resources/list"
                | "resources/templates/list"
                | "resources/read"
                | "prompts/list"
                | "prompts/get"
                | "notifications/initialized",
            ) => "read",
            _ if request.method() != Method::POST => "read",
            _ => "call",
        };
        let session = request
            .headers()
            .get(MCP_SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if session.is_some() || request.method() != Method::POST || rpc["method"] != "initialize" {
            let mut raw = self.access_sessions.raw.lock().expect("raw sessions");
            raw.retain(|_, entry| entry.activity.elapsed() < IDLE);
            let identity = (
                key.to_owned(),
                client.to_owned(),
                endpoint.clone(),
                session.clone().unwrap_or_default(),
            );
            let Some(entry) = raw.get_mut(&identity) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if !entry.matches(&target) {
                raw.remove(&identity);
                return (
                    StatusCode::NOT_FOUND,
                    "MCP target changed; initialize again",
                )
                    .into_response();
            }
            entry.activity = Instant::now();
        }
        if let Err(error) = self.access_check(bearer, client, &target, permission).await {
            return public_response(rpc_result(rpc, error, None), billing).await;
        }
        let peer = match self.access_peer(&target).await {
            Ok(peer) => peer,
            Err(error) => return rpc_result(rpc, error, None),
        };
        if rpc["method"] == "tools/call" && rpc["params"]["name"] == "shell" {
            // The publisher handles this OPTIONS catalog before mount dispatch.
            // Root MCP tool output cannot assert that a native directory is MCP.
            // Keep the same connected publisher for verification and forwarding.
            match raw_shell_mount_is_mcp(&peer, &target).await {
                Ok(true) => {}
                Ok(false) => {
                    return rpc_result(
                        rpc,
                        tool_error(
                            "Raw shell calls require an MCP mount; use the account root shell for directories",
                        ),
                        None,
                    );
                }
                Err(message) => return rpc_result(rpc, tool_error(message), None),
            }
        }
        let routed = request.uri().query().map_or_else(
            || target.path.clone(),
            |query| format!("{}?{query}", target.path),
        );
        let uri = match routed.parse() {
            Ok(uri) => uri,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        };
        *request.uri_mut() = uri;
        let method = request.method().clone();
        let response = match send_to_publisher(&peer, request).await {
            Ok(response) => response,
            Err(status) => return status.into_response(),
        };
        if response.status().is_success() {
            let mut raw = self.access_sessions.raw.lock().expect("raw sessions");
            if method == Method::DELETE {
                raw.remove(&(
                    key.to_owned(),
                    client.to_owned(),
                    endpoint,
                    session.unwrap_or_default(),
                ));
            } else if let Some(id) = response
                .headers()
                .get(MCP_SESSION_HEADER)
                .and_then(|value| value.to_str().ok())
            {
                if raw.len() >= MAX_SESSIONS {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                raw.insert(
                    (key.to_owned(), client.to_owned(), endpoint, id.to_owned()),
                    RawSession::new(&target),
                );
            } else if rpc["method"] == "initialize" {
                if raw.len() >= MAX_SESSIONS {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                raw.insert(
                    (key.to_owned(), client.to_owned(), endpoint, String::new()),
                    RawSession::new(&target),
                );
            }
        }
        public_response(response, billing).await
    }

    async fn access_command(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        command: &str,
    ) -> Result<Value, Value> {
        let (verb, arg) = split(command.trim());
        if verb == "help" && arg.is_empty() {
            return Ok(json!({"content":[{"type":"text","text":HELP}]}));
        }
        if verb == "action" {
            let result = self
                .access_query(bearer, json!({"op":"status","action_id":arg}), client)
                .await
                .map_err(|_| tool_error("Action unavailable"))?;
            return Ok(output(result));
        }
        if matches!(
            verb,
            "access" | "share" | "lock" | "chmod" | "user" | "human"
        ) {
            let mut action: Value = serde_json::from_str(arg)
                .map_err(|_| tool_error("provide JSON action arguments"))?;
            if !action.is_object() {
                return Err(tool_error("provide a JSON object"));
            }
            if action.get("password").is_some()
                || action.get("new_password").is_some()
                || action.get("old_password").is_some()
            {
                return Err(tool_error(
                    "Enter passwords only on the server-generated human page",
                ));
            }
            if action["kind"].is_null() {
                action["kind"] = json!(match verb {
                    "share" => "grant",
                    "lock" => "set_password",
                    "chmod" => "permissions",
                    "user" => "visibility",
                    "human" => "confirm",
                    _ => return Err(tool_error("provide an action kind")),
                });
            }
            let action_path = action
                .as_object_mut()
                .expect("validated action")
                .remove("path");
            if matches!(
                action["kind"].as_str(),
                Some("visibility" | "confirm" | "choice")
            ) {
                if action_path.is_some() {
                    return Err(tool_error("Global human actions do not accept a path"));
                }
                let result = self
                    .access_query(
                        bearer,
                        json!({"op":"action","device":"default","path":"/","action":action}),
                        client,
                    )
                    .await
                    .map_err(|_| tool_error("Action request failed"))?;
                return Ok(output(result));
            }
            let raw = action_path
                .as_ref()
                .and_then(Value::as_str)
                .filter(|path| !path.trim().is_empty())
                .ok_or_else(|| {
                    tool_error("Resource actions require an explicit nonempty string path")
                })?;
            let path = normalized(&shell.root, &shell.cwd, raw).map_err(tool_error)?;
            let target = self
                .access_target(key, bearer, client, &path, shell.home.as_deref())
                .await?;
            let result=self.access_query(bearer,json!({"op":"action","owner":target.owner,"device":target.device,"path":target.path,"action":action}),client).await.map_err(|status|tool_error(if status==StatusCode::FORBIDDEN{"Permission denied"}else{"Action request failed"}))?;
            return Ok(output(result));
        }
        if verb == "exit" && arg.is_empty() {
            let (root, cwd, selected, home) = shell
                .frames
                .pop()
                .ok_or_else(|| tool_error("already at the outermost shell"))?;
            shell.root = root;
            shell.cwd = cwd;
            shell.selected = selected;
            shell.home = home;
            return Ok(output(location(shell)));
        }
        if verb == "exec" && arg.is_empty() {
            shell.selected = None;
            return Ok(output(location(shell)));
        }
        if verb == "call" {
            let (target, call, direct) = if let Some((path, call)) = split_direct_call(arg) {
                let path = normalized(&shell.root, &shell.cwd, path).map_err(tool_error)?;
                (
                    self.access_target(key, bearer, client, &path, shell.home.as_deref())
                        .await?,
                    call,
                    true,
                )
            } else {
                let selected = shell
                    .selected
                    .as_ref()
                    .ok_or_else(|| tool_error("select a mounted MCP with exec first"))?;
                (selected.target.clone(), arg, false)
            };
            self.access_check(bearer, client, &target, "call").await?;
            let (tool, data) = split(call);
            if tool.is_empty() {
                return Err(tool_error("provide a tool name"));
            }
            let args: Value = if data.is_empty() {
                json!({})
            } else {
                serde_json::from_str(data).map_err(|_| tool_error("invalid tool arguments"))?
            };
            if !args.is_object() {
                return Err(tool_error("tool arguments must be an object"));
            }
            let command = if direct {
                format!("call {} {tool} {args}", target.path)
            } else {
                format!(
                    "resume {} call {tool} {args}",
                    shell.selected.as_ref().expect("selected").context
                )
            };
            return self.access_send(&target, &command).await;
        }
        if !matches!(
            verb,
            "ls" | "read"
                | "write"
                | "edit"
                | "create"
                | "append"
                | "cd"
                | "chroot"
                | "exec"
                | "enter"
        ) {
            return Err(tool_error("unknown command; run help"));
        }
        let (raw, mut json_args) = arguments(arg).map_err(tool_error)?;
        let path = if verb == "cd" && raw.is_empty() {
            shell.root.clone()
        } else {
            normalized(&shell.root, &shell.cwd, &raw).map_err(tool_error)?
        };
        if path == GUIDE_PATH && shell.root == "/" {
            match verb {
                "read" => return read_guide(&path, json_args.as_ref()),
                "ls" => {
                    let guide = site_guide().map_err(|_| tool_error("SKILLS.md is unavailable"))?;
                    return Ok(output(
                        json!({"path":path,"entries":[guide_entry(&path, guide.len())]}),
                    ));
                }
                "write" | "edit" | "create" | "append" => {
                    return Err(tool_error("SKILLS.md is read-only"));
                }
                _ => {}
            }
        }
        if verb == "ls" && path == "/" && self.primary_device(key).is_none() {
            let mut entries = vec![
                directory_entry("_host", "/_host"),
                directory_entry("_hosts", "/_hosts"),
                directory_entry("_users", "/_users"),
            ];
            if let Ok(guide) = site_guide() {
                entries.insert(0, guide_entry(GUIDE_PATH, guide.len()));
            }
            return Ok(output(json!({"path":path,"entries":entries})));
        }
        if verb == "ls" && path == "/_hosts" {
            let mut entries = Vec::new();
            for (name, _) in self.connected_devices(key) {
                let decision = self
                    .access_query(
                        bearer,
                        json!({"op":"check","device":name,"path":"/","permission":"inspect"}),
                        client,
                    )
                    .await
                    .map_err(|_| tool_error("Access service unavailable"))?;
                if decision["allowed"] == true {
                    entries.push(directory_entry(&name, &child("/_hosts", &name)));
                }
            }
            return Ok(output(json!({"path":path,"entries":entries})));
        }
        if verb == "ls" && path == "/_users" {
            return self
                .access_query(bearer, json!({"op":"users"}), client)
                .await
                .map(output)
                .map_err(|_| tool_error("User directory unavailable"));
        }
        if matches!(verb, "cd" | "chroot" | "exec" | "enter")
            && matches!(path.as_str(), "/_hosts" | "/_users")
        {
            if verb == "enter" {
                if shell.frames.len() >= 8 {
                    return Err(tool_error("shell nesting limit reached"));
                }
                shell.frames.push((
                    shell.root.clone(),
                    shell.cwd.clone(),
                    shell.selected.clone(),
                    shell.home.clone(),
                ));
            }
            shell.cwd = path.clone();
            shell.selected = None;
            if verb == "chroot" {
                shell.root = path;
            }
            return Ok(output(location(shell)));
        }
        let target = self
            .access_target(key, bearer, client, &path, shell.home.as_deref())
            .await?;
        if verb == "ls" {
            return Ok(self.access_listing(bearer, client, &target).await);
        }
        if verb == "create" {
            let mut parent = target.clone();
            parent.path = target
                .path
                .rsplit_once('/')
                .map(|(path, _)| if path.is_empty() { "/" } else { path })
                .unwrap_or("/")
                .to_owned();
            self.access_check(bearer, client, &parent, "create").await?;
        }
        let permission = match verb {
            "read" => "read",
            "write" | "edit" | "append" => "write",
            "create" => "create",
            _ => "traverse",
        };
        self.access_check(bearer, client, &target, permission)
            .await?;
        if verb == "read" && target.path == GUIDE_PATH {
            return read_guide(&path, json_args.as_ref());
        }
        if matches!(verb, "cd" | "chroot" | "exec" | "enter") {
            if verb == "enter" && shell.frames.len() >= 8 {
                return Err(tool_error("shell nesting limit reached"));
            }
            let listing = self
                .access_send(&target, &format!("ls {}", json!({"path":target.path})))
                .await?;
            let directory = listing["isError"] != true
                && listing["structuredContent"]["entries"].is_array()
                && !listing["structuredContent"]["entries"]
                    .as_array()
                    .is_some_and(|entries| {
                        entries.len() == 1
                            && entries[0]["kind"] == "file"
                            && entries[0]["path"] == target.path
                    });
            let mut tools = None;
            let selected = if directory {
                None
            } else if matches!(verb, "exec" | "enter") {
                self.access_check(bearer, client, &target, "read").await?;
                let mut result = self
                    .access_send(&target, &format!("exec {}", json!({"path":target.path})))
                    .await?;
                if result["isError"] == true {
                    return Err(result);
                }
                let context = result["structuredContent"]["context"]
                    .as_str()
                    .ok_or_else(|| tool_error("Device did not provide a selected MCP context"))?
                    .to_owned();
                tools = Some(result["structuredContent"]["tools"].take());
                Some(Selected {
                    target: target.clone(),
                    context,
                })
            } else {
                return Err(tool_error("directory not found"));
            };
            if verb == "enter" {
                shell.frames.push((
                    shell.root.clone(),
                    shell.cwd.clone(),
                    shell.selected.clone(),
                    shell.home.clone(),
                ));
            }
            if target.key == key {
                shell.home = Some(target.device.clone());
            }
            if directory {
                shell.cwd = path.clone();
            }
            if verb == "chroot" {
                shell.root = path;
            }
            shell.selected = selected;
            let mut state = location(shell);
            if let Some(tools) = tools {
                state["tools"] = tools;
            }
            return Ok(output(state));
        }
        let mut params = json_args
            .take()
            .unwrap_or_else(|| json!({"path":target.path}));
        params["path"] = json!(target.path);
        let mut result = self
            .access_send(&target, &format!("{verb} {params}"))
            .await?;
        if result["isError"] != true
            && let Some(data) = result.get_mut("structuredContent")
        {
            data["path"] = json!(path);
            if verb != "read" {
                result = output(data.take());
            }
        }
        Ok(result)
    }
}

fn location(shell: &Shell) -> Value {
    json!({"root":shell.root,"cwd":shell.cwd,"active":shell.selected.as_ref().map(|selected|&selected.target.display)})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota_session(owner: &str, age: u64) -> Session {
        Session {
            owner: owner.into(),
            client: "fixture-client".into(),
            endpoint: "/".into(),
            activity: Instant::now() - Duration::from_secs(age),
            shell: Arc::new(AsyncMutex::new(Shell {
                root: "/".into(),
                cwd: "/".into(),
                home: None,
                selected: None,
                frames: Vec::new(),
            })),
        }
    }

    fn owner_quota() -> HashMap<String, Session> {
        (0..OWNER_SESSION_LIMIT)
            .map(|index| {
                (
                    format!("session-{index}"),
                    quota_session("owner-a", index as u64),
                )
            })
            .collect()
    }

    #[test]
    fn session_quota_reclaims_the_least_recent_owned_session() {
        let mut sessions = owner_quota();
        let oldest = format!("session-{}", OWNER_SESSION_LIMIT - 1);
        assert!(make_session_room(&mut sessions, "owner-a"));
        assert_eq!(sessions.len(), OWNER_SESSION_LIMIT - 1);
        assert!(!sessions.contains_key(&oldest));
        assert!(sessions.contains_key("session-0"));
        sessions.insert("replacement".into(), quota_session("owner-a", 0));
        assert_eq!(sessions.len(), OWNER_SESSION_LIMIT);
    }

    #[test]
    fn session_quota_preserves_busy_shells_and_selects_the_next_idle_one() {
        let mut sessions = owner_quota();
        let oldest = format!("session-{}", OWNER_SESSION_LIMIT - 1);
        let next = format!("session-{}", OWNER_SESSION_LIMIT - 2);
        let busy = sessions[&oldest].shell.clone().try_lock_owned().unwrap();
        assert!(make_session_room(&mut sessions, "owner-a"));
        assert!(sessions.contains_key(&oldest));
        assert!(!sessions.contains_key(&next));
        drop(busy);
    }

    #[test]
    fn session_quota_does_not_jump_a_queued_shell_command() {
        let mut sessions = owner_quota();
        let oldest = format!("session-{}", OWNER_SESSION_LIMIT - 1);
        let next = format!("session-{}", OWNER_SESSION_LIMIT - 2);
        let shell = sessions[&oldest].shell.clone();
        let busy = shell.clone().try_lock_owned().unwrap();
        let mut waiting = Box::pin(shell.lock_owned());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::future::Future::poll(waiting.as_mut(), &mut context).is_pending());
        drop(busy);
        assert!(make_session_room(&mut sessions, "owner-a"));
        assert!(sessions.contains_key(&oldest));
        assert!(!sessions.contains_key(&next));
        assert!(std::future::Future::poll(waiting.as_mut(), &mut context).is_ready());
    }

    #[test]
    fn session_quota_rejects_when_all_owned_shells_are_busy() {
        let mut sessions = owner_quota();
        let busy: Vec<_> = sessions
            .values()
            .map(|entry| entry.shell.clone().try_lock_owned().unwrap())
            .collect();
        assert!(!make_session_room(&mut sessions, "owner-a"));
        assert_eq!(sessions.len(), OWNER_SESSION_LIMIT);
        drop(busy);
    }

    #[test]
    fn session_quota_does_not_evict_other_owners_or_evict_below_the_limit() {
        let mut sessions = owner_quota();
        let other = quota_session("owner-b", 3600);
        let original = other.shell.clone();
        sessions.insert("other-owner".into(), other);
        assert!(make_session_room(&mut sessions, "owner-b"));
        assert_eq!(sessions.len(), OWNER_SESSION_LIMIT + 1);
        assert!(make_session_room(&mut sessions, "owner-a"));
        assert!(Arc::ptr_eq(&sessions["other-owner"].shell, &original));
        assert_eq!(sessions["other-owner"].owner, "owner-b");
        assert_eq!(sessions.len(), OWNER_SESSION_LIMIT);
    }

    #[test]
    fn session_quota_keeps_saved_contexts_and_their_identity_bindings() {
        let mut sessions = owner_quota();
        let oldest = format!("session-{}", OWNER_SESSION_LIMIT - 1);
        let saved = sessions[&oldest].clone();
        saved.shell.try_lock().unwrap().cwd = "/_users".into();
        let contexts = HashMap::from([("context".to_owned(), saved)]);
        assert!(make_session_room(&mut sessions, "owner-a"));
        assert!(!sessions.contains_key(&oldest));
        let context = &contexts["context"];
        assert_eq!(context.owner, "owner-a");
        assert_eq!(context.client, "fixture-client");
        assert_eq!(context.endpoint, "/");
        assert_eq!(context.shell.try_lock().unwrap().cwd, "/_users");
    }

    #[test]
    fn session_quota_keeps_the_global_hard_limit_without_eviction() {
        let mut sessions: HashMap<_, _> = (0..MAX_SESSIONS)
            .map(|index| {
                (
                    format!("session-{index}"),
                    quota_session(&format!("owner-{}", index / OWNER_SESSION_LIMIT), 0),
                )
            })
            .collect();
        let original = sessions["session-0"].shell.clone();
        assert!(!make_session_room(&mut sessions, "owner-0"));
        assert!(!make_session_room(&mut sessions, "new-owner"));
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert!(Arc::ptr_eq(&sessions["session-0"].shell, &original));
    }

    fn raw_target() -> Target {
        Target {
            owner: Some("alice".into()),
            key: "owner-a".into(),
            device: "light".into(),
            path: "/tool".into(),
            display: "/_users/alice/~light/tool".into(),
            projection: true,
        }
    }

    #[test]
    fn raw_session_keeps_its_resolved_owner_device_and_path() {
        let target = raw_target();
        let session = RawSession::new(&target);
        assert!(session.matches(&target));
        let mut changed = target.clone();
        changed.key = "owner-b".into();
        assert!(!session.matches(&changed));
        let mut changed = target.clone();
        changed.device = "other".into();
        assert!(!session.matches(&changed));
        let mut changed = target;
        changed.path = "/other".into();
        assert!(!session.matches(&changed));
    }

    #[test]
    fn raw_shell_requires_a_trusted_exact_mcp_catalog_entry() {
        let mut target = raw_target();
        assert!(raw_shell_is_mcp(
            &json!({"version":1,"entries":[
                {"path":"/tool","kind":"mcp"}
            ]}),
            &target
        ));
        for kind in ["directory", "file", "meta"] {
            assert!(!raw_shell_is_mcp(
                &json!({"version":1,"entries":[
                    {"path":"/tool","kind":kind}
                ]}),
                &target
            ));
        }
        for catalog in [
            json!({"version":1,"entries":[{"path":"/other","kind":"mcp"}]}),
            json!({"version":2,"entries":[{"path":"/tool","kind":"mcp"}]}),
            json!({"version":1,"entries":[
                {"path":"/tool","kind":"mcp"}, {"path":"/tool","kind":"directory"}
            ]}),
            json!({"structuredContent":{"entries":[
                {"name":"tool","path":"/tool","kind":"mcp"}
            ]}}),
            json!({}),
        ] {
            assert!(!raw_shell_is_mcp(&catalog, &target));
        }
        target.path = "/".into();
        assert!(raw_shell_is_mcp(
            &json!({"version":1,"entries":[
                {"path":"/","kind":"mcp"}
            ]}),
            &target
        ));
    }

    #[test]
    fn projected_resources_cannot_address_internal_publisher_routes() {
        for path in ["/_", "/_/meta", "//_/meta", "/docs/../_/meta", "/%5f/meta"] {
            assert!(public_target_path(path).is_err(), "{path}");
        }
        assert_eq!(public_target_path("/docs/_/meta").unwrap(), "/docs/_/meta");
        assert_eq!(public_target_path("/notes").unwrap(), "/notes");
        assert_eq!(public_target_path("/").unwrap(), "/");
    }

    #[test]
    fn path_normalization_stays_inside_root() {
        assert_eq!(
            normalized("/docs", "/docs/sub", "../../secret").unwrap(),
            "/docs/secret"
        );
        assert_eq!(
            normalized("/docs", "/docs/sub", "/docs/file").unwrap(),
            "/docs/file"
        );
        assert_eq!(
            normalized("/", "/docs", "/_users/alice/~light/file").unwrap(),
            "/_users/alice/~light/file"
        );
        for path in ["/%2e%2e/secret", "/a\\b", "/a\0b"] {
            assert!(normalized("/", "/", path).is_err());
        }
    }
    #[test]
    fn private_context_ids_are_unpredictable_and_distinct() {
        let a = random_id("ctx-").unwrap();
        let b = random_id("ctx-").unwrap();
        assert_eq!(a.len(), 52);
        assert_ne!(a, b);
    }
    #[test]
    fn json_paths_preserve_unicode_and_spaces() {
        let (path, obj) = arguments(r#"{"path":"/资料/a b.txt","text":"hello"}"#).unwrap();
        assert_eq!(path, "/资料/a b.txt");
        assert_eq!(obj.unwrap()["text"], "hello");
    }
}
