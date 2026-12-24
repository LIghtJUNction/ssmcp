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

use super::hosts::{output, send_shell, send_shell_in, tool_error};
use super::{DEFAULT_PUBLISHER, MCP_SESSION_HEADER, Meter, Publisher, Relay, public_response};
use crate::proxy::mcp::{self, protocol_version, reply, request_id, valid_protocol_header};
use crate::shell_program::execution_arguments;

#[path = "cloud.rs"]
mod cloud;
#[path = "collaboration.rs"]
mod collaboration;

// Transport availability is separate from an authorization decision. Callers
// that do not schedule resumable work still receive the original tool response.
pub(super) struct AccessError {
    pub(super) response: Value,
    pub(super) retryable: bool,
}

impl From<Value> for AccessError {
    fn from(response: Value) -> Self {
        Self {
            response,
            retryable: false,
        }
    }
}

impl AccessError {
    fn service(status: StatusCode, message: &str) -> Self {
        Self {
            response: tool_error(message),
            retryable: matches!(
                status,
                StatusCode::REQUEST_TIMEOUT
                    | StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            ),
        }
    }
}

const MAX_GUIDE: u64 = 64 * 1024;

fn site_guide() -> std::io::Result<String> {
    let Some(path) =
        std::env::var_os("SSMCP_AGENTS_FILE").or_else(|| std::env::var_os("SSMCP_SKILLS_FILE"))
    else {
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
            "invalid AGENTS.md",
        ));
    }
    Ok(text)
}

const LIMIT: usize = 8 * 1024 * 1024;
const MAX_SESSIONS: usize = 16_384;
const OWNER_SESSION_LIMIT: usize = 128;
const IDLE: Duration = Duration::from_secs(3600);
const CONTEXT_IDLE: Duration = Duration::from_secs(300);
const HELP: &str = "read /AGENTS.md               Read server instructions first\nread /_users/me/AGENTS.md     Read your account instructions\nread /_hosts/DEVICE/AGENTS.md Read device instructions before using it\nls /_skills                  Browse optional NAME/SKILL.md files in each scope\nhelp                         Show this help\nlayout [JSON]                Read supported namespace layouts without changing session\nagent help                   Discover agents and exchange same-account messages\nnet VERB [JSON | options]     Discover and use authorized network exits; net help\nstat PATH                    Show file type, mode and metadata\nls [PATH]                    List files and directories\nread PATH                    Read a file (JSON offset/limit and base64 supported)\nwrite/edit/create/append JSON Change file contents\nexec PATH [JSON]             Execute a file with JSON arguments\nexec {\"path\":\"...\",\"args\":{...}}  Execute a path containing spaces\ncd/chroot PATH               Change the current directory or filesystem root\npwd                          Show the current directory and root\nresume CONTEXT COMMAND       Continue this client's saved directory session\nupload/download JSON         Transfer files over HTTPS\ntransfer SOURCE DESTINATION  Copy a file between devices\ntransfer status/resume/cancel ID; transfer list   Inspect background copies\nreceive_file JSON            Receive a platform HTTPS file reference\nls /_hosts                   List your connected devices\nls /_host                    Browse this session's device\nls /_shared                  Browse shares from trusted relays\nls /_users                   List public user names\nls /_users/NAME              Browse a user's permitted files\nls /_users/NAME/~DEVICE      Browse a specific shared device\naccess JSON                  Request a human-confirmed resource operation\nshare {\"path\":\"/docs\",\"user\":\"alice\",\"permissions\":\"r-x\"}\nshare {\"path\":\"/_hosts/DEVICE/files/report.pdf\",\"visibility\":\"unlisted\",\"expires_in\":86400}   Human-confirmed link (public lists it). Use snapshot=true for a read-only offline copy (up to 32 MiB) when configured. Use user@relay for named shares, rw- for file replacement, --x for a fixed binary with no arguments\naccess {\"kind\":\"revoke_link\",\"path\":\"/_hosts/DEVICE/files/report.pdf\",\"share_id\":\"ID\"}\nlock {\"path\":\"/docs\"}       Set a password on the returned human page\nchmod {\"path\":\"/docs\",\"mode\":\"0750\"}\nuser {\"visible\":true}        Request public name visibility\nhuman {\"kind\":\"choice\",\"question\":\"Choose\",\"choices\":[\"A\",\"B\"]}\naction ID                    Read an action's status";

#[derive(Default)]
pub(super) struct AccessSessions {
    sessions: Mutex<HashMap<String, Session>>,
    contexts: Mutex<HashMap<String, Session>>,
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
}

fn path_within(root: &str, path: &str) -> bool {
    root == "/"
        || path == root
        || path
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn valid_location(shell: &Shell) -> bool {
    normalized("/", "/", &shell.root).as_deref() == Ok(shell.root.as_str())
        && normalized("/", "/", &shell.cwd).as_deref() == Ok(shell.cwd.as_str())
        && path_within(&shell.root, &shell.cwd)
}

fn resumable(current: &Shell, saved: &Shell) -> bool {
    valid_location(current) && valid_location(saved) && path_within(&current.root, &saved.root)
}

/// Borrow the saved shell for this command without rebinding the MCP session.
/// Keep both roots stable during execution and order locks to avoid mutual-resume deadlocks.
async fn guarded_shell(
    current: &Session,
    active: &Session,
) -> Result<
    (
        Option<tokio::sync::OwnedMutexGuard<Shell>>,
        tokio::sync::OwnedMutexGuard<Shell>,
    ),
    Value,
> {
    if Arc::ptr_eq(&current.shell, &active.shell) {
        let shell = active.shell.clone().lock_owned().await;
        return if valid_location(&shell) {
            Ok((None, shell))
        } else {
            Err(tool_error(
                "Directory context contains an invalid root or working directory",
            ))
        };
    }
    let (current, saved) = if Arc::as_ptr(&current.shell) < Arc::as_ptr(&active.shell) {
        let current = current.shell.clone().lock_owned().await;
        let saved = active.shell.clone().lock_owned().await;
        (current, saved)
    } else {
        let saved = active.shell.clone().lock_owned().await;
        let current = current.shell.clone().lock_owned().await;
        (current, saved)
    };
    if !resumable(&current, &saved) {
        return Err(tool_error(
            "Saved directory context is outside the current filesystem root",
        ));
    }
    Ok((Some(current), saved))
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

// The FUSE adapter is Linux-only. These are the Linux errno wire values,
// independent of the OS hosting the relay (including Windows).
fn system_file_error(message: &str, errno: u32) -> Value {
    let mut result = tool_error(message);
    result["structuredContent"] = json!({"errno":errno});
    result
}

fn system_virtual_path(path: &str) -> bool {
    path == "/_admin"
        || path.starts_with("/_admin/")
        || path
            .strip_prefix("/_users/")
            .and_then(|rest| rest.split('/').next())
            .is_some_and(|name| name.eq_ignore_ascii_case("public"))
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
    // This is a JSON shell path, not a URI. Percent escapes are literal filename
    // bytes and are never decoded; provider names such as "a%2Fb" stay one entry.
    if input.len() > 4096 || input.chars().any(|c| c.is_control() || c == '\\') {
        return Err("invalid resource path");
    }
    let absolute = input.starts_with('/');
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

fn node_mode(node: &Value) -> Option<u16> {
    if !matches!(node["kind"].as_str(), Some("file" | "directory")) {
        return None;
    }
    let value = node["mode"].as_str()?;
    (value.len() == 4
        && value.starts_with('0')
        && value.bytes().all(|byte| (b'0'..=b'7').contains(&byte)))
    .then(|| u16::from_str_radix(value, 8).ok())
    .flatten()
}

fn redact_unreadable_descriptors(node: &mut Value) {
    if node_mode(node).is_some_and(|mode| mode & 0o400 != 0) {
        return;
    }
    if let Some(fields) = node.as_object_mut() {
        for field in ["description", "inputSchema", "outputSchema"] {
            fields.remove(field);
        }
    }
}

fn shell_tools(root: bool) -> Value {
    let mut tool = crate::shell_program::tool();
    super::transfer::decorate_shell(&mut tool);
    tool["description"] = json!(format!(
        "{} {}",
        cloud::INSTRUCTIONS,
        tool["description"].as_str().unwrap_or_default()
    ));
    let mut tools = vec![tool];
    if root {
        tools.push(super::transfer::receive_descriptor());
    }
    tools.push(super::transfer::wait_event_descriptor());
    json!({"tools":tools})
}

fn directory_entry(name: &str, path: &str) -> Value {
    json!({"name":name,"path":path,"kind":"directory","mode":"0555"})
}

fn rpc_result(rpc: &Value, result: Value, session: Option<String>) -> Response {
    if session.is_none() {
        return mcp::success(rpc, result);
    }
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

    async fn negotiated_system_resources(&self, bearer: &HeaderValue, client: &str) -> bool {
        if !self
            .meter
            .as_ref()
            .is_some_and(|meter| meter.system_resources_v1())
        {
            return false;
        }
        // No capability is inferred from an HTTP success alone. Legacy or
        // disabled Meter uses the original user namespace, with original ACLs.
        self.access_query(
            bearer,
            json!({"op":"system","path":"/","action":{"verb":"capabilities"}}),
            client,
        )
        .await
        .is_ok_and(|reply| reply["system_resources_version"] == 1 && reply["enabled"] == true)
    }

    async fn system_command(
        &self,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        verb: &str,
        path: &str,
        args: Option<Value>,
    ) -> Result<Value, Value> {
        if !matches!(verb, "stat" | "ls" | "read" | "exec" | "cd") {
            return Err(system_file_error(
                "System resources are read-only; file mutation and scope changes are unavailable",
                30,
            ));
        }
        let mut args = args.unwrap_or_else(|| json!({}));
        if verb != "exec" {
            if let Some(obj) = args.as_object_mut() {
                obj.remove("path");
            }
        }
        if !args.is_object() {
            return Err(system_file_error("Invalid system resource arguments", 22));
        }
        let op = if verb == "cd" { "stat" } else { verb };
        let data = self.access_query(bearer, json!({"op":"system","path":path,"action":{"verb":op,"args":args}}), client)
            .await.map_err(|status| { let (message, errno) = match status {
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => ("System resource permission denied", 13),
                StatusCode::CONFLICT => ("Public account name conflicts with an existing account; contact the administrator", 13),
                StatusCode::BAD_REQUEST => ("Invalid system resource arguments", 22),
                StatusCode::NOT_FOUND => ("System resource not found", 2),
                _ => ("System resource service unavailable", 5),
            }; system_file_error(message, errno) })?;
        if verb == "cd" {
            if data["kind"] != "directory" || data["path"] != path {
                return Err(tool_error("System directory unavailable"));
            }
            shell.cwd = path.into();
            return Ok(output(location(shell)));
        }
        Ok(output(data))
    }

    async fn admin_listing(&self, bearer: &HeaderValue, client: &str, entries: &mut Vec<Value>) {
        if !self.negotiated_system_resources(bearer, client).await {
            return;
        }
        entries.retain(|entry| entry["path"] != "/_admin" && entry["name"] != "_admin");
        if let Ok(data) = self
            .access_query(
                bearer,
                json!({"op":"system","path":"/_admin","action":{"verb":"stat"}}),
                client,
            )
            .await
            && data["path"] == "/_admin"
            && data["kind"] == "directory"
        {
            entries.push(directory_entry("_admin", "/_admin"));
        }
    }

    async fn access_target(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        display: &str,
        home: Option<&str>,
    ) -> Result<Target, Value> {
        self.access_target_typed(key, bearer, client, display, home)
            .await
            .map_err(|error| error.response)
    }

    async fn access_target_typed(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        display: &str,
        home: Option<&str>,
    ) -> Result<Target, AccessError> {
        let canonical = normalized("/", "/", display).map_err(tool_error)?;
        let display = canonical.as_str();
        if system_virtual_path(display) && self.negotiated_system_resources(bearer, client).await {
            return Err(
                tool_error("System resources use their dedicated read-only interface").into(),
            );
        }
        let (owner, device, path, projection) = if let Some(rest) = display.strip_prefix("/_users/")
        {
            let (name, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if name.is_empty() || name.starts_with('_') {
                return Err(tool_error("user unavailable").into());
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
                return Err(tool_error("reserved directories are outside user projections").into());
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
                return Err(tool_error("reserved resource namespace").into());
            }
            (None, home.map(str::to_owned), display.to_owned(), false)
        };
        let path = public_target_path(&path).map_err(tool_error)?;
        let identity = self
            .access_query(bearer, json!({"op":"resolve","owner":owner}), client)
            .await
            .map_err(|status| {
                AccessError::service(status, "user unavailable or access service unavailable")
            })?;
        let owner_key = identity["owner_key"]
            .as_str()
            .ok_or_else(|| tool_error("invalid account identity"))?
            .to_owned();
        if owner.is_none() && owner_key != key {
            return Err(tool_error("account identity mismatch").into());
        }
        let device = device
            .or_else(|| self.primary_device(&owner_key))
            .ok_or_else(|| tool_error("Device is offline or unavailable"))?;
        if !(device == DEFAULT_PUBLISHER || crate::config::valid_publisher(&device)) {
            return Err(tool_error("invalid device name").into());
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
        self.access_check_typed(bearer, client, target, permission)
            .await
            .map_err(|error| error.response)
    }

    async fn access_check_typed(
        &self,
        bearer: &HeaderValue,
        client: &str,
        target: &Target,
        permission: &str,
    ) -> Result<(), AccessError> {
        let decision = self.access_query(bearer, json!({"op":"check","owner":target.owner,"device":target.device,"path":target.path,"permission":permission}), client).await
            .map_err(|status| AccessError::service(status, "Access service unavailable; request was not executed"))?;
        if decision["owner_key"] != target.key {
            return Err(tool_error("Resource owner changed; resolve the path again").into());
        }
        if decision["allowed"] == true {
            Ok(())
        } else {
            Err(denied(decision).into())
        }
    }

    pub(super) async fn network_access_check(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        device: &str,
        permission: &str,
    ) -> Result<(), Value> {
        let target = self
            .access_target(
                key,
                bearer,
                client,
                &format!("/_hosts/{device}/network"),
                None,
            )
            .await?;
        if target.key != key || target.device != device || target.path != "/network" {
            return Err(tool_error("Network target changed"));
        }
        self.access_check(bearer, client, &target, permission).await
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
        self.transfer_access_check_typed(key, bearer, client, device, path, permission)
            .await
            .map_err(|error| error.response)
    }

    pub(super) async fn transfer_access_check_typed(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        device: &str,
        path: &str,
        permission: &str,
    ) -> Result<(), AccessError> {
        if !matches!(permission, "read" | "write" | "create") {
            return Err(tool_error("Invalid transfer permission").into());
        }
        let display = format!("/_hosts/{device}{path}");
        let target = self
            .access_target_typed(key, bearer, client, &display, None)
            .await?;
        if target.key != key
            || target.owner.is_some()
            || target.device != device
            || target.path != path
        {
            return Err(tool_error("Transfer target changed; request a new transfer").into());
        }
        if permission != "read" {
            let mut parent = target.clone();
            parent.path = path
                .rsplit_once('/')
                .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
                .unwrap_or("/")
                .to_owned();
            self.access_check_typed(bearer, client, &parent, "create")
                .await?;
        }
        if permission == "create" {
            Ok(())
        } else {
            self.access_check_typed(bearer, client, &target, permission)
                .await
        }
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

    async fn publisher_stat(&self, target: &Target) -> Result<Value, Value> {
        let result = self
            .access_send(target, &format!("stat {}", json!({"path":target.path})))
            .await?;
        if result["isError"] == true {
            return Err(result);
        }
        let node = result["structuredContent"].clone();
        if node["path"] != target.path || node_mode(&node).is_none() {
            return Err(tool_error("Device returned invalid filesystem metadata"));
        }
        Ok(node)
    }

    async fn access_stat(
        &self,
        bearer: &HeaderValue,
        client: &str,
        target: &Target,
    ) -> Result<Value, Value> {
        self.access_check(bearer, client, target, "inspect").await?;
        let mut node = self.publisher_stat(target).await?;
        node["name"] = json!(
            target
                .path
                .rsplit('/')
                .find(|part| !part.is_empty())
                .unwrap_or("root")
        );
        let decorated = self
            .access_query(
                bearer,
                json!({"op":"decorate","owner":target.owner,"device":target.device,
                "path":target.path,"entries":[node]}),
                client,
            )
            .await
            .map_err(|_| tool_error("Access service unavailable"))?;
        let mut node = decorated["entries"]
            .as_array()
            .and_then(|entries| {
                (entries.len() == 1
                    && entries[0]["path"] == target.path
                    && node_mode(&entries[0]).is_some())
                .then(|| entries[0].clone())
            })
            .ok_or_else(|| tool_error("File metadata unavailable or permission denied"))?;
        redact_unreadable_descriptors(&mut node);
        node["path"] = json!(target.display);

        Ok(node)
    }

    async fn access_listing(&self, bearer: &HeaderValue, client: &str, target: &Target) -> Value {
        // A user may share a device without sharing their primary publisher.
        // Keep the implicit primary path readable, but list each device just once.
        if target.projection
            && target.path == "/"
            && !target.display.split('/').any(|part| part.starts_with('~'))
        {
            let mut devices = Vec::new();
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
            if devices.is_empty() {
                return tool_error("Permission denied");
            }
            return output(
                json!({"path":target.display,"kind":"directory","mode":"0555","entries":devices}),
            );
        }
        let mut node = match self.access_stat(bearer, client, target).await {
            Ok(node) => node,
            Err(error) => return error,
        };
        if node["kind"] == "file" {
            node["entries"] = json!([node.clone()]);
            return output(node);
        }
        if let Err(error) = self.access_check(bearer, client, target, "list").await {
            return error;
        }
        let result = match self
            .access_send(target, &format!("ls {}", json!({"path":target.path})))
            .await
        {
            Ok(result) => result,
            Err(error) => return error,
        };
        if result["isError"] == true {
            return result;
        }
        if result["structuredContent"]["path"] != target.path
            || result["structuredContent"]["kind"] != "directory"
        {
            return tool_error("Device returned invalid directory metadata");
        }
        let Some(mut entries) = result["structuredContent"]["entries"].as_array().cloned() else {
            return tool_error("Device returned an invalid directory listing");
        };
        if target.projection && target.path == "/" {
            // Shared devices expose mounts only. Guides belong to the owner's
            // private context, even when an older publisher advertises them.
            entries.retain(|entry| {
                entry["name"].as_str().is_some_and(|name| {
                    !name.starts_with('_')
                        && !name.starts_with('~')
                        && !matches!(name, "SKILLS.md" | "AGENTS.md" | "$$skills")
                })
            });
        }
        let decorated = match self
            .access_query(
                bearer,
                json!({"op":"decorate","owner":target.owner,"device":target.device,
                "path":target.path,"entries":entries}),
                client,
            )
            .await
        {
            Ok(value) => value,
            Err(_) => return tool_error("Access service unavailable"),
        };
        let Some(mut entries) = decorated["entries"].as_array().cloned() else {
            return tool_error("Access service returned an invalid directory listing");
        };
        for entry in &mut entries {
            redact_unreadable_descriptors(entry);
            let name = entry["name"].as_str().unwrap_or("");
            let path = child(&target.display, name);

            entry["path"] = json!(path);
        }
        if target.path == "/" && !target.projection {
            let device = (target.display != "/").then_some(target.device.as_str());
            self.context_listing(bearer, client, &target.display, device, &mut entries)
                .await;
        }
        if target.display == "/" {
            entries.extend([
                directory_entry("_host", "/_host"),
                directory_entry("_hosts", "/_hosts"),
                directory_entry("_users", "/_users"),
                directory_entry("_teams", "/_teams"),
                directory_entry("_shared", "/_shared"),
            ]);
            self.admin_listing(bearer, client, &mut entries).await;
        }
        node["entries"] = json!(entries);
        output(node)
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
        if endpoint != "/" {
            return StatusCode::NOT_FOUND.into_response();
        }
        let mut ids = request.headers().get_all(MCP_SESSION_HEADER).iter();
        let first = ids.next();
        let id = first
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if first.is_some() && id.as_ref().is_none_or(|id| id.is_empty() || id.len() > 256) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if ids.next().is_some()
            || (request.method() != Method::POST && !valid_protocol_header(request.headers()))
        {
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
        if id.is_some() && session.is_none() {
            return StatusCode::NOT_FOUND.into_response();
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
        let mut rpc = if method == Method::POST {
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
        let modern = if method == Method::POST {
            match mcp::modern_relay(request.headers(), &rpc) {
                Ok(v) => v,
                Err(response) => return *response,
            }
        } else {
            false
        };
        if let Some((meter, bearer)) = &billing
            && let Err(status) = meter.reserve(bearer, true, bytes.len()).await
        {
            return status.into_response();
        }
        let new_session = || {
            let home = endpoint
                .strip_prefix("/_hosts/")
                .and_then(|tail| tail.split('/').next())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .or_else(|| self.primary_device(key));
            Session {
                owner: key.to_owned(),
                client: client.clone(),
                endpoint: endpoint.clone(),
                activity: Instant::now(),
                shell: Arc::new(AsyncMutex::new(Shell {
                    root: endpoint.clone(),
                    cwd: endpoint.clone(),
                    home,
                })),
            }
        };
        let session = if modern { Some(new_session()) } else { session };
        if let Some(session) = session {
            if rpc["method"] == "notifications/initialized" && rpc.get("id").is_none() {
                return StatusCode::ACCEPTED.into_response();
            }
            if rpc.get("id").is_none() {
                return StatusCode::ACCEPTED.into_response();
            }
            // Count the admitted external request once, including a later
            // semantic/tool error. A shell batch and its inner publisher calls
            // are one request. The Meter is invoked only after normal live
            // bearer, session, protocol and input reservation checks above.
            if rpc["method"] == "tools/call"
                && matches!(
                    rpc["params"]["name"].as_str(),
                    Some("shell" | "receive_file" | "wait_event")
                )
                && let Some((meter, bearer)) = &billing
                && let Err(status) = meter.record_tool_call(bearer).await
            {
                return status.into_response();
            }
            let mut pending = None;
            if rpc["method"] == "tools/call"
                && matches!(
                    rpc["params"]["name"].as_str(),
                    Some("shell" | "receive_file" | "wait_event")
                )
            {
                let (input, _) = super::agents::Input::extract(&mut rpc, id.as_deref());
                let shell = session.shell.lock().await;
                match self.mailboxes.begin(key, input, shell.root != "/") {
                    super::agents::Dispatch::Forward(batch) => pending = batch,
                    super::agents::Dispatch::Reply(result) => {
                        drop(shell);
                        return public_response(rpc_result(&rpc, result, None), billing).await;
                    }
                }
            }
            let result = match rpc["method"].as_str() {
                Some("server/discover") if modern => {
                    let mut result = mcp::discover();
                    result["instructions"] = json!(cloud::INSTRUCTIONS);
                    result
                }
                Some("ping") => json!({}),
                Some("tools/list") => {
                    shell_tools(endpoint == "/" && session.shell.lock().await.root == "/")
                }
                Some("tools/call") if rpc["params"]["name"] == "receive_file" => {
                    let shell = session.shell.lock().await;
                    if endpoint != "/" || shell.root != "/" {
                        tool_error(
                            "receive_file requires the authenticated account root MCP endpoint",
                        )
                    } else if let Some(audience) =
                        request.extensions().get::<super::transfer::Audience>()
                    {
                        self.receive_file(
                            key,
                            bearer,
                            &audience.0,
                            rpc["params"]["arguments"].clone(),
                        )
                        .await
                    } else {
                        tool_error("Transfer authentication context unavailable")
                    }
                }
                Some("tools/call") if rpc["params"]["name"] == "wait_event" => 'wait_call: {
                    let wait_req =
                        match crate::wait_event::Request::parse(&rpc["params"]["arguments"]) {
                            Ok(req) => req,
                            Err(error) => break 'wait_call tool_error(&error),
                        };
                    let check = pending.as_ref().and_then(|batch| batch.check.as_ref());
                    crate::wait_event::run(wait_req, |cmd| {
                        let cmd = cmd.to_owned();
                        let session = session.clone();
                        let client = client.clone();
                        async move {
                            let (_current, mut shell) = match guarded_shell(&session, &session).await
                            {
                                Ok(guards) => guards,
                                Err(error) => return Ok(error),
                            };
                            match self
                                .access_program(key, bearer, &client, &mut shell, &cmd, check)
                                .await
                            {
                                Ok(value) | Err(value) => Ok(value),
                            }
                        }
                    })
                    .await
                }
                Some("tools/call") if rpc["params"]["name"] == "shell" => 'shell_call: {
                    let command = match super::transfer::shell_command(&rpc["params"]["arguments"])
                    {
                        Ok(command) => command,
                        Err(error) => break 'shell_call error,
                    };
                    let command = command.as_str();
                    let mut active = session.clone();
                    let (verb, tail) = split(command.trim_start());
                    if crate::shell_program::is_batch_command(command)
                        && (verb == "resume" || endpoint != "/")
                    {
                        break 'shell_call tool_error(
                            "batch requires the authenticated root shell; resumed sessions are unsupported",
                        );
                    }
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
                            break 'shell_call tool_error(
                                "Directory context unavailable or expired; navigate again",
                            );
                        };
                        active = saved;
                        command
                    } else {
                        command
                    };
                    let (_current, mut shell) = match guarded_shell(&session, &active).await {
                        Ok(guards) => guards,
                        Err(error) => break 'shell_call error,
                    };
                    let result = if let Some(network_input) = super::network::command(command) {
                        if verb == "resume" || endpoint != "/" || shell.root != "/" {
                            Err(tool_error(
                                "net requires a direct command in the authenticated root shell",
                            ))
                        } else if let Some(audience) =
                            request.extensions().get::<super::transfer::Audience>()
                        {
                            Ok(self
                                .network_command(key, bearer, &audience.0, &client, network_input)
                                .await)
                        } else {
                            Err(tool_error("Network authorization context unavailable"))
                        }
                    } else if let Some((transfer_verb, input)) = super::transfer::command(command) {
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
                        self.access_program(
                            key,
                            bearer,
                            &client,
                            &mut shell,
                            command,
                            pending.as_ref().and_then(|p| p.check.as_ref()),
                        )
                        .await
                    };
                    drop(shell);
                    let mut result = match result {
                        Ok(value) => value,
                        Err(value) => value,
                    };
                    if result["isError"] != true
                        && result["structuredContent"]["cwd"].is_string()
                        && matches!(split(command.trim_start()).0, "cd" | "chroot")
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
            // Bill the response actually sent to this terminal, after access checks
            // and context creation. Internal device calls remain structured.
            let mut result = result;
            if let Some(format) = mcp::terminal::Format::requested(&rpc) {
                format.apply(&mut result);
            }
            if let Some(batch) = pending {
                batch.deliver(&self.mailboxes, key, &mut result);
            }
            return public_response(rpc_result(&rpc, result, None), billing).await;
        }
        if method == Method::POST && rpc["method"] == "initialize" && id.is_none() {
            if rpc.get("id").is_none() {
                return StatusCode::BAD_REQUEST.into_response();
            }
            {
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
                let Some(requested) = rpc["params"]["protocolVersion"].as_str() else {
                    return rpc_failure(&rpc, "protocolVersion is required");
                };
                let version = protocol_version(requested);
                sessions.insert(id.clone(), new_session());
                return rpc_result(
                    &rpc,
                    json!({"protocolVersion":version,"instructions":cloud::INSTRUCTIONS,"capabilities":{"tools":{}},"serverInfo":mcp::server_info(version == "2025-11-25")}),
                    Some(id),
                );
            }
        }
        if method != Method::POST {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "POST, DELETE")],
            )
                .into_response();
        }
        rpc_failure(
            &rpc,
            "initialize the filesystem shell first; raw MCP forwarding is disabled",
        )
    }

    async fn access_program(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        command: &str,
        check: Option<&super::agents::HostCheck>,
    ) -> Result<Value, Value> {
        let Some(mut program) =
            crate::shell_program::Program::parse(command).map_err(tool_error)?
        else {
            return self
                .access_command(key, bearer, client, shell, command, check)
                .await;
        };
        if program.is_batch() && shell.root != "/" {
            return Err(tool_error("batch requires the authenticated root shell"));
        }
        let mut scoped = shell.clone();
        while let Some(cmd) = program.next_command().map_err(tool_error)? {
            let operation =
                Box::pin(self.access_command(key, bearer, client, &mut scoped, &cmd, check));
            let result = match program.await_stage(operation).await {
                Ok(result) => result.unwrap_or_else(|err| err),
                Err(_) => crate::shell_program::Program::stage_timeout(),
            };
            program.record(&cmd, result).map_err(tool_error)?;
        }
        Ok(program.finish())
    }

    async fn access_command(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        command: &str,
        check: Option<&super::agents::HostCheck>,
    ) -> Result<Value, Value> {
        let (verb, arg) = split(command.trim());
        if verb == "help" && arg.is_empty() {
            return Ok(
                json!({"content":[{"type":"text","text":format!("{HELP}\n{}\n{}", collaboration::HELP,crate::shell_program::HELP)}]}),
            );
        }
        if verb == "layout" {
            if shell.root != "/" {
                return Err(tool_error(
                    "layout discovery requires the authenticated account root",
                ));
            }
            // Public system resources require a separate typed projector.
            // Never advertise the unverified combination of both flags.
            let enabled = self.meter.as_ref().is_some_and(|meter| {
                meter.filesystem_layout_read_v1() && !meter.system_resources_v1()
            });
            let file_read_enabled = enabled
                && self
                    .meter
                    .as_ref()
                    .is_some_and(|meter| meter.filesystem_layout_file_read_v1());
            if arg.starts_with("read ") {
                if !enabled {
                    return Err(tool_error("read-only virtual layout is not enabled"));
                }
                let read = crate::virtual_layout::read_contract::parse(command.trim())
                    .map_err(tool_error)?;
                if read.is_content() && !file_read_enabled {
                    return Err(tool_error("virtual layout file reads are not enabled"));
                }
                // The wrapper accepts only explicit ls/stat targets and calls
                // the same canonical authorized dispatcher. Never mutate the
                // original session location or forward an unknown layout path.
                if let Some(root) = read.synthetic_root() {
                    if !file_read_enabled {
                        return Err(tool_error("read-only layout mount root is not enabled"));
                    }
                    return Ok(output(root));
                }
                if let Some(owner) = read.personal_home_owner() {
                    let identity = self
                        .access_query(bearer, json!({"op":"resolve","owner":owner}), client)
                        .await
                        .map_err(|status| match status {
                            StatusCode::NOT_FOUND => {
                                system_file_error("Personal directory not found", 2)
                            }
                            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => {
                                system_file_error("Personal directory permission denied", 13)
                            }
                            _ => system_file_error("Personal directory service unavailable", 5),
                        })?;
                    if identity["owner_key"].as_str() != Some(key) {
                        return Ok(denied(
                            json!({"allowed":false,"errno":13,"reason":"Personal directory permission denied; request an explicit grant"}),
                        ));
                    }
                    return Ok(output(
                        read.empty_personal_home()
                            .ok_or_else(|| tool_error("Personal directory unavailable"))?,
                    ));
                }
                let canonical = read.canonical_command().map_err(tool_error)?;
                let mut scoped = shell.clone();
                let operation = Box::pin(self.access_command(
                    key,
                    bearer,
                    client,
                    &mut scoped,
                    &canonical,
                    check,
                ));
                let result = if read.is_content() {
                    // No detached retries; timeout drops the delegated future
                    // rather than impersonating a completed byte range.
                    crate::virtual_layout::read_contract::bounded_operation(
                        operation,
                        Duration::from_secs(30),
                    )
                    .await
                    .map_err(tool_error)??
                } else {
                    operation.await?
                };
                if result["isError"] == true {
                    return Ok(result);
                }
                let projected = crate::virtual_layout::read_contract::project(
                    &read,
                    result["structuredContent"].clone(),
                )
                .map_err(tool_error)?;
                if read.is_content() {
                    return Ok(json!({
                        "content":[{"type":"text","text":projected["base64"]}],
                        "structuredContent":projected
                    }));
                }
                return Ok(output(projected));
            }
            let contract = super::layout::check(arg).map_err(tool_error)?;
            let mut value = serde_json::to_value(contract)
                .map_err(|_| tool_error("layout capability is unavailable"))?;
            if enabled {
                value["read_only_projection"] = json!({
                    "schema":2,"envelope":"layout read","views":["fhs"],
                    "operations": if file_read_enabled { vec!["ls","stat","read"] } else { vec!["ls","stat"] },
                    "mount_read_only":file_read_enabled,
                });
            }
            return Ok(output(value));
        }
        if matches!(
            verb,
            "request" | "invite" | "probe" | "inbox" | "cancel" | "team"
        ) {
            return self
                .collaboration_command(key, bearer, client, shell, verb, arg)
                .await;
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
            if verb == "access"
                && (action["kind"] == "release"
                    || (action["kind"] == "revoke"
                        && action["user"]
                            .as_str()
                            .is_some_and(|name| name.starts_with('@'))))
            {
                return self
                    .collaboration_command(key, bearer, client, shell, verb, arg)
                    .await;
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
            if action["kind"] == "grant"
                && (action.get("visibility").is_some()
                    || action["user"].as_str().is_some_and(|u| u.contains('@')))
            {
                if key != target.key
                    || target.projection
                    || bearer.to_str().is_ok_and(|b| b.contains("wag-oauth1."))
                {
                    return Err(tool_error("Only your own native files can be shared"));
                }
                let permissions = action["permissions"].as_str();
                if matches!(permissions, Some("rw-" | "--x")) {
                    if action.get("visibility").is_some()
                        || !action["user"].as_str().is_some_and(|u| u.contains('@'))
                    {
                        return Err(tool_error("Active shares require a named relay user"));
                    }
                    let execute = permissions == Some("--x");
                    if execute {
                        self.access_check(bearer, client, &target, "exec").await?;
                    } else {
                        self.access_check(bearer, client, &target, "read").await?;
                        self.access_check(bearer, client, &target, "write").await?;
                        let mut parent = target.clone();
                        parent.path = target
                            .path
                            .rsplit_once('/')
                            .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p })
                            .to_owned();
                        self.access_check(bearer, client, &parent, "create").await?;
                    }
                    let node = self.active_export(key, &target.device, &target.path, execute)
                        .await.map_err(|_| tool_error("Select one writable native file or one directly mounted fixed binary"))?;
                    if execute {
                        if action
                            .get("sha256")
                            .is_some_and(|sha| *sha != node["sha256"])
                        {
                            return Err(tool_error("Executable fingerprint changed"));
                        }
                        action["sha256"] = node["sha256"].clone();
                    }
                    action["directory"] = json!(false);
                } else {
                    self.access_check(bearer, client, &target, "read").await?;
                    let directory=self.export_directory(key,&target.device,&target.path).await.map_err(|_|tool_error("Select an online native directory or non-executable file on an updated publisher"))?;
                    action["directory"] = json!(directory);
                }
            }
            let snapshot = action["snapshot"] == true;
            if snapshot
                && (action["directory"] != false
                    || !matches!(action["permissions"].as_str(), None | Some("r--")))
            {
                return Err(tool_error("Offline snapshots require one read-only file"));
            }
            let result=self.access_query(bearer,json!({"op":"action","owner":target.owner,"device":target.device,"path":target.path,"action":action}),client).await.map_err(|status|tool_error(if status==StatusCode::FORBIDDEN{"Permission denied"}else if snapshot {"Snapshot request failed. Check the file, recipient and relay storage configuration."}else{"Action request failed"}))?;
            return Ok(output(result));
        }
        if verb == "pwd" && arg.is_empty() {
            return Ok(output(location(shell)));
        }
        if !matches!(
            verb,
            "stat"
                | "mkdir"
                | "ls"
                | "read"
                | "write"
                | "edit"
                | "create"
                | "append"
                | "cd"
                | "chroot"
                | "exec"
        ) {
            return Err(tool_error("unknown command; run help"));
        }
        let (raw, mut json_args) = if verb == "exec" {
            let (path, args) = execution_arguments(arg).map_err(tool_error)?;
            (path, Some(args))
        } else {
            arguments(arg).map_err(tool_error)?
        };
        let path = if verb == "cd" && raw.is_empty() {
            shell.root.clone()
        } else {
            normalized(&shell.root, &shell.cwd, &raw).map_err(tool_error)?
        };
        if path == "/_shared"
            || path.starts_with("/_shared/")
            || path
                .strip_prefix("/_users/")
                .and_then(|v| v.split('/').next())
                .is_some_and(|name| !name.starts_with('@') && name.contains('@'))
        {
            if !matches!(
                verb,
                "read" | "stat" | "ls" | "cd" | "chroot" | "write" | "exec"
            ) {
                return Err(tool_error("Operation not supported on a relay share"));
            }
            let mut op = json_args.unwrap_or_else(|| json!({}));
            if verb == "exec" && op != json!({}) {
                return Err(tool_error(
                    "Shared commands do not accept arguments or stdin",
                ));
            }
            if verb == "write"
                && (op.get("text").is_some() == op.get("base64").is_some()
                    || op.as_object().is_none_or(|o| {
                        o.keys()
                            .any(|k| !matches!(k.as_str(), "path" | "text" | "base64"))
                    }))
            {
                return Err(tool_error(
                    "Shared writes require one file and either text or base64",
                ));
            }
            let enter = matches!(verb, "cd" | "chroot");
            op["op"] = json!(if enter { "stat" } else { verb });
            op["path"] = json!(path);
            let response = self
                .access_query(bearer, json!({"op":"federate","action":op}), client)
                .await
                .map_err(|_| tool_error("Remote share unavailable or access denied"))?;
            if !enter {
                return Ok(response);
            }
            if response["structuredContent"]["kind"] != "directory"
                || response["structuredContent"]["path"] != path
            {
                return Err(tool_error("Directory unavailable"));
            }
            if verb == "chroot" {
                shell.root = path.clone();
            }
            shell.cwd = path;
            return Ok(output(location(shell)));
        }
        if system_virtual_path(&path) && self.negotiated_system_resources(bearer, client).await {
            return self
                .system_command(bearer, client, shell, verb, &path, json_args)
                .await;
        }
        if cloud::virtual_path(&path) {
            return self
                .context_command(
                    key,
                    bearer,
                    client,
                    shell,
                    (verb, &path, json_args.as_ref()),
                )
                .await;
        }
        if collaboration::virtual_path(&path) {
            return self
                .collaboration_fs(bearer, client, shell, verb, &path, json_args)
                .await;
        }
        if verb == "mkdir" {
            return Err(tool_error("mkdir requires a team folder"));
        }
        let virtual_directory = matches!(path.as_str(), "/_hosts" | "/_users")
            || (path == "/" && self.primary_device(key).is_none());
        if virtual_directory && verb == "stat" {
            return Ok(output(
                json!({"path":path,"kind":"directory","mode":"0555"}),
            ));
        }
        if verb == "ls" && path == "/" && self.primary_device(key).is_none() {
            let mut entries = vec![
                directory_entry("_host", "/_host"),
                directory_entry("_hosts", "/_hosts"),
                directory_entry("_users", "/_users"),
                directory_entry("_teams", "/_teams"),
                directory_entry("_shared", "/_shared"),
            ];
            self.context_listing(bearer, client, "/", None, &mut entries)
                .await;
            self.admin_listing(bearer, client, &mut entries).await;
            return Ok(output(
                json!({"path":path,"kind":"directory","mode":"0555","entries":entries}),
            ));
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
            return Ok(output(
                json!({"path":path,"kind":"directory","mode":"0555","entries":entries}),
            ));
        }
        if verb == "ls" && path == "/_users" {
            let op = if self.negotiated_system_resources(bearer, client).await {
                "users_v1"
            } else {
                "users"
            };
            let mut result = self
                .access_query(bearer, json!({"op":op}), client)
                .await
                .map_err(|_| tool_error("User directory unavailable"))?;
            if let Some(entries) = result["entries"].as_array_mut()
                && self
                    .context_data(bearer, client, "/_users/me")
                    .await
                    .is_ok()
            {
                entries.insert(0, directory_entry("me", "/_users/me"));
            }
            result["kind"] = json!("directory");
            result["mode"] = json!("0555");
            return Ok(output(result));
        }
        if virtual_directory && matches!(verb, "cd" | "chroot") {
            if verb == "chroot" {
                shell.root = path.clone();
            }
            shell.cwd = path;
            return Ok(output(location(shell)));
        }
        if virtual_directory {
            return Err(tool_error("operation requires a file"));
        }
        let target = self
            .access_target(key, bearer, client, &path, shell.home.as_deref())
            .await?;
        // Match after alias and cwd resolution. Shared accounts may reuse a device name.
        if target.key == key
            && let Some(check) = check
        {
            check.observe(&target.device);
        }
        if verb == "ls" {
            return Ok(self.access_listing(bearer, client, &target).await);
        }
        if verb == "stat" {
            return self.access_stat(bearer, client, &target).await.map(output);
        }
        if matches!(verb, "create" | "write" | "edit") {
            let mut parent = target.clone();
            parent.path = target
                .path
                .rsplit_once('/')
                .map(|(path, _)| if path.is_empty() { "/" } else { path })
                .unwrap_or("/")
                .to_owned();
            parent.display = path
                .rsplit_once('/')
                .map(|(path, _)| if path.is_empty() { "/" } else { path })
                .unwrap_or("/")
                .to_owned();
            // Atomic replacement and entry creation both mutate the parent.
            self.access_check(bearer, client, &parent, "create").await?;
            if verb == "create" {
                let parent_node = self.publisher_stat(&parent).await?;
                if parent_node["kind"] != "directory"
                    || node_mode(&parent_node).is_none_or(|mode| mode & 0o300 != 0o300)
                {
                    return Err(tool_error(
                        "parent directory requires write and search permission",
                    ));
                }
            }
        }
        if verb != "create" {
            let permission = match verb {
                "read" => "read",
                "write" | "edit" | "append" => "write",
                "exec" => "exec",
                _ => "traverse",
            };
            self.access_check(bearer, client, &target, permission)
                .await?;
            let node = self.publisher_stat(&target).await?;
            let mode = node_mode(&node).ok_or_else(|| tool_error("invalid filesystem metadata"))?;
            if matches!(verb, "cd" | "chroot") {
                if node["kind"] != "directory" || mode & 0o100 == 0 {
                    return Err(tool_error("directory search permission required"));
                }
                if verb == "chroot" {
                    shell.root = path.clone();
                }
                if target.key == key {
                    shell.home = Some(target.device.clone());
                }
                shell.cwd = path;
                return Ok(output(location(shell)));
            }
            if node["kind"] != "file" {
                return Err(tool_error("operation requires a file"));
            }
            let required = match verb {
                "read" => 0o400,
                "exec" => 0o100,
                _ => 0o200,
            };
            if mode & required == 0 {
                return Err(tool_error("file permission denied"));
            }
        }
        if verb == "exec" {
            let args = json_args.take().unwrap_or_else(|| json!({}));
            let cwd = if cloud::virtual_path(&shell.cwd)
                || collaboration::virtual_path(&shell.cwd)
                || shell.cwd == "/_shared"
                || shell.cwd.starts_with("/_shared/")
                || shell
                    .cwd
                    .strip_prefix("/_users/")
                    .and_then(|r| r.split('/').next())
                    .is_some_and(|n| n.contains('@'))
                || matches!(shell.cwd.as_str(), "/_hosts" | "/_users")
                || (shell.cwd == "/" && self.primary_device(key).is_none())
            {
                None
            } else {
                let cwd = self
                    .access_target(key, bearer, client, &shell.cwd, shell.home.as_deref())
                    .await?;
                if cwd.key == target.key && cwd.device == target.device {
                    self.access_check(bearer, client, &cwd, "traverse").await?;
                    let node = self.publisher_stat(&cwd).await?;
                    if node["kind"] != "directory"
                        || node_mode(&node).is_none_or(|mode| mode & 0o100 == 0)
                    {
                        return Err(tool_error("working directory requires search permission"));
                    }
                    Some(cwd.path)
                } else {
                    None
                }
            };
            let peer = self.access_peer(&target).await?;
            let command = format!("exec {}", json!({"path":target.path,"args":args}));
            return send_shell_in(
                &peer,
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                    "params":{"name":"shell","arguments":{"command":command}}}),
                cwd.as_deref(),
            )
            .await
            .map_err(tool_error);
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
    let cwd = if shell.root == "/" {
        shell.cwd.as_str()
    } else {
        shell
            .cwd
            .strip_prefix(&shell.root)
            .filter(|tail| tail.starts_with('/'))
            .unwrap_or("/")
    };
    json!({"root":shell.root,"cwd":cwd})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn batch_rejects_metered_projection_root_before_access_service() {
        let relay = Relay {
            credentials: super::super::Credentials::OAuth(ring::hmac::Key::new(
                ring::hmac::HMAC_SHA256,
                b"batch-access-test",
            )),
            meter: None,
            native_owner_terminal: false,
            public_url: "https://fixture.invalid".into(),
            accounts: Default::default(),
            publishers_changed: Default::default(),
            root_sessions: Default::default(),
            root_scopes: Default::default(),
            empty_meta: crate::proxy::Proxy::empty_meta(),
            access_sessions: Default::default(),
            mailboxes: Default::default(),
            transfers: crate::tunnel::server::transfer::Transfers::default(),
            networks: crate::tunnel::server::network::Networks::default(),
        };
        for (owner, root) in [
            ("alice", "/_users/bob/~device/docs"),
            ("bob", "/_users/alice/~device/docs"),
        ] {
            let mut shell = Shell {
                root: root.to_owned(),
                cwd: root.to_owned(),
                home: None,
            };
            let denied = relay.access_program(owner, &HeaderValue::from_static("Bearer synthetic"), "fixture-client", &mut shell, r#"batch {"commands":["read /note","create {\"path\":\"/new\",\"text\":\"bad\"}"]}"#, None).await.unwrap_err();
            assert_eq!(denied["isError"], true);
            assert_eq!(
                denied["content"][0]["text"],
                "batch requires the authenticated root shell"
            );
            assert_eq!(shell.root, root);
            assert_eq!(shell.cwd, root);
        }
    }

    #[test]
    fn only_temporary_access_service_failures_are_retryable() {
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
        ] {
            assert!(
                AccessError::service(status, "unavailable").retryable,
                "{status}"
            );
        }
        for status in [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
            StatusCode::NOT_IMPLEMENTED,
        ] {
            assert!(
                !AccessError::service(status, "unavailable").retryable,
                "{status}"
            );
        }
        assert!(!AccessError::from(tool_error("Resource owner changed")).retryable);
    }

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

    #[test]
    fn receive_file_is_advertised_only_at_the_account_root() {
        let root = shell_tools(true);
        let scoped = shell_tools(false);
        assert_eq!(scoped["tools"].as_array().unwrap().len(), 2);
        assert_eq!(scoped["tools"][0]["name"], "shell");
        assert_eq!(scoped["tools"][1]["name"], "wait_event");
        assert_eq!(root["tools"].as_array().unwrap().len(), 3);
        assert_eq!(root["tools"][1]["name"], "receive_file");
        assert_eq!(root["tools"][2]["name"], "wait_event");
        assert_eq!(
            root["tools"][1]["_meta"]["openai/fileParams"],
            json!(["file"])
        );
    }

    #[test]
    fn execution_arguments_bind_a_file_path_and_an_object() {
        assert_eq!(
            execution_arguments("/tools/run {\"value\":1}").unwrap(),
            ("/tools/run".into(), json!({"value":1}))
        );
        assert_eq!(
            execution_arguments("{\"path\":\"/my tools/run\",\"args\":{\"args\":[\"a\"]}}")
                .unwrap(),
            ("/my tools/run".into(), json!({"args":["a"]}))
        );
        for bad in [
            "",
            "/tools/run []",
            "{\"args\":{}}",
            "{\"path\":\"/tool\",\"args\":null}",
        ] {
            assert!(execution_arguments(bad).is_err(), "{bad}");
        }
        assert_eq!(
            normalized("/", "/", "/tools/../safe/run").unwrap(),
            "/safe/run"
        );
    }

    #[test]
    fn filesystem_metadata_rejects_old_kinds_and_non_octal_modes() {
        assert_eq!(
            node_mode(&json!({"kind":"file","mode":"0500"})),
            Some(0o500)
        );
        assert_eq!(
            node_mode(&json!({"kind":"directory","mode":"0755"})),
            Some(0o755)
        );
        for node in [
            json!({"kind":"mcp","mode":"0755"}),
            json!({"kind":"file","mode":"755"}),
            json!({"kind":"file","mode":"4755"}),
            json!({"kind":"file","mode":"r-x"}),
        ] {
            assert!(node_mode(&node).is_none());
        }
    }

    #[test]
    fn projected_resources_cannot_address_internal_publisher_routes() {
        for path in ["/_", "/_/fs", "//_/fs", "/docs/../_/fs"] {
            assert!(public_target_path(path).is_err(), "{path}");
        }
        assert_eq!(public_target_path("/docs/_/fs").unwrap(), "/docs/_/fs");
        assert_eq!(public_target_path("/notes").unwrap(), "/notes");
        assert_eq!(public_target_path("/%5f/fs").unwrap(), "/%5f/fs");
        assert_eq!(
            normalized("/", "/", "/tools/a%2Fb").unwrap(),
            "/tools/a%2Fb"
        );
        assert_eq!(
            normalized("/", "/", "/tools/a%252Fb").unwrap(),
            "/tools/a%252Fb"
        );
        assert_eq!(
            normalized("/docs", "/docs", "/%2e%2e/secret").unwrap(),
            "/docs/%2e%2e/secret"
        );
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
            "/docs/docs/file"
        );
        assert_eq!(
            normalized("/", "/docs", "/_users/alice/~light/file").unwrap(),
            "/_users/alice/~light/file"
        );
        for path in ["/a\\b", "/a\0b"] {
            assert!(normalized("/", "/", path).is_err());
        }
    }
    #[test]
    fn saved_contexts_cannot_expand_the_current_root_or_escape_it() {
        let shell = |root: &str, cwd: &str| Shell {
            root: root.into(),
            cwd: cwd.into(),
            home: None,
        };
        let current = shell("/docs", "/docs");
        assert!(resumable(&current, &shell("/docs", "/docs/sub")));
        assert!(resumable(&current, &shell("/docs/sub", "/docs/sub/deeper")));
        for saved in [
            shell("/", "/docs"),
            shell("/other", "/other"),
            shell("/docs-more", "/docs-more"),
            shell("/docs", "/outside"),
            shell("/docs", "/docs/../outside"),
            shell("docs", "docs"),
        ] {
            assert!(!resumable(&current, &saved));
        }
        assert_eq!(location(&current), json!({"root":"/docs","cwd":"/"}));
        assert_eq!(
            location(&shell("/docs", "/docs/sub")),
            json!({"root":"/docs","cwd":"/sub"})
        );
    }

    #[test]
    fn unreadable_metadata_does_not_reveal_executable_descriptions() {
        let mut node = json!({
            "kind":"file", "mode":"0111", "path":"/run",
            "description":"protected", "inputSchema":{"type":"object"},
            "outputSchema":{"type":"object"}
        });
        redact_unreadable_descriptors(&mut node);
        for field in ["description", "inputSchema", "outputSchema"] {
            assert!(node.get(field).is_none());
        }
        assert_eq!(node["mode"], "0111");
        let mut readable = json!({"kind":"file","mode":"0444","inputSchema":{}});
        redact_unreadable_descriptors(&mut readable);
        assert!(readable.get("inputSchema").is_some());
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
