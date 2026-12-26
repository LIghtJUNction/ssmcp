//! Device-qualified shell commands share the existing account's root MCP grant.

mod routing;
use routing::{Route, device_entry, split, valid_context};
pub(super) use routing::{output, tool_error};

use axum::body::{Bytes, to_bytes};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

use super::{
    ASSIGN_TIMEOUT, DEFAULT_PUBLISHER, MAX_ROOT_SESSIONS, MCP_SESSION_HEADER, Meter,
    PUBLISHERS_DIR, Publisher, ROOT_SESSION_IDLE, Relay, RootSession, USERS_DIR, public_response,
    send_to_publisher, valid_publisher,
};
use crate::proxy::{
    INTERNAL_FILESYSTEM_ENDPOINT, MOUNT_CATALOG_MEDIA_TYPE,
    mcp::{self, PROTOCOL_HEADER, PROTOCOLS, reply, request_id, valid_protocol_header},
};
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout},
};

pub(super) const SHELL_LIMIT: usize = 1024 * 1024;
const RESULT_LIMIT: usize = 8 * 1024 * 1024;
const ROOT_KEEPALIVE_RESPONSE_LIMIT: usize = 4096;
const ACTIVE_SESSION_RENEWAL: Duration = Duration::from_secs(60);

/// Each publisher Shell Arc has one receiver scope, including after resume.
/// Requests serialize independently of background origin keepalive pings.
#[derive(Default)]
pub(super) struct RootScope {
    gate: Arc<tokio::sync::Mutex<()>>,
    restricted: AtomicBool,
}

#[derive(Default)]
pub(super) struct RootScopes {
    contexts: Mutex<HashMap<(String, HeaderValue, String), SavedScope>>,
}

impl RootScopes {
    pub(super) fn reap(&self) {
        let mut contexts = self.contexts.lock().expect("root scopes");
        contexts.retain(|_, saved| saved.activity.elapsed() < ROOT_SESSION_IDLE);
        if contexts.capacity() > contexts.len().saturating_mul(2) + 64 {
            contexts.shrink_to_fit();
        }
    }
}

struct SavedScope {
    activity: Instant,
    scope: Arc<RootScope>,
}

pub(super) struct RootRequestGuard {
    _held: Vec<tokio::sync::OwnedMutexGuard<()>>,
    pub(super) active: Arc<RootScope>,
}

impl RootScope {
    pub(super) fn restricted(&self) -> bool {
        self.restricted.load(Ordering::Acquire)
    }
}

pub(super) enum ShellDispatch {
    Forward(Option<Decoration>),
    Respond(Response),
}

pub(super) enum Decoration {
    Terminal(mcp::terminal::Format),
    RootListing,
    Tools {
        root: bool,
        tools: Arc<super::tools::ToolRegistry>,
    },
    Help,
    Context,
}

impl Decoration {
    pub(super) async fn apply(self, response: Response, _device: Option<&str>) -> Response {
        if !response.status().is_success() {
            return response;
        }
        let (mut parts, body) = response.into_parts();
        let Ok(bytes) = to_bytes(body, RESULT_LIMIT).await else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let body = if let Ok(mut rpc) = serde_json::from_slice::<Value>(&bytes) {
            match self {
                Self::Terminal(format) => {
                    if let Some(result) = rpc.get_mut("result") {
                        format.apply(result);
                    }
                }
                Self::Tools {
                    root,
                    tools: registry,
                } => {
                    if let Some(tools) = rpc["result"]["tools"].as_array_mut() {
                        registry.decorate_listed(tools, root);
                    }
                }
                Self::RootListing if rpc["result"]["structuredContent"]["path"] == "/" => {
                    let data = &mut rpc["result"]["structuredContent"];
                    if let Some(entries) = data["entries"].as_array_mut() {
                        entries.push(device_entry(USERS_DIR, "_users"));
                        let mut listing = output(data.take());
                        if rpc["result"]["resultType"] == "complete" {
                            listing["resultType"] = json!("complete");
                            listing["_meta"] = rpc["result"]["_meta"].take();
                        }
                        rpc["result"] = listing;
                    }
                }
                Self::Help => {
                    if let Some(text) = rpc["result"]["content"][0]["text"].as_str() {
                        rpc["result"]["content"][0]["text"] = json!(format!(
                            "{text}\n{}\nnet VERB [JSON | options]     Discover and use authorized network exits; net help\nls /_users/OWNER             List connected devices\nls /_users/OWNER/DEVICE      List a device's files\nstat /_users/OWNER/DEVICE/PATH  Show type and permissions\nexec /_users/OWNER/DEVICE/FILE [JSON]  Execute a file\ntransfer SOURCE DESTINATION   Copy a file between your devices (JSON supports spaces/overwrite)\ntransfer status/resume/cancel ID; transfer list   Inspect and control background copies\nreceive_file JSON            Receive a platform HTTPS file reference into a device mount",
                            super::agents::HELP
                        ));
                    }
                }
                // Public-root context IDs must stay in their original session namespace.
                // Adding a device prefix would route resume through /_/fs and change its
                // owner/endpoint binding. Only private qualified navigation adds a prefix.
                Self::Context => {}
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
    pub(super) async fn guard_root_request(
        &self,
        key: &str,
        session: &RootSession,
        request: &mut Request,
    ) -> Result<RootRequestGuard, Box<Response>> {
        let mut active = session.scope.clone();
        if let Some(bytes) = peek_shell_body(request)
            .await
            .map_err(|status| Box::new(status.into_response()))?
            && let Ok(rpc) = serde_json::from_slice::<Value>(&bytes)
            && rpc["method"] == "tools/call"
            && rpc["params"]["name"] == "shell"
            && rpc["params"]["arguments"].get("interpreter").is_none()
            && let Some(command) = rpc["params"]["arguments"]["command"].as_str()
        {
            let (verb, tail) = split(command.trim());
            let (context, _) = split(tail);
            if verb == "resume" && valid_context(context) {
                let mut contexts = self.root_scopes.contexts.lock().expect("root scopes");
                contexts.retain(|_, saved| saved.activity.elapsed() < ROOT_SESSION_IDLE);
                let Some(saved) = contexts.get_mut(&(
                    key.to_owned(),
                    session.publisher.clone(),
                    context.to_owned(),
                )) else {
                    return Err(Box::new(reply(
                        Ok(Some(json!({
                            "jsonrpc":"2.0","id":rpc["id"],
                            "result":tool_error("Directory context unavailable or expired; navigate again")
                        }))),
                        None,
                    )));
                };
                saved.activity = Instant::now();
                active = saved.scope.clone();
            }
        }
        let current = &session.scope;
        let held = if Arc::ptr_eq(current, &active) {
            vec![current.gate.clone().lock_owned().await]
        } else if Arc::as_ptr(current) < Arc::as_ptr(&active) {
            let current = current.gate.clone().lock_owned().await;
            let active = active.gate.clone().lock_owned().await;
            vec![current, active]
        } else {
            let active = active.gate.clone().lock_owned().await;
            let current = current.gate.clone().lock_owned().await;
            vec![active, current]
        };
        Ok(RootRequestGuard {
            _held: held,
            active,
        })
    }

    pub(super) async fn record_root_context(
        &self,
        key: &str,
        session: &RootSession,
        active: &Arc<RootScope>,
        response: Response,
    ) -> Response {
        if !response.status().is_success() {
            // A lost navigation response must not open a private root later.
            active.restricted.store(true, Ordering::Release);
            return response;
        }
        let (mut parts, body) = response.into_parts();
        let bytes = match to_bytes(body, RESULT_LIMIT).await {
            Ok(bytes) => bytes,
            Err(_) => {
                active.restricted.store(true, Ordering::Release);
                return StatusCode::BAD_GATEWAY.into_response();
            }
        };
        let mut rpc: Value = match serde_json::from_slice(&bytes) {
            Ok(rpc) => rpc,
            Err(_) => {
                active.restricted.store(true, Ordering::Release);
                return Response::from_parts(parts, Body::from(bytes));
            }
        };
        if rpc.get("error").is_none() && rpc["result"]["isError"] != true {
            // chroot is monotonic; scope cannot be widened in an existing shell.
            if rpc["result"]["structuredContent"]["root"] != "/" {
                active.restricted.store(true, Ordering::Release);
            }
            if let Some(context) = rpc["result"]["structuredContent"]["context"]
                .as_str()
                .filter(|value| valid_context(value))
            {
                let mut contexts = self.root_scopes.contexts.lock().expect("root scopes");
                if contexts.len() >= MAX_ROOT_SESSIONS {
                    contexts.retain(|_, saved| saved.activity.elapsed() < ROOT_SESSION_IDLE);
                }
                if contexts.len() < MAX_ROOT_SESSIONS {
                    contexts.insert(
                        (
                            key.to_owned(),
                            session.publisher.clone(),
                            context.to_owned(),
                        ),
                        SavedScope {
                            activity: Instant::now(),
                            scope: active.clone(),
                        },
                    );
                } else {
                    rpc["result"] =
                        tool_error("Directory context capacity reached; retry after expiry");
                }
            }
        }
        parts.headers.remove(header::CONTENT_LENGTH);
        Response::from_parts(parts, Body::from(rpc.to_string()))
    }

    pub(super) async fn host_shell(
        self: &Arc<Self>,
        key: &str,
        request: &mut Request,
        bound: bool,
        restricted: bool,
        billing: &Option<(&Meter, HeaderValue)>,
    ) -> ShellDispatch {
        let existing_catalog = self.empty_meta.has_meta_session(key, request.headers());
        // Relay::forward has already checked all mirrored headers before routing.
        let modern = request
            .headers()
            .get(PROTOCOL_HEADER)
            .is_some_and(|v| v == mcp::MODERN);
        if !modern
            && ((!bound && !existing_catalog)
                || request.headers().get_all(MCP_SESSION_HEADER).iter().count() != 1)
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
        if (!modern && !valid_protocol_header(request.headers()))
            || !request_id(&rpc).is_ok_and(|id| id.is_some())
        {
            return ShellDispatch::Forward(None);
        }
        if rpc["method"] == "tools/list" {
            return ShellDispatch::Forward(Some(Decoration::Tools {
                root: !restricted,
                tools: self.tools.clone(),
            }));
        }
        if rpc["method"] != "tools/call" {
            return ShellDispatch::Forward(None);
        }
        if let Some(target) = rpc["params"]["name"]
            .as_str()
            .and_then(|name| self.tools.resolve_wasm(name))
        {
            let result = if target.root_only && restricted {
                tool_error(&format!(
                    "{} requires the authenticated account root MCP endpoint",
                    target.exposed_name
                ))
            } else {
                let session_id = request
                    .headers()
                    .get(MCP_SESSION_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let proto = request
                    .headers()
                    .get(mcp::PROTOCOL_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("2025-11-25")
                    .to_owned();
                self.tools
                    .call_wasm(
                        &target,
                        rpc["params"]["arguments"].clone(),
                        session_id,
                        proto,
                    )
                    .await
            };
            let response = mcp::success(&rpc, result);
            return ShellDispatch::Respond(public_response(response, billing.clone()).await);
        }
        if rpc["params"]["name"]
            .as_str()
            .and_then(|name| self.tools.resolve(name))
            != Some(super::tools::ToolId::Shell)
        {
            return ShellDispatch::Forward(None);
        }
        if rpc["params"]["name"] != "shell" {
            rpc["params"]["name"] = json!("shell");
            request.headers_mut().remove(header::CONTENT_LENGTH);
            *request.body_mut() = Body::from(rpc.to_string());
        }
        let command = match super::transfer::shell_command(&rpc["params"]["arguments"]) {
            Ok(command) => command,
            Err(error) => {
                let response = mcp::success(&rpc, error);
                return ShellDispatch::Respond(public_response(response, billing.clone()).await);
            }
        };
        if rpc["params"]["arguments"].get("interpreter").is_some()
            || rpc["params"]["arguments"]["command"] != command
        {
            // A forwarded call must use exactly the same exec as a qualified
            // one, even on an older publisher that only understands JSON.
            rpc["params"]["arguments"] = json!({"command":command});
            request.headers_mut().remove(header::CONTENT_LENGTH);
            *request.body_mut() = Body::from(rpc.to_string());
        }
        let command = command.as_str();
        if crate::shell_program::is_batch_command(command)
            && (restricted || split(command.trim_start()).0 == "resume")
        {
            let result = tool_error(
                "batch requires the authenticated root shell; resumed sessions are unsupported",
            );
            return ShellDispatch::Respond(
                public_response(mcp::success(&rpc, result), billing.clone()).await,
            );
        }
        // Once chroot narrows the original session, all paths and commands
        // must be resolved by that same shell. In particular, do not intercept
        // /_users, qualified resume, network, or transfer into a fresh root.
        if restricted {
            return ShellDispatch::Forward(context_command(command).then_some(Decoration::Context));
        }
        let (verb, argument) = split(command.trim());
        if let Some(network_input) = super::network::command(command) {
            let result = if let (Some(audience), Some(bearer)) = (
                request.extensions().get::<super::transfer::Audience>(),
                request.headers().get(header::AUTHORIZATION),
            ) {
                let client = data_encoding::HEXLOWER.encode(
                    ring::digest::digest(&ring::digest::SHA256, bearer.as_bytes()).as_ref(),
                );
                self.network_command(key, bearer, &audience.0, &client, network_input)
                    .await
            } else {
                tool_error("Network authorization context unavailable")
            };
            let response = mcp::success(&rpc, result);
            return ShellDispatch::Respond(public_response(response, billing.clone()).await);
        }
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
            let response = mcp::success(&rpc, result);
            return ShellDispatch::Respond(public_response(response, billing.clone()).await);
        }
        let (users_catalog, target) = match routing::route(command) {
            Route::UsersCatalog => (true, None),
            Route::Catalog => (false, None),
            Route::Device(host, command) => (false, Some((host, command))),
            Route::Local { root_listing } => {
                return ShellDispatch::Forward(match (verb, argument) {
                    _ if root_listing => Some(Decoration::RootListing),
                    ("help", "") => Some(Decoration::Help),
                    _ if context_command(command) => Some(Decoration::Context),
                    _ => None,
                });
            }
        };
        if !modern
            && !bound
            && !self
                .empty_meta
                .touch_meta_session(key, request.uri().path(), request.headers())
        {
            return ShellDispatch::Respond(StatusCode::NOT_FOUND.into_response());
        }
        if let Some((name, _)) = &target
            && let Some(check) = request.extensions().get::<super::agents::HostCheck>()
        {
            check.observe(name);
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
                    rpc["params"]["arguments"]["command"] = json!(command);
                    let result = match publisher {
                        Some(peer) => match send_shell(&peer, &rpc).await {
                            Ok(result) => result,
                            Err(message) => tool_error(message),
                        },
                        None => tool_error("Device is offline or unavailable"),
                    };
                    routing::qualify(&host, &command, result)
                }
                None if users_catalog => routing::users_catalog(),
                None => routing::catalog(self.connected_devices(key).map(|(name, _)| name)),
            };
            let response = mcp::success(&rpc, response);
            ShellDispatch::Respond(public_response(response, billing.clone()).await)
        };
        if modern {
            return dispatch.await;
        }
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

fn catalog_filesystem_endpoint(
    content_type: &HeaderValue,
    bytes: &[u8],
) -> Result<(&'static str, bool), &'static str> {
    const UNAVAILABLE: &str = "Device filesystem catalog is unavailable; upgrade its publisher";
    if content_type != MOUNT_CATALOG_MEDIA_TYPE {
        return Err(UNAVAILABLE);
    }
    let catalog: Value = serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
    if catalog["version"] == 2 && catalog["filesystem_endpoint"] == INTERNAL_FILESYSTEM_ENDPOINT {
        let modern = catalog["protocolVersions"]
            .as_array()
            .is_some_and(|versions| versions.iter().any(|v| v == mcp::MODERN));
        Ok((INTERNAL_FILESYSTEM_ENDPOINT, modern))
    } else {
        Err(UNAVAILABLE)
    }
}

async fn device_filesystem_endpoint(
    publisher: &Publisher,
) -> Result<(&'static str, bool), &'static str> {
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
    catalog_filesystem_endpoint(&content_type, &bytes)
}

pub(super) async fn send_shell(publisher: &Publisher, rpc: &Value) -> Result<Value, &'static str> {
    send_shell_in(publisher, rpc, None).await
}

/// The receiver has already resolved and authorized cwd on this exact device.
/// cd and execution share one private filesystem session; execution is never retried.
pub(super) async fn send_shell_in(
    publisher: &Publisher,
    rpc: &Value,
    cwd: Option<&str>,
) -> Result<Value, &'static str> {
    let (endpoint, modern) = device_filesystem_endpoint(publisher).await?;
    negotiated_call(endpoint, publisher, rpc, cwd, modern).await
}

pub(super) async fn stateless_root(publisher: &Publisher, request: Request) -> Response {
    let Ok(bytes) = to_bytes(request.into_body(), SHELL_LIMIT).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(rpc) = serde_json::from_slice::<Value>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = match device_filesystem_endpoint(publisher).await {
        Ok((_, modern)) => negotiated_call("/", publisher, &rpc, None, modern).await,
        Err(error) => Err(error),
    };
    mcp::success(&rpc, result.unwrap_or_else(tool_error))
}

// The existing authenticated OPTIONS catalog doubles as discovery. No extra
// round trip, and no speculative execution of commands against older devices.
async fn negotiated_call(
    endpoint: &str,
    publisher: &Publisher,
    rpc: &Value,
    cwd: Option<&str>,
    modern: bool,
) -> Result<Value, &'static str> {
    let mut rpc = rpc.clone();
    if !modern {
        if let Some(params) = rpc["params"].as_object_mut() {
            params.remove("_meta");
        }
        return send_shell_at(endpoint, publisher, &rpc, cwd).await;
    }
    let mut meta = mcp::metadata("ssmcp-relay");
    if let Some(cwd) = cwd {
        meta["app.ssmcp/cwd"] = json!(cwd);
    }
    rpc["params"]["_meta"] = meta;
    let mut request = device_request(endpoint, Method::POST, None, Some(&rpc));
    let headers = request.headers_mut();
    headers.insert(PROTOCOL_HEADER, HeaderValue::from_static(mcp::MODERN));
    headers.insert(mcp::METHOD, HeaderValue::from_static("tools/call"));
    headers.insert(mcp::NAME, HeaderValue::from_static("shell"));
    let response = match send_to_publisher(publisher, request).await {
        Ok(response) => response,
        Err(_) => {
            return Ok(crate::shell_program::Program::unknown_outcome(
                "Device shell transport failed after dispatch; inspect before retrying",
            ));
        }
    };
    if !response.status().is_success() {
        return Ok(crate::shell_program::Program::unknown_outcome(
            "Device shell returned an HTTP error after dispatch; inspect before retrying",
        ));
    }
    let bytes = match to_bytes(response.into_body(), RESULT_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Ok(crate::shell_program::Program::unknown_outcome(
                "Device shell response was lost or exceeded its limit; inspect before retrying",
            ));
        }
    };
    let Ok(mut message) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(crate::shell_program::Program::unknown_outcome(
            "Invalid device shell response after dispatch; inspect before retrying",
        ));
    };
    if message["jsonrpc"] != "2.0"
        || message["id"] != rpc["id"]
        || message["result"]["resultType"] != "complete"
    {
        return Ok(crate::shell_program::Program::unknown_outcome(
            "Invalid device shell response after dispatch; inspect before retrying",
        ));
    }
    let result = &mut message["result"];
    mcp::unwrap_result(result);
    Ok(result.take())
}

async fn send_shell_at(
    endpoint: &str,
    publisher: &Publisher,
    rpc: &Value,
    cwd: Option<&str>,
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
    // Consume the handshake before sending another request, so its existing
    // publisher HTTP/WSS connection returns to the bounded keepalive pool.
    // Dropping an unread initialization body discards one tunnel per command.
    let bytes = to_bytes(initial.into_body(), ROOT_KEEPALIVE_RESPONSE_LIMIT)
        .await
        .map_err(|_| "Device initialization response exceeded its limit")?;
    let initialized_result: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid device initialization response")?;
    if initialized_result["id"] != 1
        || !initialized_result["result"]["protocolVersion"]
            .as_str()
            .is_some_and(|version| PROTOCOLS.contains(&version))
    {
        return Err("Device did not negotiate a supported MCP protocol");
    }
    let version = HeaderValue::from_str(
        initialized_result["result"]["protocolVersion"]
            .as_str()
            .expect("validated version"),
    )
    .map_err(|_| "Invalid device protocol")?;
    let bound = |method, rpc: Option<&Value>| {
        let mut request = device_request(endpoint, method, Some(&session), rpc);
        request
            .headers_mut()
            .insert(PROTOCOL_HEADER, version.clone());
        request
    };
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let result = async {
        let notification = send_to_publisher(
            publisher,
            bound(Method::POST,Some(&initialized)),
        )
        .await
        .map_err(|_| "Device initialization failed")?;
        if !notification.status().is_success() {
            return Err("Device initialization failed");
        }
        to_bytes(notification.into_body(), ROOT_KEEPALIVE_RESPONSE_LIMIT)
            .await.map_err(|_| "Device initialization notification exceeded its limit")?;
        if let Some(cwd) = cwd {
            let change = json!({"jsonrpc":"2.0","id":"ssmcp-cwd","method":"tools/call",
                "params":{"name":"shell","arguments":{"command":format!("cd {}", json!({"path":cwd}))}}});
            let response = send_to_publisher(
                publisher,
                bound(Method::POST,Some(&change)),
            ).await.map_err(|_| "Device working directory unavailable")?;
            if !response.status().is_success() {
                return Err("Device rejected the working directory");
            }
            let bytes = to_bytes(response.into_body(), RESULT_LIMIT).await
                .map_err(|_| "Device working directory response exceeded its limit")?;
            let result: Value = serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid device working directory response")?;
            if result["id"] != "ssmcp-cwd" || result["result"]["isError"] == true
                || result["result"]["structuredContent"]["cwd"] != cwd
            {
                return Err("Device rejected the working directory; file was not executed");
            }
        }
        let response = match send_to_publisher(publisher, bound(Method::POST,Some(rpc))).await {
            Ok(response) => response,
            Err(_) => return Ok(crate::shell_program::Program::unknown_outcome("Device shell transport failed after dispatch; inspect before retrying")),
        };
        if !response.status().is_success() {
            return Ok(crate::shell_program::Program::unknown_outcome("Device shell returned an HTTP error after dispatch; inspect before retrying"));
        }
        let bytes = match to_bytes(response.into_body(), RESULT_LIMIT).await {
            Ok(bytes) => bytes,
            Err(_) => return Ok(crate::shell_program::Program::unknown_outcome("Device shell response was lost or exceeded its limit; inspect before retrying")),
        };
        let Ok(mut message) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(crate::shell_program::Program::unknown_outcome("Invalid device shell response after dispatch; inspect before retrying"));
        };
        if message["jsonrpc"] != "2.0" || message["id"] != rpc["id"] || !message["result"].is_object() {
            return Ok(crate::shell_program::Program::unknown_outcome("Invalid device shell response after dispatch; inspect before retrying"));
        }
        Ok(message["result"].take())
    }
    .await;
    if let Ok(response) = send_to_publisher(publisher, bound(Method::DELETE, None)).await {
        let _ = to_bytes(response.into_body(), ROOT_KEEPALIVE_RESPONSE_LIMIT).await;
    }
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
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(rpc.map_or_else(Body::empty, |rpc| Body::from(rpc.to_string())))
        .expect("valid internal publisher request");
    if let Some(session) = session {
        request
            .headers_mut()
            .insert(MCP_SESSION_HEADER, session.clone());
    }
    request
}

// Ordinary lists run on their publisher. The relay handles /_users itself,
// since each stage can refer to a different publisher or the virtual catalog.
pub(super) fn device_program(
    headers: &HeaderMap,
    rpc: &Value,
    size: usize,
    tools: &super::tools::ToolRegistry,
) -> Option<crate::shell_program::Program> {
    let args = &rpc["params"]["arguments"];
    if size > SHELL_LIMIT
        || rpc["method"] != "tools/call"
        || rpc["params"]["name"]
            .as_str()
            .and_then(|name| tools.resolve(name))
            != Some(super::tools::ToolId::Shell)
        || (!valid_protocol_header(headers)
            && !headers
                .get(PROTOCOL_HEADER)
                .is_some_and(|v| v == mcp::MODERN))
        || !request_id(rpc).is_ok_and(|id| id.is_some())
        || args.get("interpreter").is_some()
        || args.get("file").is_some()
    {
        return None;
    }
    let command = args["command"].as_str()?;
    let program = crate::shell_program::Program::parse(command).ok()??;
    (program.is_batch() || program.needs_relay()).then_some(program)
}

pub(super) async fn stage_result(response: Response, id: &Value) -> Result<Value, ()> {
    let bytes = to_bytes(response.into_body(), RESULT_LIMIT)
        .await
        .map_err(|_| ())?;
    let mut message: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if message["id"] != *id || !message["result"].is_object() {
        return Err(());
    }
    Ok(message["result"].take())
}

fn context_command(command: &str) -> bool {
    let (verb, argument) = split(command.trim());
    let command = if verb == "resume" {
        let (context, command) = split(argument);
        if !valid_context(context) {
            return false;
        }
        command
    } else {
        command.trim()
    };
    matches!(split(command).0, "cd" | "chroot")
        && !matches!(crate::shell_program::Program::parse(command), Ok(Some(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_negotiation_uses_only_the_reserved_internal_endpoint() {
        let vendor = HeaderValue::from_static(MOUNT_CATALOG_MEDIA_TYPE);
        let current = json!({"version":2,"filesystem_endpoint":INTERNAL_FILESYSTEM_ENDPOINT});
        assert_eq!(
            catalog_filesystem_endpoint(&vendor, current.to_string().as_bytes()).unwrap(),
            (INTERNAL_FILESYSTEM_ENDPOINT, false)
        );
        for value in [
            json!({"version":1,"meta_endpoint":INTERNAL_FILESYSTEM_ENDPOINT}),
            json!({"version":2,"filesystem_endpoint":"/docs"}),
            json!({"version":1}),
        ] {
            assert!(catalog_filesystem_endpoint(&vendor, value.to_string().as_bytes()).is_err());
        }
        assert!(
            catalog_filesystem_endpoint(
                &HeaderValue::from_static("text/plain; charset=utf-8"),
                b"/\n/docs"
            )
            .is_err()
        );
        assert!(
            catalog_filesystem_endpoint(
                &HeaderValue::from_static("application/json"),
                current.to_string().as_bytes()
            )
            .is_err()
        );
        assert!(catalog_filesystem_endpoint(&vendor, b"invalid json").is_err());
    }

    #[test]
    fn device_requests_preserve_the_negotiated_internal_endpoint() {
        let session = HeaderValue::from_static("fixture-session");
        let request = device_request(
            INTERNAL_FILESYSTEM_ENDPOINT,
            Method::POST,
            Some(&session),
            Some(&json!({"method":"ping"})),
        );
        assert_eq!(request.uri().path(), INTERNAL_FILESYSTEM_ENDPOINT);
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
            native_owner_terminal: false,
            public_url: "https://relay.test".to_owned(),
            accounts: Default::default(),
            publishers_changed: Default::default(),
            root_sessions: Default::default(),
            root_scopes: Default::default(),
            empty_meta: crate::proxy::Proxy::empty_meta(),
            access_sessions: Default::default(),
            mailboxes: Default::default(),
            transfers: crate::tunnel::server::transfer::Transfers::default(),
            networks: crate::tunnel::server::network::Networks::default(),
            tools: std::sync::Arc::new(crate::tunnel::server::tools::ToolRegistry::default()),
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
        let ShellDispatch::Respond(response) = relay
            .host_shell("alice", &mut request, true, false, &None)
            .await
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
        let expected = json!({"jsonrpc": "2.0", "id": 7, "result": {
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
        assert_eq!(actual, expected);
    }
}

#[cfg(test)]
mod ttl_tests;
