//! Device-qualified shell commands share the existing account's root MCP grant.

use axum::body::{Bytes, to_bytes};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

use super::{
    ASSIGN_TIMEOUT, DEFAULT_PUBLISHER, MCP_SESSION_HEADER, Meter, PUBLISHERS_DIR, Publisher,
    ROOT_SESSION_IDLE, Relay, public_response, send_to_publisher, valid_publisher,
};
use crate::proxy::{
    INTERNAL_META_ENDPOINT, MOUNT_CATALOG_MEDIA_TYPE,
    mcp::{PROTOCOL_HEADER, PROTOCOLS, reply, request_id, valid_protocol_header},
    split_direct_call,
};
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout},
};

const SHELL_LIMIT: usize = 1024 * 1024;
const RESULT_LIMIT: usize = 8 * 1024 * 1024;
const ROOT_KEEPALIVE_RESPONSE_LIMIT: usize = 4096;
const ACTIVE_SESSION_RENEWAL: Duration = Duration::from_secs(60);

pub(super) enum ShellDispatch {
    Forward(Option<Decoration>),
    Respond(Response),
}

pub(super) enum Decoration {
    RootListing,
    Tools,
    Help,
    Context,
}

impl Decoration {
    pub(super) async fn apply(self, response: Response, device: Option<&str>) -> Response {
        if !response.status().is_success() {
            return response;
        }
        let (mut parts, body) = response.into_parts();
        let Ok(bytes) = to_bytes(body, RESULT_LIMIT).await else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let body = if let Ok(mut rpc) = serde_json::from_slice::<Value>(&bytes) {
            match self {
                Self::Tools => {
                    if let Some(tools) = rpc["result"]["tools"].as_array_mut()
                        && !tools.iter().any(|tool| tool["name"] == "receive_file")
                    {
                        tools.push(super::transfer::receive_descriptor());
                    }
                }
                Self::RootListing if rpc["result"]["structuredContent"]["path"] == "/" => {
                    let data = &mut rpc["result"]["structuredContent"];
                    if let Some(entries) = data["entries"].as_array_mut() {
                        entries.push(device_entry(PUBLISHERS_DIR, "_hosts"));
                        rpc["result"] = output(data.take());
                    }
                }
                Self::Help => {
                    if let Some(text) = rpc["result"]["content"][0]["text"].as_str() {
                        rpc["result"]["content"][0]["text"] = json!(format!(
                            "{text}\nls /_hosts                   List connected devices\nls /_hosts/DEVICE            List a device's mounts\nexec /_hosts/DEVICE/MOUNT    Select a device's mounted MCP; use the returned context with resume\ncall /_hosts/DEVICE/MOUNT TOOL [JSON object]  Call a device's mounted MCP directly\ntransfer SOURCE DESTINATION   Copy a file between your devices (JSON supports spaces/overwrite)\ntransfer status/resume/cancel ID; transfer list   Inspect and control background copies\nreceive_file JSON            Receive a platform HTTPS file reference into a device mount"
                        ));
                    }
                }
                Self::Context => {
                    if let Some(device) = device {
                        qualify_context(&mut rpc["result"], device);
                    }
                }
                Self::RootListing => {}
            }
            parts.headers.remove(header::CONTENT_LENGTH);
            Body::from(rpc.to_string())
        } else {
            Body::from(bytes)
        };
        Response::from_parts(parts, body)
    }
}

impl Relay {
    pub(super) async fn host_shell(
        self: &Arc<Self>,
        key: &str,
        request: &mut Request,
        bound: bool,
        billing: &Option<(&Meter, HeaderValue)>,
    ) -> ShellDispatch {
        let existing_catalog = self.empty_meta.has_meta_session(key, request.headers());
        if (!bound && !existing_catalog)
            || request.headers().get_all(MCP_SESSION_HEADER).iter().count() != 1
        {
            return ShellDispatch::Forward(None);
        }
        let bytes = match peek_shell_body(request).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return ShellDispatch::Forward(None),
            Err(status) => return ShellDispatch::Respond(status.into_response()),
        };
        let Ok(mut rpc) = serde_json::from_slice::<Value>(&bytes) else {
            return ShellDispatch::Forward(None);
        };
        if !valid_protocol_header(request.headers())
            || !request_id(&rpc).is_ok_and(|id| id.is_some())
        {
            return ShellDispatch::Forward(None);
        }
        if rpc["method"] == "tools/list" {
            return ShellDispatch::Forward(Some(Decoration::Tools));
        }
        if rpc["method"] == "tools/call" && rpc["params"]["name"] == "receive_file" {
            let result = if let (Some(audience), Some(bearer)) = (
                request
                    .extensions()
                    .get::<super::transfer::Audience>()
                    .map(|value| value.0.clone()),
                request.headers().get(header::AUTHORIZATION).cloned(),
            ) {
                self.receive_file(key, &bearer, &audience, rpc["params"]["arguments"].clone())
                    .await
            } else {
                tool_error("File receive authentication context unavailable")
            };
            let response = reply(
                Ok(Some(
                    json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}),
                )),
                None,
            );
            return ShellDispatch::Respond(public_response(response, billing.clone()).await);
        }
        if rpc["method"] != "tools/call" || rpc["params"]["name"] != "shell" {
            return ShellDispatch::Forward(None);
        }
        let Some(command) = rpc["params"]["arguments"]["command"].as_str() else {
            return ShellDispatch::Forward(None);
        };
        let (verb, argument) = split(command.trim());
        let transfer_command = super::transfer::command(command);
        let resumed_transfer =
            verb == "resume" && super::transfer::command(split(argument).1).is_some();
        if transfer_command.is_some() || resumed_transfer {
            let result = if resumed_transfer {
                tool_error(
                    "upload/download/transfer/receive_file require a direct command in the root shell; resumed sessions are unsupported",
                )
            } else if let (Some(audience), Some(bearer)) = (
                request
                    .extensions()
                    .get::<super::transfer::Audience>()
                    .map(|value| value.0.clone()),
                request.headers().get(header::AUTHORIZATION).cloned(),
            ) {
                let (verb, input) = transfer_command.expect("direct transfer command");
                self.transfer_command(key, &bearer, &audience, verb, input)
                    .await
            } else {
                tool_error("Transfer authentication context unavailable")
            };
            let response = reply(
                Ok(Some(json!({
                    "jsonrpc":"2.0","id":rpc["id"],"result":result
                }))),
                None,
            );
            return ShellDispatch::Respond(public_response(response, billing.clone()).await);
        }
        let resumed = verb == "resume";
        let path_argument = argument
            .starts_with('{')
            .then(|| serde_json::from_str::<Value>(argument).ok())
            .flatten();
        let path = path_argument
            .as_ref()
            .and_then(|arguments| arguments["path"].as_str())
            .unwrap_or(argument);
        let catalog = verb == "ls"
            && path.trim_end_matches('/') == PUBLISHERS_DIR
            && path_argument.as_ref().is_none_or(|arguments| {
                arguments
                    .as_object()
                    .is_some_and(|fields| fields.len() == 1)
            });
        let target = if verb == "resume" {
            let (context, tail) = split(argument);
            context.split_once(':').and_then(|(host, context)| {
                (valid_device(host) && valid_context(context) && !tail.is_empty())
                    .then(|| (host.to_owned(), format!("resume {context} {tail}")))
            })
        } else if verb == "call" {
            split_direct_call(argument).and_then(|(path, call)| {
                path.strip_prefix("/_hosts/").and_then(|path| {
                    let (host, mount) = path.split_once('/').unwrap_or((path, ""));
                    valid_device(host).then(|| (host.to_owned(), format!("call /{mount} {call}")))
                })
            })
        } else if matches!(
            verb,
            "ls" | "read"
                | "edit"
                | "write"
                | "create"
                | "append"
                | "cd"
                | "chroot"
                | "exec"
                | "enter"
        ) {
            path.strip_prefix("/_hosts/").and_then(|path| {
                let (host, mount) = path.split_once('/').unwrap_or((path, ""));
                valid_device(host).then(|| {
                    let path = format!("/{mount}");
                    let arguments = match &path_argument {
                        Some(arguments) => {
                            let mut arguments = arguments.clone();
                            arguments["path"] = json!(path);
                            arguments.to_string()
                        }
                        None => path,
                    };
                    (host.to_owned(), format!("{verb} {arguments}"))
                })
            })
        } else {
            None
        };
        if !catalog && target.is_none() {
            return ShellDispatch::Forward(match (verb, argument) {
                ("ls", _) if matches!(path, "" | "/") => Some(Decoration::RootListing),
                ("help", "") => Some(Decoration::Help),
                _ if context_command(command) => Some(Decoration::Context),
                _ => None,
            });
        }
        if !bound
            && !self
                .empty_meta
                .touch_meta_session(key, request.uri().path(), request.headers())
        {
            return ShellDispatch::Respond(StatusCode::NOT_FOUND.into_response());
        }
        let dispatch = async {
            let publisher = if let Some((name, _)) = &target {
                self.wait_for_named_publisher(key, name).await
            } else {
                None
            };
            if let Some((meter, bearer)) = billing
                && let Err(status) = meter.reserve(bearer, true, bytes.len()).await
            {
                return ShellDispatch::Respond(status.into_response());
            }
            let response = match target {
                Some((host, command)) => {
                    let (verb, argument) = split(&command);
                    let (verb, _) = if verb == "resume" {
                        split(split(argument).1)
                    } else {
                        (verb, argument)
                    };
                    rpc["params"]["arguments"]["command"] = json!(command);
                    let mut result = match publisher {
                        Some(peer) => match send_legacy_shell(&peer, &rpc).await {
                            Ok(result) => result,
                            Err(message) => tool_error(message),
                        },
                        None => tool_error("Device is offline or unavailable"),
                    };
                    if verb != "call"
                        && let Some(data) = result.get_mut("structuredContent")
                    {
                        if let Some(context) = data["context"]
                            .as_str()
                            .filter(|context| valid_context(context))
                        {
                            data["context"] = json!(format!("{host}:{context}"));
                        } else if !resumed && let Some(path) = data["path"].as_str() {
                            data["path"] = json!(device_path(&host, path));
                            if let Some(entries) =
                                data.get_mut("entries").and_then(Value::as_array_mut)
                            {
                                for entry in entries {
                                    if let Some(path) = entry["path"].as_str() {
                                        entry["path"] = json!(device_path(&host, path));
                                    }
                                }
                            }
                        }
                        if verb != "read" {
                            result = output(data.take());
                        }
                    }
                    result
                }
                None => {
                    let entries: Vec<_> = self
                        .connected_devices(key)
                        .map(|(name, _)| device_entry(&format!("{PUBLISHERS_DIR}/{name}"), &name))
                        .collect();
                    output(json!({"path": PUBLISHERS_DIR, "entries": entries}))
                }
            };
            let response = reply(
                Ok(Some(
                    json!({"jsonrpc": "2.0", "id": rpc["id"], "result": response}),
                )),
                None,
            );
            ShellDispatch::Respond(public_response(response, billing.clone()).await)
        };
        let (completed, completion) = oneshot::channel();
        let dispatch = async {
            let response = dispatch.await;
            let _ = completed.send(Instant::now());
            response
        };
        let (response, ()) = tokio::join!(
            dispatch,
            self.maintain_host_session(
                key,
                request.uri().path(),
                request.headers(),
                bound,
                completion
            )
        );
        response
    }

    async fn maintain_host_session(
        &self,
        key: &str,
        endpoint: &str,
        headers: &HeaderMap,
        bound: bool,
        mut completion: oneshot::Receiver<Instant>,
    ) {
        // This future is joined with the actual command, never spawned. Even a
        // fast command gets its first renewal; a long one renews while pending.
        // Cancellation drops both futures, and an idle session has no timer.
        loop {
            self.renew_host_session(key, endpoint, headers, bound).await;
            let renewed = Instant::now();
            match timeout(ACTIVE_SESSION_RENEWAL, &mut completion).await {
                Ok(Ok(completed)) => {
                    if completed > renewed {
                        self.renew_host_session(key, endpoint, headers, bound).await;
                    }
                    break;
                }
                Ok(Err(_)) => break,
                Err(_) => {}
            }
        }
    }

    async fn renew_host_session(
        &self,
        key: &str,
        endpoint: &str,
        headers: &HeaderMap,
        bound: bool,
    ) {
        if bound {
            self.keep_bound_session_alive(key, headers).await;
        } else {
            // A concurrent DELETE or an already expired entry stays gone.
            self.empty_meta.touch_meta_session(key, endpoint, headers);
        }
    }

    async fn keep_bound_session_alive(&self, key: &str, headers: &HeaderMap) {
        let session = headers.get(MCP_SESSION_HEADER).and_then(|id| {
            let mut sessions = self.root_sessions.lock().expect("root sessions poisoned");
            let session = sessions.get_mut(&(key.to_owned(), id.clone()))?;
            if session.last_request.elapsed() >= ROOT_SESSION_IDLE {
                return None;
            }
            session.last_request = Instant::now();
            Some(session.clone())
        });
        let Some(session) = session else {
            return;
        };
        // Keep this control traffic scoped to the request and serialize it per
        // root session. The timeout also bounds waiting for an earlier ping.
        let keepalive = async {
            let _guard = session.keepalive.lock().await;
            let publisher = self
                .accounts
                .lock()
                .expect("accounts poisoned")
                .get(key)
                .into_iter()
                .flat_map(BTreeMap::values)
                .filter_map(|publisher| publisher.upgrade())
                .find(|publisher| publisher.connected() && publisher.accepts(&session.publisher));
            let Some(publisher) = publisher else {
                return;
            };
            let mut nonce = [0; 16];
            if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).is_err()
            {
                return;
            }
            let rpc = json!({
                "jsonrpc": "2.0",
                "id": data_encoding::HEXLOWER.encode(&nonce),
                "method": "ping"
            });
            let mut request =
                device_request("/", Method::POST, Some(&session.upstream_id), Some(&rpc));
            request.headers_mut().remove(PROTOCOL_HEADER);
            if let Some(version) = headers.get(PROTOCOL_HEADER) {
                request
                    .headers_mut()
                    .insert(PROTOCOL_HEADER, version.clone());
            }
            request.headers_mut().insert(
                header::ACCEPT,
                HeaderValue::from_static("application/json, text/event-stream"),
            );
            if let Ok(response) = send_to_publisher(&publisher, request).await {
                let _ = to_bytes(response.into_body(), ROOT_KEEPALIVE_RESPONSE_LIMIT).await;
            }
        };
        // Qualified commands bypass the original shell, but must keep its
        // existing state alive. An offline/expired origin must not prevent
        // access to another device; never reinitialize or replay a tool here.
        let _ = timeout(ASSIGN_TIMEOUT, keepalive).await;
    }

    pub(super) fn publisher_name(&self, key: &str, publisher: &Arc<Publisher>) -> Option<String> {
        let accounts = self.accounts.lock().expect("accounts poisoned");
        accounts.get(key)?.iter().find_map(|(name, candidate)| {
            let candidate = candidate.upgrade()?;
            Arc::ptr_eq(&candidate, publisher).then(|| name.clone())
        })
    }

    pub(super) async fn wait_for_named_publisher(
        &self,
        key: &str,
        name: &str,
    ) -> Option<Arc<Publisher>> {
        timeout(ASSIGN_TIMEOUT, async {
            loop {
                let changed = self.publishers_changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let publisher = self
                    .accounts
                    .lock()
                    .expect("accounts poisoned")
                    .get(key)
                    .and_then(|publishers| publishers.get(name))
                    .and_then(|publisher| publisher.upgrade())
                    .filter(|publisher| publisher.connected());
                if let Some(publisher) = publisher {
                    return publisher;
                }
                changed.await;
            }
        })
        .await
        .ok()
    }

    pub(super) fn connected_devices(
        &self,
        key: &str,
    ) -> impl Iterator<Item = (String, Arc<Publisher>)> {
        let accounts = self.accounts.lock().expect("accounts poisoned");
        accounts
            .get(key)
            .into_iter()
            .flat_map(BTreeMap::iter)
            .filter_map(|(name, publisher)| {
                let publisher = publisher.upgrade().filter(|peer| peer.connected())?;
                Some((name.clone(), publisher))
            })
            .collect::<Vec<_>>()
            .into_iter()
    }
}

async fn peek_shell_body(request: &mut Request) -> std::result::Result<Option<Bytes>, StatusCode> {
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<usize>().ok())
        .is_some_and(|length| length > SHELL_LIMIT)
    {
        return Ok(None);
    }
    let mut remaining = std::mem::replace(request.body_mut(), Body::empty()).into_data_stream();
    let mut prefix = Vec::new();
    while let Some(chunk) = remaining.next().await {
        let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
        if chunk.len() > SHELL_LIMIT - prefix.len() {
            let replay = [Ok(Bytes::from(prefix)), Ok(chunk)];
            *request.body_mut() = Body::from_stream(stream::iter(replay).chain(remaining));
            return Ok(None);
        }
        prefix.extend_from_slice(&chunk);
    }
    let bytes = Bytes::from(prefix);
    *request.body_mut() = Body::from(bytes.clone());
    Ok(Some(bytes))
}

fn device_path(host: &str, path: &str) -> String {
    format!("{PUBLISHERS_DIR}/{host}{}", path.trim_end_matches('/'))
}

fn catalog_meta_endpoint(
    content_type: &HeaderValue,
    bytes: &[u8],
) -> Result<&'static str, &'static str> {
    const UNAVAILABLE: &str = "Device directory catalog is unavailable; upgrade its publisher";
    if content_type == MOUNT_CATALOG_MEDIA_TYPE {
        let catalog: Value = serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
        if catalog["version"] == 1 && catalog["meta_endpoint"] == INTERNAL_META_ENDPOINT {
            return Ok(INTERNAL_META_ENDPOINT);
        }
        return Err(UNAVAILABLE);
    }
    // Older publishers generate this text response before consulting any mount.
    // They retain their existing root shell behavior; raw shell verification
    // independently requires the newer typed catalog.
    let mime = content_type.to_str().map_err(|_| UNAVAILABLE)?;
    if mime == "text/plain" || mime.starts_with("text/plain;") {
        return Ok("/");
    }
    Err(UNAVAILABLE)
}

async fn device_meta_endpoint(publisher: &Publisher) -> Result<&'static str, &'static str> {
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/")
        .header(header::ACCEPT, MOUNT_CATALOG_MEDIA_TYPE)
        .body(Body::empty())
        .expect("valid internal publisher catalog request");
    let response = send_to_publisher(publisher, request)
        .await
        .map_err(|_| "Device connection unavailable")?;
    if !response.status().is_success() {
        return Err("Device directory catalog is unavailable");
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned()
        .ok_or("Device returned no directory catalog type")?;
    let bytes = to_bytes(response.into_body(), RESULT_LIMIT)
        .await
        .map_err(|_| "Device directory catalog exceeded its limit")?;
    catalog_meta_endpoint(&content_type, &bytes)
}

pub(super) async fn send_shell(publisher: &Publisher, rpc: &Value) -> Result<Value, &'static str> {
    let endpoint = device_meta_endpoint(publisher).await?;
    send_shell_at(endpoint, publisher, rpc).await
}

// Non-Meter host contexts retain the public endpoint that created them.
async fn send_legacy_shell(publisher: &Publisher, rpc: &Value) -> Result<Value, &'static str> {
    send_shell_at("/", publisher, rpc).await
}

async fn send_shell_at(
    endpoint: &str,
    publisher: &Publisher,
    rpc: &Value,
) -> std::result::Result<Value, &'static str> {
    let initial = send_to_publisher(
        publisher,
        device_request(
            endpoint,
            Method::POST,
            None,
            Some(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": PROTOCOLS[0], "capabilities": {},
                    "clientInfo": {"name": "ssmcp-relay", "version": env!("CARGO_PKG_VERSION")}}
            })),
        ),
    )
    .await
    .map_err(|_| "Device connection unavailable")?;
    let session = initial
        .headers()
        .get(MCP_SESSION_HEADER)
        .cloned()
        .filter(|_| initial.status().is_success())
        .ok_or("Device did not open an MCP session")?;
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let result = async {
        let notification = send_to_publisher(
            publisher,
            device_request(endpoint, Method::POST, Some(&session), Some(&initialized)),
        )
        .await
        .map_err(|_| "Device initialization failed")?;
        if !notification.status().is_success() {
            return Err("Device initialization failed");
        }
        let response = send_to_publisher(
            publisher,
            device_request(endpoint, Method::POST, Some(&session), Some(rpc)),
        )
        .await
        .map_err(|_| "Device shell unavailable")?;
        let bytes = to_bytes(response.into_body(), RESULT_LIMIT)
            .await
            .map_err(|_| "Device shell response exceeded its limit")?;
        let mut message: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid device shell response")?;
        if message["id"] != rpc["id"] || !message["result"].is_object() {
            return Err("Invalid device shell response");
        }
        Ok(message["result"].take())
    }
    .await;
    let _ = send_to_publisher(
        publisher,
        device_request(endpoint, Method::DELETE, Some(&session), None),
    )
    .await;
    result
}

fn device_request(
    endpoint: &str,
    method: Method,
    session: Option<&HeaderValue>,
    rpc: Option<&Value>,
) -> Request {
    let mut request = Request::builder()
        .method(method)
        .uri(endpoint)
        .header(header::CONTENT_TYPE, "application/json")
        .header(PROTOCOL_HEADER, PROTOCOLS[0])
        .body(rpc.map_or_else(Body::empty, |rpc| Body::from(rpc.to_string())))
        .expect("valid internal publisher request");
    if let Some(session) = session {
        request
            .headers_mut()
            .insert(MCP_SESSION_HEADER, session.clone());
    }
    request
}

fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

fn valid_device(name: &str) -> bool {
    name == DEFAULT_PUBLISHER || valid_publisher(name)
}

fn valid_context(context: &str) -> bool {
    context.len() == 32 && context.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn context_command(command: &str) -> bool {
    let (verb, argument) = split(command.trim());
    let verb = if verb == "resume" {
        let (context, command) = split(argument);
        if !valid_context(context) {
            return false;
        }
        split(command).0
    } else {
        verb
    };
    matches!(verb, "exec" | "enter" | "cd" | "chroot")
}

fn qualify_context(result: &mut Value, device: &str) {
    if result["isError"] == true {
        return;
    }
    let Some(context) = result["structuredContent"]["context"]
        .as_str()
        .filter(|context| valid_context(context))
    else {
        return;
    };
    let qualified = format!("{device}:{context}");
    let original = result["structuredContent"].clone();
    result["structuredContent"]["context"] = json!(qualified);
    let text = result["structuredContent"].to_string();
    if let Some(content) = result["content"].as_array_mut() {
        for item in content {
            if item["type"] == "text"
                && item["text"]
                    .as_str()
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .is_some_and(|value| value == original)
            {
                item["text"] = json!(text);
            }
        }
    }
}

fn device_entry(path: &str, name: &str) -> Value {
    json!({"endpoint": super::super::endpoint(path), "kind": "directory", "name": name,
        "path": path, "resourceType": "meta"})
}

pub(super) fn output(value: Value) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "structuredContent": value})
}

pub(super) fn tool_error(message: &str) -> Value {
    json!({"content": [{"type": "text", "text": message}], "isError": true})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_negotiation_uses_only_the_reserved_internal_endpoint() {
        let vendor = HeaderValue::from_static(MOUNT_CATALOG_MEDIA_TYPE);
        let current = json!({"version":1,"meta_endpoint":INTERNAL_META_ENDPOINT});
        assert_eq!(
            catalog_meta_endpoint(&vendor, current.to_string().as_bytes()).unwrap(),
            INTERNAL_META_ENDPOINT
        );
        for value in [
            json!({"version":2,"meta_endpoint":INTERNAL_META_ENDPOINT}),
            json!({"version":1,"meta_endpoint":"/docs"}),
            json!({"version":1}),
        ] {
            assert!(catalog_meta_endpoint(&vendor, value.to_string().as_bytes()).is_err());
        }
        assert_eq!(
            catalog_meta_endpoint(
                &HeaderValue::from_static("text/plain; charset=utf-8"),
                b"/\n/docs"
            )
            .unwrap(),
            "/"
        );
        assert!(
            catalog_meta_endpoint(
                &HeaderValue::from_static("application/json"),
                current.to_string().as_bytes()
            )
            .is_err()
        );
        assert!(catalog_meta_endpoint(&vendor, b"invalid json").is_err());
    }

    #[test]
    fn device_requests_preserve_the_negotiated_internal_endpoint() {
        let session = HeaderValue::from_static("fixture-session");
        let request = device_request(
            INTERNAL_META_ENDPOINT,
            Method::POST,
            Some(&session),
            Some(&json!({"method":"ping"})),
        );
        assert_eq!(request.uri().path(), INTERNAL_META_ENDPOINT);
        assert_eq!(request.headers()[MCP_SESSION_HEADER], session);
        let legacy = device_request("/", Method::DELETE, Some(&session), None);
        assert_eq!(legacy.uri().path(), "/");
    }

    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };

    fn test_relay() -> Arc<Relay> {
        Arc::new(Relay {
            credentials: super::super::Credentials::OAuth(ring::hmac::Key::new(
                ring::hmac::HMAC_SHA256,
                b"host-shell-test",
            )),
            meter: None,
            public_url: "https://relay.test".to_owned(),
            accounts: Default::default(),
            publishers_changed: Default::default(),
            root_sessions: Default::default(),
            empty_meta: crate::proxy::Proxy::empty_meta(),
            access_sessions: Default::default(),
            transfers: crate::tunnel::server::transfer::Transfers::default(),
        })
    }

    fn register_publisher(relay: &Relay, account: &str, name: &str, publisher: &Arc<Publisher>) {
        relay
            .accounts
            .lock()
            .unwrap()
            .entry(account.to_owned())
            .or_default()
            .insert(name.to_owned(), Arc::downgrade(publisher));
        relay.publishers_changed.notify_waiters();
    }

    #[tokio::test]
    async fn named_publisher_waits_for_replacement_in_the_same_account() {
        let relay = test_relay();
        let tunnel = HeaderValue::from_static("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let old = Arc::new(Publisher::default());
        let old_lease = old.claim(tunnel.clone()).unwrap();
        let expired = Arc::downgrade(&old);
        register_publisher(&relay, "alice", "default", &old);
        drop(old_lease);
        assert!(!old.connected());
        drop(old);
        assert!(expired.upgrade().is_none());

        let waiting = relay.wait_for_named_publisher("alice", "default");
        tokio::pin!(waiting);
        assert!(
            poll_fn(|cx| Poll::Ready(waiting.as_mut().poll(cx)))
                .await
                .is_pending()
        );

        let foreign = Arc::new(Publisher::default());
        let _foreign_lease = foreign
            .claim(HeaderValue::from_static("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"))
            .unwrap();
        register_publisher(&relay, "bob", "default", &foreign);
        let other = Arc::new(Publisher::default());
        let _other_lease = other
            .claim(HeaderValue::from_static("cccccccccccccccccccccccccccccccc"))
            .unwrap();
        register_publisher(&relay, "alice", "other", &other);
        assert!(
            poll_fn(|cx| Poll::Ready(waiting.as_mut().poll(cx)))
                .await
                .is_pending()
        );

        let replacement = Arc::new(Publisher::default());
        register_publisher(&relay, "alice", "default", &replacement);
        assert!(
            poll_fn(|cx| Poll::Ready(waiting.as_mut().poll(cx)))
                .await
                .is_pending()
        );

        let _replacement_lease = replacement.claim(tunnel).unwrap();
        relay.publishers_changed.notify_waiters();
        let selected = waiting.await.expect("reconnected publisher");
        assert!(Arc::ptr_eq(&selected, &replacement));
    }

    #[tokio::test]
    async fn unknown_named_publisher_returns_a_clear_tool_error() {
        let relay = test_relay();
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "shell",
                "arguments": {
                    "command": format!("resume missing:{} ls /", "a".repeat(32))
                }
            }
        });
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/")
            .header(header::CONTENT_TYPE, "application/json")
            .header(PROTOCOL_HEADER, PROTOCOLS[0])
            .header(MCP_SESSION_HEADER, "test-session")
            .body(Body::from(rpc.to_string()))
            .unwrap();
        let ShellDispatch::Respond(response) =
            relay.host_shell("alice", &mut request, true, &None).await
        else {
            panic!("qualified resume must be handled by the receiver");
        };
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), RESULT_LIMIT).await.unwrap();
        let response: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(response["result"]["isError"], true);
        assert_eq!(
            response["result"]["content"][0]["text"],
            "Device is offline or unavailable"
        );
    }

    #[tokio::test]
    async fn root_context_preserves_response_fields_and_other_content() {
        let data = json!({"context": "a".repeat(32), "cwd": "/native", "root": "/"});
        let mut expected = json!({"jsonrpc": "2.0", "id": 7, "result": {
            "content": [
                {"type": "text", "text": data.to_string(), "annotations": {"priority": 0.8}},
                {"type": "text", "text": "unrelated output"},
                {"type": "image", "mimeType": "image/png", "data": "unchanged"}
            ],
            "structuredContent": data,
            "isError": false,
            "_meta": {"kept": true}
        }});
        let response = reply(Ok(Some(expected.clone())), None);
        let response = Decoration::Context.apply(response, Some("secondary")).await;
        let bytes = to_bytes(response.into_body(), RESULT_LIMIT).await.unwrap();
        let actual: Value = serde_json::from_slice(&bytes).unwrap();
        expected["result"]["structuredContent"]["context"] =
            json!(format!("secondary:{}", "a".repeat(32)));
        expected["result"]["content"][0]["text"] =
            json!(expected["result"]["structuredContent"].to_string());
        assert_eq!(actual, expected);
    }
}

#[cfg(test)]
mod ttl_tests;
