use crate::sync::MutexExt;
#[cfg(test)]
use std::collections::HashMap;
use std::{sync::Arc, time::Instant};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use ring::digest;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::hosts::{output, send_shell, send_shell_in, tool_error};
mod path;
mod protocol;
mod session;
use super::{DEFAULT_PUBLISHER, MCP_SESSION_HEADER, Meter, Publisher, Relay, public_response};
use crate::proxy::mcp::{self, protocol_version, request_id, valid_protocol_header};
use crate::shell_program::execution_arguments;
use path::{arguments, child, normalized, public_target_path, split, system_virtual_path};
pub(super) use protocol::AccessError;
use protocol::{
    denied, directory_entry, node_mode, random_id, redact_unreadable_descriptors, rpc_failure,
    rpc_result, system_file_error,
};
pub(super) use session::AccessSessions;
use session::{
    CONTEXT_IDLE, IDLE, MAX_SESSIONS, Session, Shell, guarded_shell, location, make_session_room,
};
#[cfg(test)]
use session::{OWNER_SESSION_LIMIT, resumable};

#[path = "collaboration.rs"]
mod collaboration;

const LIMIT: usize = 8 * 1024 * 1024;
const HELP: &str = "\
Remote execution (SSH-style):
  ssh [-s SHELL] HOST [--] CMD    Run command on a device (auto-selects bash/sh/pwsh/cmd)
  ssh -L [BIND:]LPORT:RHOST:RPORT [-H SRC] VIA   Forward a TCP port via exit device
  ssh -D [BIND:]LPORT [-H SRC] VIA               Open a SOCKS5 proxy via exit device
  exec PATH [JSON] | exec PATH -- SCRIPT         Execute a mounted binary or interpreter

File transfer (SCP-style):
  scp [-f] SRC DST                Copy between devices (HOST:/mount/file or /_users/...)
  cp [-f] SRC DST                 Alias for scp
  transfer list|status|resume|cancel [ID]        Inspect or control background copies

Files & navigation (POSIX-style):
  ls [-la] [PATH]                 List files or devices (ls /_users, ls /_shared)
  cat PATH | read PATH            Read a file (JSON supports offset/limit/base64)
  stat PATH                       Show file type, mode, and metadata
  mkdir [-p] PATH                 Create a directory inside a writable mount
  mv FROM TO                      Rename or move within a mount
  rm [-rf] PATH                   Delete a file or directory inside a writable mount
  touch PATH                      Create an empty file if it does not exist
  chmod MODE PATH                 Change permissions (e.g. chmod 0750 /docs)
  cd [PATH] | pwd | chroot PATH   Change/show directory or filesystem root
  echo [-n] [TEXT...]             Print literal text (no $ expansion)
  whoami                          Show connected devices and current session location
  resume CONTEXT COMMAND          Continue a saved directory session

Subsystems & topic help:
  net help                        Network exits, port forwarding, and proxied runs
  agent help                      Same-account agent discovery and inbox messaging
  help files                      write/edit/create/append JSON, binary base64, batch
  help ssh                        SSH/SCP addressing, forwarding, and interpreter details
  help share                      Sharing, links, access control, teams, collaboration";

const HELP_SHARE: &str = "\
Sharing, access control, and human-confirmed actions:
  ls /_shared                     Browse shares from trusted relays
  ls /_users                      List public user names
  ls /_users/NAME[/DEVICE]        Browse a user's permitted files or device
  chmod MODE PATH | chmod {\"path\":\"/docs\",\"mode\":\"0750\"}
  share {\"path\":\"/docs\",\"user\":\"alice\",\"permissions\":\"r-x\"}
  share {\"path\":\"/_users/OWNER/DEVICE/files/report.pdf\",\"visibility\":\"unlisted\",\"expires_in\":86400}
    (snapshot=true for offline copy up to 32 MiB; user@relay for federation; rw- or --x)
  access {\"kind\":\"revoke_link\",\"path\":\"...\",\"share_id\":\"ID\"}
  access JSON                     Request a human-confirmed resource operation
  lock {\"path\":\"/docs\"}          Set a password on the returned human page
  user {\"visible\":true}           Request public name visibility
  human {\"kind\":\"choice\",\"question\":\"Choose\",\"choices\":[\"A\",\"B\"]}
  action ID                       Read an action's status
  upload/download JSON            Transfer files over HTTPS
  receive_file JSON               Receive a platform HTTPS file reference";

#[derive(Clone, Copy)]
pub(super) struct TransferTarget<'a> {
    pub(super) owner: Option<&'a str>,
    pub(super) device: &'a str,
    pub(super) path: &'a str,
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
        if verb != "exec"
            && let Some(obj) = args.as_object_mut()
        {
            obj.remove("path");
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
        // Support canonical /_users/<owner>/<device>/<mount> without the legacy ~ prefix
        // (keeping ~<device> and default-device root fallback working during transition).
        let (device, path) = if projection && device.is_none() {
            resolve_projection_device(&path, |name| {
                self.connected_devices(&owner_key)
                    .any(|(connected, _)| connected == name)
            })
            .map_err(tool_error)?
        } else {
            (device, path)
        };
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

    async fn owned_device_target(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        device: &str,
        path: &str,
    ) -> Result<Target, AccessError> {
        let path = public_target_path(path).map_err(tool_error)?;
        let identity = self
            .access_query(bearer, json!({"op":"resolve","owner":null}), client)
            .await
            .map_err(|status| {
                AccessError::service(status, "user unavailable or access service unavailable")
            })?;
        let owner_key = identity["owner_key"]
            .as_str()
            .ok_or_else(|| tool_error("invalid account identity"))?
            .to_owned();
        if owner_key != key {
            return Err(tool_error("account identity mismatch").into());
        }
        if !(device == DEFAULT_PUBLISHER || crate::config::valid_publisher(device)) {
            return Err(tool_error("invalid device name").into());
        }
        Ok(Target {
            owner: None,
            key: owner_key,
            device: device.to_owned(),
            display: path.clone(),
            path,
            projection: false,
        })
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
            .owned_device_target(key, bearer, client, device, "/network")
            .await
            .map_err(|error| error.response)?;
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
        target: TransferTarget<'_>,
        permission: &str,
    ) -> Result<(), Value> {
        self.transfer_access_check_typed(key, bearer, client, target, permission)
            .await
            .map_err(|error| error.response)
    }

    pub(super) async fn transfer_access_check_typed(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        requested: TransferTarget<'_>,
        permission: &str,
    ) -> Result<(), AccessError> {
        if !matches!(permission, "read" | "write" | "create") {
            return Err(tool_error("Invalid transfer permission").into());
        }
        let target = match requested.owner {
            Some(owner) => {
                let display = format!("/_users/{owner}/{}{}", requested.device, requested.path);
                self.access_target_typed(key, bearer, client, &display, None)
                    .await?
            }
            None => {
                self.owned_device_target(key, bearer, client, requested.device, requested.path)
                    .await?
            }
        };
        let owner_matches = match requested.owner {
            Some(owner) => target.owner.as_deref() == Some(owner),
            None => target.owner.is_none(),
        };
        if target.key != key
            || !owner_matches
            || target.device != requested.device
            || target.path != requested.path
        {
            return Err(tool_error("Transfer target changed; request a new transfer").into());
        }
        if permission != "read" {
            let mut parent = target.clone();
            parent.path = requested
                .path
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

    async fn owner_terminal_stat(&self, target: &Target, path: &str) -> Option<Value> {
        if !target.projection
            && self.owner_terminal_enabled()
            && super::owner_terminal::owner_terminal_path(&target.path).is_some()
            && self
                .access_peer(target)
                .await
                .ok()
                .is_some_and(|peer| peer.owner_terminal.get().and_then(Option::as_ref).is_some())
        {
            Some(json!({
                "kind": "file",
                "mode": "0500",
                "name": target.path.trim_start_matches('/'),
                "path": path,
            }))
        } else {
            None
        }
    }

    async fn publisher_stat(&self, target: &Target) -> Result<Value, Value> {
        if let Some(node) = self.owner_terminal_stat(target, &target.path).await {
            return Ok(node);
        }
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
        if let Some(node) = self.owner_terminal_stat(target, &target.display).await {
            return Ok(node);
        }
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
        if target.projection && target.path == "/" && is_user_root_display(&target.display) {
            let mut devices = Vec::new();
            for (device, _) in self.connected_devices(&target.key) {
                let mut other = target.clone();
                other.device = device.clone();
                if self
                    .access_check(bearer, client, &other, "inspect")
                    .await
                    .is_ok()
                {
                    devices.push(directory_entry(&device, &child(&target.display, &device)));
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
        if !target.projection
            && target.path == "/"
            && self.owner_terminal_enabled()
            && self
                .access_peer(target)
                .await
                .ok()
                .is_some_and(|peer| peer.owner_terminal.get().and_then(Option::as_ref).is_some())
        {
            for name in ["powershell", "cmd"] {
                if let Some(existing) = entries
                    .iter_mut()
                    .find(|entry| entry["name"].as_str() == Some(name))
                {
                    existing["mode"] = json!("0500");
                } else {
                    entries.push(json!({
                        "kind": "file",
                        "mode": "0500",
                        "name": name,
                        "path": child(&target.display, name),
                    }));
                }
            }
        }
        if target.display == "/" {
            entries.extend([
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
            .or_else(|| {
                request
                    .extensions()
                    .get::<super::OAuthClient>()
                    .map(|identity| identity.0.clone())
            })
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
            let mut sessions = self.access_sessions.sessions.lock_unpoisoned();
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
                .lock_unpoisoned()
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
                .strip_prefix("/_users/")
                .and_then(|tail| tail.split('/').nth(1))
                .map(|name| name.strip_prefix('~').unwrap_or(name))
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
                && rpc["params"]["name"]
                    .as_str()
                    .is_some_and(|name| self.tools.handles(name))
                && let Some((meter, bearer)) = &billing
                && let Err(status) = meter.record_tool_call(bearer).await
            {
                return status.into_response();
            }
            let mut pending = None;
            if rpc["method"] == "tools/call"
                && rpc["params"]["name"]
                    .as_str()
                    .is_some_and(|name| self.tools.handles(name))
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
                Some("server/discover") if modern => mcp::discover(),
                Some("ping") => json!({}),
                Some("tools/list") => self.tools.list(
                    endpoint == "/" && session.shell.lock().await.root == "/",
                    None,
                ),
                Some("tools/call")
                    if rpc["params"]["name"]
                        .as_str()
                        .and_then(|name| self.tools.resolve_wasm(name))
                        .is_some() =>
                {
                    let target = rpc["params"]["name"]
                        .as_str()
                        .and_then(|name| self.tools.resolve_wasm(name))
                        .expect("wasm target matched in guard");
                    if target.root_only
                        && (endpoint != "/" || session.shell.lock().await.root != "/")
                    {
                        tool_error(&format!(
                            "{} requires the authenticated account root MCP endpoint",
                            target.exposed_name
                        ))
                    } else {
                        let proto = request
                            .headers()
                            .get(mcp::PROTOCOL_HEADER)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or(mcp::MODERN)
                            .to_owned();
                        self.tools
                            .call_wasm(
                                &target,
                                rpc["params"]["arguments"].clone(),
                                id.clone(),
                                proto,
                            )
                            .await
                    }
                }
                Some("tools/call")
                    if rpc["params"]["name"].as_str().is_some_and(|name| {
                        self.tools.resolve(name) == Some(super::tools::ToolId::ReceiveFile)
                    }) =>
                {
                    let shell = session.shell.lock().await;
                    if self.tools.is_root_only(super::tools::ToolId::ReceiveFile)
                        && (endpoint != "/" || shell.root != "/")
                    {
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
                Some("tools/call")
                    if rpc["params"]["name"].as_str().is_some_and(|name| {
                        self.tools.resolve(name) == Some(super::tools::ToolId::WaitEvent)
                    }) =>
                'wait_call: {
                    if self.tools.is_root_only(super::tools::ToolId::WaitEvent)
                        && (endpoint != "/" || session.shell.lock().await.root != "/")
                    {
                        break 'wait_call tool_error(
                            "wait_event requires the authenticated account root MCP endpoint",
                        );
                    }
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
                            let (_current, mut shell) =
                                match guarded_shell(&session, &session).await {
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
                Some("tools/call")
                    if rpc["params"]["name"].as_str().is_some_and(|name| {
                        self.tools.resolve(name) == Some(super::tools::ToolId::Shell)
                    }) =>
                'shell_call: {
                    if self.tools.is_root_only(super::tools::ToolId::Shell)
                        && (endpoint != "/" || session.shell.lock().await.root != "/")
                    {
                        break 'shell_call tool_error(
                            "shell requires the authenticated account root MCP endpoint",
                        );
                    }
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
                            let mut contexts = self.access_sessions.contexts.lock_unpoisoned();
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
                                .network_command(key, bearer, &audience.0, &client, &network_input)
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
                        let mut contexts = self.access_sessions.contexts.lock_unpoisoned();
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
            let id = match random_id("access-") {
                Ok(id) => id,
                Err(status) => return status.into_response(),
            };
            let mut sessions = self.access_sessions.sessions.lock_unpoisoned();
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
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":mcp::server_info(version == "2025-11-25")}),
                Some(id),
            );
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
        if verb == "help" {
            let text = if arg.is_empty() {
                format!("{HELP}\n{}", crate::shell_program::HELP)
            } else if matches!(
                arg.trim().to_ascii_lowercase().as_str(),
                "share" | "shares" | "access" | "team" | "collab" | "collaboration"
            ) {
                format!("{HELP_SHARE}\n{}", collaboration::HELP)
            } else if let Some(detail) = crate::shell_program::help_topic(arg) {
                detail.to_owned()
            } else {
                return Err(tool_error(
                    "unknown help topic; try help, help files, help ssh, or help share",
                ));
            };
            return Ok(json!({"content":[{"type":"text","text":text}]}));
        }
        if crate::shell_program::is_help_flag(arg) {
            let text = if matches!(
                verb,
                "share"
                    | "access"
                    | "lock"
                    | "user"
                    | "human"
                    | "team"
                    | "request"
                    | "invite"
                    | "probe"
                    | "inbox"
                    | "cancel"
            ) {
                format!("{HELP_SHARE}\n{}", collaboration::HELP)
            } else if let Some(detail) = crate::shell_program::help_topic(verb) {
                detail.to_owned()
            } else {
                format!("{HELP}\n{}", crate::shell_program::HELP)
            };
            return Ok(json!({"content":[{"type":"text","text":text}]}));
        }
        if verb == "whoami" && arg.is_empty() {
            let mut devices: Vec<String> =
                self.connected_devices(key).map(|(name, _)| name).collect();
            devices.sort();
            let mut info = location(shell);
            info["devices"] = json!(devices);
            if let Ok(identity) = self
                .access_query(bearer, json!({"op":"resolve","owner":null}), client)
                .await
                && let Some(owner) = identity["owner"].as_str()
            {
                info["user"] = json!(owner);
            }
            return Ok(output(info));
        }
        if verb == "ssh" {
            let action = crate::shell_program::parse_ssh(arg).map_err(tool_error)?;
            match action {
                crate::shell_program::SshAction::Help => {
                    return Ok(
                        json!({"content":[{"type":"text","text":crate::shell_program::HELP_SSH}]}),
                    );
                }
                crate::shell_program::SshAction::Net(_) => {
                    return Err(tool_error(
                        "ssh -L/-D requires a direct command in the root shell",
                    ));
                }
                crate::shell_program::SshAction::Exec {
                    owner,
                    device,
                    raw_path,
                    shell: explicit_shell,
                    script,
                } => {
                    let target = if let Some(raw) = raw_path {
                        let resolved =
                            normalized(&shell.root, &shell.cwd, &raw).map_err(tool_error)?;
                        self.access_target(key, bearer, client, &resolved, shell.home.as_deref())
                            .await?
                    } else {
                        let dev = device.ok_or_else(|| tool_error("ssh requires a target host"))?;
                        let candidates: Vec<String> = match explicit_shell {
                            Some(s) => vec![format!("/{}", s.trim_start_matches('/'))],
                            None => vec![
                                "/bash".to_owned(),
                                "/sh".to_owned(),
                                "/pwsh".to_owned(),
                                "/cmd".to_owned(),
                            ],
                        };
                        let mut chosen = None;
                        let mut last_err = None;
                        for cand in candidates {
                            let candidate_target = match &owner {
                                Some(o) => {
                                    let display = format!("/_users/{o}/{dev}{cand}");
                                    self.access_target(
                                        key,
                                        bearer,
                                        client,
                                        &display,
                                        shell.home.as_deref(),
                                    )
                                    .await
                                }
                                None => self
                                    .owned_device_target(key, bearer, client, &dev, &cand)
                                    .await
                                    .map_err(|e| e.response),
                            };
                            match candidate_target {
                                Ok(t) => {
                                    if self.publisher_stat(&t).await.is_ok() {
                                        chosen = Some(t);
                                        break;
                                    }
                                    last_err = Some(tool_error(&format!(
                                        "shell {cand} not mounted on {dev}"
                                    )));
                                }
                                Err(e) => {
                                    last_err = Some(e);
                                    if owner.is_none() {
                                        break;
                                    }
                                }
                            }
                        }
                        chosen.ok_or_else(|| {
                            last_err.unwrap_or_else(|| {
                                tool_error("no executable shell (bash/sh/pwsh/cmd) mounted on target device; specify -s SHELL or use exec PATH")
                            })
                        })?
                    };
                    if target.key == key
                        && let Some(check) = check
                    {
                        check.observe(&target.device);
                    }
                    self.access_check(bearer, client, &target, "exec").await?;
                    let node = self.publisher_stat(&target).await?;
                    let mode = node_mode(&node)
                        .ok_or_else(|| tool_error("invalid filesystem metadata"))?;
                    if node["kind"] != "file" {
                        return Err(tool_error("ssh target shell must be an executable file"));
                    }
                    if mode & 0o100 == 0 {
                        return Err(tool_error("file permission denied"));
                    }
                    let peer = self.access_peer(&target).await?;
                    let args = json!({"args": ["-c", script]});
                    if !target.projection
                        && target.key == key
                        && self.owner_terminal_enabled()
                        && let Some(terminal) =
                            super::owner_terminal::owner_terminal_path(&target.path)
                        && peer.owner_terminal.get().and_then(Option::as_ref).is_some()
                    {
                        return self
                            .owner_terminal_exec_for_shell(&peer, Some(bearer), terminal, &args)
                            .await;
                    }
                    let cmd = format!("exec {}", json!({"path": target.path, "args": args}));
                    return send_shell_in(
                        &peer,
                        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                            "params":{"name":"shell","arguments":{"command":cmd}}}),
                        None,
                    )
                    .await
                    .map_err(tool_error);
                }
            }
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
            let mut action: Value = if verb == "chmod" {
                crate::shell_program::parse_chmod_args(arg).map_err(tool_error)?
            } else {
                serde_json::from_str(arg)
                    .map_err(|_| tool_error("provide JSON action arguments"))?
            };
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
        let verb = if verb == "cat" { "read" } else { verb };
        if verb == "pwd" && arg.is_empty() {
            return Ok(output(location(shell)));
        }
        if verb == "echo" {
            let text = crate::shell_program::echo_text(arg).map_err(tool_error)?;
            return Ok(json!({
                "content": [{"type": "text", "text": text}],
                "structuredContent": {"text": text}
            }));
        }
        if !matches!(
            verb,
            "stat"
                | "mkdir"
                | "mv"
                | "rm"
                | "touch"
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
        let mut mkdir_parents = false;
        let mut rm_force = false;
        let (raw, mut json_args) = match verb {
            "exec" => {
                let (path, args) = execution_arguments(arg).map_err(tool_error)?;
                (path, Some(args))
            }
            "ls" => {
                let parsed = crate::shell_program::parse_ls_arg(arg).map_err(tool_error)?;
                arguments(&parsed).map_err(tool_error)?
            }
            "mkdir" => {
                let (path, parents) =
                    crate::shell_program::parse_mkdir_arg(arg).map_err(tool_error)?;
                mkdir_parents = parents;
                (path.clone(), Some(json!({"path": path})))
            }
            "mv" => {
                let (from, to) = crate::shell_program::parse_mv_args(arg).map_err(tool_error)?;
                (from.clone(), Some(json!({"path": from, "to": to})))
            }
            "rm" => {
                let (path, recursive, force) =
                    crate::shell_program::parse_rm_args(arg).map_err(tool_error)?;
                rm_force = force;
                (
                    path.clone(),
                    Some(json!({"path": path, "recursive": recursive})),
                )
            }
            _ => arguments(arg).map_err(tool_error)?,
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
        if collaboration::virtual_path(&path) {
            return self
                .collaboration_fs(bearer, client, shell, verb, &path, json_args)
                .await;
        }
        let virtual_directory =
            path == "/_users" || (path == "/" && self.primary_device(key).is_none());
        if virtual_directory && verb == "stat" {
            return Ok(output(
                json!({"path":path,"kind":"directory","mode":"0555"}),
            ));
        }
        if verb == "ls" && path == "/" && self.primary_device(key).is_none() {
            let mut entries = vec![
                directory_entry("_users", "/_users"),
                directory_entry("_teams", "/_teams"),
                directory_entry("_shared", "/_shared"),
            ];
            self.admin_listing(bearer, client, &mut entries).await;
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
        if verb == "mkdir"
            && mkdir_parents
            && let Ok(existing) = self.publisher_stat(&target).await
        {
            if existing["kind"] == "directory" {
                return Ok(output(json!({"path": path, "status": "exists"})));
            }
            return Err(tool_error("path already exists and is not a directory"));
        }
        if verb == "rm" && rm_force && self.publisher_stat(&target).await.is_err() {
            return Ok(output(json!({"path": path, "status": "deleted"})));
        }
        if matches!(
            verb,
            "create" | "write" | "edit" | "mkdir" | "mv" | "rm" | "touch"
        ) {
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
            // Atomic replacement, entry creation, rename, delete, and mkdir all mutate the parent.
            self.access_check(bearer, client, &parent, "create").await?;
            if matches!(verb, "create" | "mkdir" | "mv" | "rm" | "touch") {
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
        let mut rename_display = None;
        if verb == "mv" {
            let to_raw = json_args
                .as_ref()
                .and_then(|obj| obj["to"].as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| tool_error("mv requires JSON {\"path\":\"...\",\"to\":\"...\"}"))?;
            let to_display = normalized(&shell.root, &shell.cwd, to_raw).map_err(tool_error)?;
            let to_target = self
                .access_target(key, bearer, client, &to_display, shell.home.as_deref())
                .await?;
            if to_target.key != target.key || to_target.device != target.device {
                return Err(tool_error(
                    "mv requires source and destination on the same device",
                ));
            }
            let mut to_parent = to_target.clone();
            to_parent.path = to_target
                .path
                .rsplit_once('/')
                .map(|(p, _)| if p.is_empty() { "/" } else { p })
                .unwrap_or("/")
                .to_owned();
            to_parent.display = to_display
                .rsplit_once('/')
                .map(|(p, _)| if p.is_empty() { "/" } else { p })
                .unwrap_or("/")
                .to_owned();
            self.access_check(bearer, client, &to_parent, "create")
                .await?;
            let to_parent_node = self.publisher_stat(&to_parent).await?;
            if to_parent_node["kind"] != "directory"
                || node_mode(&to_parent_node).is_none_or(|mode| mode & 0o300 != 0o300)
            {
                return Err(tool_error(
                    "destination parent directory requires write and search permission",
                ));
            }
            if let Some(obj) = json_args.as_mut().and_then(Value::as_object_mut) {
                obj.insert("to".into(), json!(to_target.path));
            }
            rename_display = Some(to_display);
        }
        if !matches!(verb, "create" | "mkdir" | "touch") {
            let permission = match verb {
                "read" => "read",
                "write" | "edit" | "append" | "mv" | "rm" => "write",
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
            if matches!(verb, "mv" | "rm") {
                if !matches!(node["kind"].as_str(), Some("file" | "directory")) {
                    return Err(tool_error("operation requires a file or directory"));
                }
            } else {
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
        }
        if verb == "exec" {
            let args = json_args.take().unwrap_or_else(|| json!({}));
            let cwd = if collaboration::virtual_path(&shell.cwd)
                || shell.cwd == "/_shared"
                || shell.cwd.starts_with("/_shared/")
                || shell
                    .cwd
                    .strip_prefix("/_users/")
                    .and_then(|r| r.split('/').next())
                    .is_some_and(|n| n.contains('@'))
                || shell.cwd == "/_users"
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
            if !target.projection
                && target.key == key
                && self.owner_terminal_enabled()
                && let Some(terminal) = super::owner_terminal::owner_terminal_path(&target.path)
                && peer.owner_terminal.get().and_then(Option::as_ref).is_some()
            {
                return self
                    .owner_terminal_exec_for_shell(&peer, Some(bearer), terminal, &args)
                    .await;
            }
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
            if let Some(to_display) = rename_display {
                data["to"] = json!(to_display);
            }
            if verb != "read" {
                result = output(data.take());
            }
        }
        Ok(result)
    }
}

fn is_user_root_display(display: &str) -> bool {
    display
        .strip_prefix("/_users/")
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

fn resolve_projection_device(
    path: &str,
    mut is_online: impl FnMut(&str) -> bool,
) -> Result<(Option<String>, String), &'static str> {
    let trimmed = path.trim_start_matches('/');
    let (first, rest) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    if !first.is_empty() && crate::config::valid_publisher(first) && is_online(first) {
        let next_path = public_target_path(&format!("/{rest}"))?;
        Ok((Some(first.to_owned()), next_path))
    } else {
        Ok((None, path.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn batch_rejects_metered_projection_root_before_access_service() {
        let relay = Relay::test_relay("https://fixture.invalid", b"batch-access-test");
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
        let mut waiting = std::pin::pin!(shell.lock_owned());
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
        let root = crate::tunnel::server::tools::ToolRegistry::default().list(true, None);
        let scoped = crate::tunnel::server::tools::ToolRegistry::default().list(false, None);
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

    #[test]
    fn user_root_display_matches_only_owner_directory() {
        assert!(is_user_root_display("/_users/alice"));
        assert!(!is_user_root_display("/_users"));
        assert!(!is_user_root_display("/_users/"));
        assert!(!is_user_root_display("/_users/alice/phk110"));
        assert!(!is_user_root_display("/_users/alice/phk110/docs"));
        assert!(!is_user_root_display("/_users/alice/~phk110"));
        assert!(!is_user_root_display("/_users/alice/phk110"));
    }

    #[test]
    fn projection_device_resolves_canonical_owner_device_mount_paths() {
        let online = ["phk110", "light"];
        assert_eq!(
            resolve_projection_device("/phk110/android-mcp/status", |name| online.contains(&name))
                .unwrap(),
            (Some("phk110".to_owned()), "/android-mcp/status".to_owned())
        );
        assert_eq!(
            resolve_projection_device("/phk110", |name| online.contains(&name)).unwrap(),
            (Some("phk110".to_owned()), "/".to_owned())
        );
        // Non-device mount path falls back to implicit default device.
        assert_eq!(
            resolve_projection_device("/docs/readme.md", |name| online.contains(&name)).unwrap(),
            (None, "/docs/readme.md".to_owned())
        );
        // Invalid or reserved names are never treated as device prefixes.
        assert_eq!(
            resolve_projection_device("/_private/file", |name| online.contains(&name)).unwrap(),
            (None, "/_private/file".to_owned())
        );
    }
}
