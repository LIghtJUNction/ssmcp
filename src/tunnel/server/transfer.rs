//! Short-lived, single-file HTTP capabilities issued by an authenticated root shell.
mod jobs;
pub(super) fn receive_descriptor() -> Value {
    jobs::receive_descriptor()
}

pub(super) fn decorate_shell(tool: &mut Value) {
    let descriptor = receive_descriptor();
    tool["inputSchema"]["properties"]["file"] =
        descriptor["inputSchema"]["properties"]["file"].clone();
    tool["_meta"]["openai/fileParams"] = serde_json::json!(["file"]);
}

pub(super) fn shell_command(arguments: &Value) -> Result<String, Value> {
    let command = crate::shell_program::tool_command(arguments).map_err(tool_error)?;
    let Some(file) = arguments.get("file") else {
        return Ok(command.into_owned());
    };
    let (verb, rest) = command
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((command.trim(), ""));
    if verb != "receive_file" {
        return Err(tool_error("a file input requires a receive_file command"));
    }
    let mut input: Value = serde_json::from_str(rest.trim())
        .map_err(|_| tool_error("receive_file needs a JSON destination"))?;
    let object = input
        .as_object_mut()
        .ok_or_else(|| tool_error("receive_file needs a JSON object"))?;
    if object.insert("file".into(), file.clone()).is_some() {
        return Err(tool_error(
            "provide file either as a tool input or inside the command, not both",
        ));
    }
    Ok(format!("receive_file {input}"))
}

use std::{collections::HashMap, sync::Mutex, time::Duration};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::hosts::{output, tool_error};
use super::{Relay, Scope, public_response, same_origin, send_to_publisher};

const PUBLIC_PREFIX: &str = "/mcp/_transfer/";
const INTERNAL_PREFIX: &str = "/_/transfer";
const TTL: Duration = Duration::from_secs(900);
const JOB_LIMIT: Duration = Duration::from_secs(6 * 3600);
const MAX_TRANSFERS: usize = 4096;
const MAX_OWNER_TRANSFERS: usize = 64;
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024 * 1024;
const CONTROL_LIMIT: usize = 64 * 1024;

/// Set only after Relay::route has validated the exact MCP resource audience.
#[derive(Clone)]
pub(super) struct Audience(pub(super) String);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Upload,
    Download,
}

impl Direction {
    fn method(self) -> &'static str {
        match self {
            Self::Upload => "PUT",
            Self::Download => "GET",
        }
    }
    fn permission(self, overwrite: bool) -> &'static str {
        match self {
            Self::Download => "read",
            Self::Upload if overwrite => "write",
            Self::Upload => "create",
        }
    }

    fn allows(self, method: &Method) -> bool {
        method == Method::HEAD
            || method == Method::DELETE
            || (self == Self::Upload && method == Method::PUT)
            || (self == Self::Download && method == Method::GET)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    size: Option<u64>,
    sha256: Option<String>,
    overwrite: Option<bool>,
}

struct PreparedInput {
    device: String,
    path: String,
    display: String,
    overwrite: bool,
    body: Value,
}

fn bearer_value(value: &HeaderValue) -> Option<&str> {
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("Bearer").then_some(token)
}

fn safe_id(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_input(direction: Direction, input: &str) -> Result<PreparedInput, &'static str> {
    let input: Input =
        serde_json::from_str(input).map_err(|_| "provide valid JSON transfer arguments")?;
    let rest = input.path.strip_prefix("/_hosts/").ok_or(
        "upload/download require an absolute /_hosts/DEVICE/mounted/file path in the root shell",
    )?;
    let (device, tail) = rest
        .split_once('/')
        .ok_or("provide a native mounted file below /_hosts/DEVICE/")?;
    if !(device == super::DEFAULT_PUBLISHER || crate::config::valid_publisher(device))
        || tail.is_empty()
        || !tail.split('/').all(crate::config::native::valid_segment)
        || tail
            .split('/')
            .next()
            .is_some_and(|part| part.starts_with('_'))
    {
        return Err("invalid device or native file path");
    }
    let path = format!("/{tail}");
    let overwrite = input.overwrite.unwrap_or(false);
    let body = match direction {
        Direction::Upload => {
            let size = input.size.ok_or("upload requires size in bytes")?;
            if size > MAX_FILE_SIZE {
                return Err("transfer exceeds the 8 GiB file limit");
            }
            let sha = input
                .sha256
                .ok_or("upload requires a SHA-256 digest")?
                .to_ascii_lowercase();
            if !safe_id(&sha, 64) {
                return Err("sha256 must contain 64 hexadecimal digits");
            }
            json!({"action":"upload","path":path,"size":size,"sha256":sha,"overwrite":overwrite})
        }
        Direction::Download => {
            if input.size.is_some() || input.sha256.is_some() || input.overwrite.is_some() {
                return Err("download accepts only path");
            }
            json!({"action":"download","path":path})
        }
    };
    Ok(PreparedInput {
        device: device.to_owned(),
        path,
        display: input.path,
        overwrite,
        body,
    })
}

// The bearer is retained only in relay memory. It never travels in a URL, a
// publisher request, a log, or a serializable transfer response.
#[derive(Clone)]
struct Ticket {
    owner: String,
    bearer: HeaderValue,
    audience: String,
    client: String,
    device: String,
    path: String,
    direction: Direction,
    overwrite: bool,
    expires: Instant,
    upstream_id: Option<String>,
    publisher_session: Option<HeaderValue>,
    lan_v1: bool,
}

#[derive(Default)]
pub(super) struct Transfers {
    entries: Mutex<HashMap<String, Ticket>>,
    jobs: jobs::Jobs,
    policy: crate::daemon::TransferPolicy,
}

impl Transfers {
    pub(super) fn new(policy: crate::daemon::TransferPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    fn insert(&self, ticket: Ticket) -> Result<String, &'static str> {
        let mut nonce = [0u8; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "could not create transfer capability")?;
        let token = data_encoding::HEXLOWER.encode(&nonce);
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| "transfer registry unavailable")?;
        let now = Instant::now();
        entries.retain(|_, entry| entry.expires > now);
        if entries.len() >= MAX_TRANSFERS
            || entries
                .values()
                .filter(|entry| entry.owner == ticket.owner)
                .count()
                >= MAX_OWNER_TRANSFERS
        {
            return Err("too many active transfers; complete or cancel an existing transfer");
        }
        entries.insert(token.clone(), ticket);
        Ok(token)
    }

    fn get(&self, token: &str) -> Option<Ticket> {
        let mut entries = self.entries.lock().ok()?;
        let now = Instant::now();
        entries.retain(|_, entry| entry.expires > now);
        entries
            .get(token)
            .filter(|entry| entry.upstream_id.is_some())
            .cloned()
    }

    fn ready(&self, token: &str, id: String, session: HeaderValue, lan_v1: bool) -> bool {
        let Ok(mut entries) = self.entries.lock() else {
            return false;
        };
        let Some(entry) = entries
            .get_mut(token)
            .filter(|entry| entry.expires > Instant::now())
        else {
            return false;
        };
        entry.upstream_id = Some(id);
        entry.publisher_session = Some(session);
        entry.lan_v1 = lan_v1;
        true
    }

    fn remove(&self, token: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(token);
        }
    }
}

fn failure(status: StatusCode, message: &str) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        json!({"error":message}).to_string(),
    )
        .into_response()
}

pub(super) fn command(command: &str) -> Option<(&str, &str)> {
    let command = command.trim();
    let (verb, rest) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    matches!(verb, "upload" | "download" | "transfer" | "receive_file")
        .then_some((verb, rest.trim()))
}

pub(super) fn is_file_body(request: &Request) -> bool {
    matches!(*request.method(), Method::GET | Method::PUT)
        && request
            .uri()
            .path()
            .strip_prefix(INTERNAL_PREFIX)
            .and_then(|suffix| suffix.strip_prefix('/'))
            .is_some_and(|id| safe_id(id, 32))
}

pub(super) fn is_public_path(path: &str) -> bool {
    path == "/mcp/_transfer" || path.starts_with(PUBLIC_PREFIX)
}

impl Relay {
    pub(super) async fn issue_transfer(
        &self,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        verb: &str,
        input: &str,
        streaming: bool,
    ) -> Value {
        let direction = match verb {
            "upload" => Direction::Upload,
            "download" => Direction::Download,
            _ => return tool_error("unknown transfer command"),
        };
        let input = match parse_input(direction, input) {
            Ok(input) => input,
            Err(error) => return tool_error(error),
        };
        let client = data_encoding::HEXLOWER
            .encode(digest::digest(&digest::SHA256, bearer.as_bytes()).as_ref());
        if self.meter.is_some()
            && let Err(error) = self
                .transfer_access_check(
                    key,
                    bearer,
                    &client,
                    &input.device,
                    &input.path,
                    direction.permission(input.overwrite),
                )
                .await
        {
            return error;
        }
        let Some(peer) = self.wait_for_named_publisher(key, &input.device).await else {
            return tool_error("Device is offline or unavailable");
        };
        let Some(publisher_session) = peer.tunnel() else {
            return tool_error("Device is offline or unavailable");
        };
        if streaming && !peer.streaming.load(std::sync::atomic::Ordering::Acquire) {
            return tool_error("Publisher changed during stream negotiation");
        }
        let ticket = Ticket {
            owner: key.to_owned(),
            bearer: bearer.clone(),
            audience: audience.to_owned(),
            client,
            device: input.device,
            path: input.path,
            direction,
            overwrite: input.overwrite,
            expires: Instant::now() + if streaming { JOB_LIMIT } else { TTL },
            upstream_id: None,
            publisher_session: None,
            lan_v1: false,
        };
        let token = match self.transfers.insert(ticket) {
            Ok(token) => token,
            Err(error) => return tool_error(error),
        };
        let mut builder = Request::builder();
        if streaming {
            builder = builder
                .header("x-ssmcp-stream-sha256", "v1")
                .header("x-ssmcp-job-ttl-seconds", JOB_LIMIT.as_secs());
        }
        let request = builder
            .method(Method::POST)
            .uri(INTERNAL_PREFIX)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(input.body.to_string()))
            .expect("static transfer request");
        let result = async {
            let response = send_to_publisher(&peer, request).await
                .map_err(|_| "Device transfer service unavailable".to_owned())?;
            let status = response.status();
            let bytes = to_bytes(response.into_body(), CONTROL_LIMIT).await
                .map_err(|_| "Invalid device transfer response".to_owned())?;
            let receipt: Value = serde_json::from_slice(&bytes)
                .map_err(|_| "Device does not support file transfers; upgrade its publisher".to_owned())?;
            if !status.is_success() {
                return Err(receipt["error"].as_str().unwrap_or("Device rejected transfer").to_owned());
            }
            let id = receipt["id"].as_str().filter(|id| safe_id(id, 32))
                .ok_or_else(|| "Invalid device transfer identifier".to_owned())?;
            let size = receipt["size"].as_u64().filter(|size| *size <= MAX_FILE_SIZE)
                .ok_or_else(|| "Invalid device transfer size".to_owned())?;
            let sha = receipt["sha256"].as_str().filter(|sha| safe_id(sha, 64))
                .ok_or_else(|| "Invalid device transfer digest".to_owned())?;
            if (receipt["stream_sha256"] == true) != streaming
                || (streaming && sha != jobs::PENDING_SHA)
                || receipt["status"] != "ready" || receipt["offset"] != 0
                || (direction == Direction::Upload
                    && (receipt["size"] != input.body["size"] || receipt["sha256"] != input.body["sha256"]))
            {
                return Err("Invalid device transfer receipt".to_owned());
            }
            if !self.transfers.ready(&token, id.to_owned(), publisher_session, receipt["lan_v1"] == true) {
                return Err("Transfer expired while preparing; request a new transfer".to_owned());
            }
            let remaining = self.transfers.get(&token).map(|ticket|
                ticket.expires.saturating_duration_since(Instant::now()).as_secs()
            ).unwrap_or(0);
            let mut result = json!({
                "status":"ready",
                "path":input.display,
                "url":format!("{}{PUBLIC_PREFIX}{token}", self.public_url),
                "method":direction.method(),
                "size":size,
                "sha256":sha,
                "offset":0,
                "expires_in":remaining,
                "headers":{},
                "status_method":"HEAD",
                "cancel_method":"DELETE",
            });
            if bearer_value(bearer).is_some_and(|value| value.starts_with("wag-oauth1.")) {
                result["requires_authorization"] = json!(true);
            }
            if direction == Direction::Upload {
                result["headers"] = json!({"Content-Type":"application/octet-stream","Upload-Offset":"0"});
                result["resume"] = json!({
                    "offset_header":"Upload-Offset",
                    "length_header":"Content-Length",
                    "note":"HEAD reports the accepted offset; Content-Length is the size of this request body."
                });
            } else {
                result["range"] = json!("bytes");
            }
            Ok(output(result))
        }.await;
        match result {
            Ok(result) => result,
            Err(error) => {
                self.transfers.remove(&token);
                tool_error(&error)
            }
        }
    }

    pub(super) async fn serve_transfer(&self, request: Request) -> Response {
        if request.uri().query().is_some() || !same_origin(request.headers()) {
            return failure(StatusCode::FORBIDDEN, "Invalid transfer request");
        }
        let Some(token) = request
            .uri()
            .path()
            .strip_prefix(PUBLIC_PREFIX)
            .filter(|token| safe_id(token, 64))
            .map(str::to_owned)
        else {
            return failure(StatusCode::NOT_FOUND, "Transfer unavailable or expired");
        };
        let Some(ticket) = self.transfers.get(&token) else {
            return failure(StatusCode::NOT_FOUND, "Transfer unavailable or expired");
        };
        // A workload transfer stays bound to the agent credential that created it.
        if let Some(expected) =
            bearer_value(&ticket.bearer).filter(|value| value.starts_with("wag-oauth1."))
        {
            let mut presented = request.headers().get_all(header::AUTHORIZATION).iter();
            if presented.next().and_then(bearer_value) != Some(expected)
                || presented.next().is_some()
            {
                return failure(
                    StatusCode::UNAUTHORIZED,
                    "This workload transfer requires its issuing credential",
                );
            }
        }
        // POST negotiates one range. Only the job runner can attach this
        // extension. Public upload and download URLs never accept LAN commands.
        let lan = request.method() == Method::POST
            && ticket.lan_v1
            && request.extensions().get::<jobs::LanControl>().is_some();
        if !lan && !ticket.direction.allows(request.method()) {
            return failure(
                StatusCode::METHOD_NOT_ALLOWED,
                "Method not allowed for this transfer",
            );
        }
        let mut auth_headers = HeaderMap::new();
        auth_headers.insert(header::AUTHORIZATION, ticket.bearer.clone());
        if self
            .credentials
            .bearer(&auth_headers, Scope::Mcp, &ticket.audience)
            .is_none_or(|identity| identity.key() != ticket.owner)
        {
            self.transfers.remove(&token);
            return failure(
                StatusCode::UNAUTHORIZED,
                "Transfer authorization expired or was revoked",
            );
        }
        let billing = self
            .meter
            .as_ref()
            .map(|meter| (meter, ticket.bearer.clone()));
        if let Some((meter, bearer)) = &billing {
            if let Err(status) = meter.reserve(bearer, true, 0).await {
                return failure(status, "Transfer authorization or quota unavailable");
            }
            if let Err(error) = self
                .transfer_access_check(
                    &ticket.owner,
                    bearer,
                    &ticket.client,
                    &ticket.device,
                    &ticket.path,
                    ticket.direction.permission(ticket.overwrite),
                )
                .await
            {
                return public_response(
                    (
                        StatusCode::FORBIDDEN,
                        [(header::CONTENT_TYPE, "application/json")],
                        error.to_string(),
                    )
                        .into_response(),
                    billing,
                )
                .await;
            }
        }
        let Some(peer) = self
            .wait_for_named_publisher(&ticket.owner, &ticket.device)
            .await
        else {
            return failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "Device is offline or unavailable",
            );
        };
        if ticket
            .publisher_session
            .as_ref()
            .is_none_or(|session| !peer.accepts(session))
        {
            return failure(
                StatusCode::CONFLICT,
                "Publisher changed; request a new transfer",
            );
        }
        let method = request.method().clone();
        let (parts, mut body) = request.into_parts();
        if let Some((meter, bearer)) = &billing {
            body = match meter.body(body, bearer.clone(), true).await {
                Ok(body) => body,
                Err(status) => return failure(status, "Upload body unavailable"),
            };
        }
        let id = ticket.upstream_id.as_ref().expect("ready ticket");
        let mut forwarded = Request::builder()
            .method(method.clone())
            .uri(format!("{INTERNAL_PREFIX}/{id}"))
            .body(body)
            .expect("validated transfer identifier");
        for name in [
            header::CONTENT_LENGTH,
            header::CONTENT_TYPE,
            header::CONTENT_ENCODING,
            header::RANGE,
            header::IF_RANGE,
            header::IF_MATCH,
            axum::http::HeaderName::from_static("upload-offset"),
        ] {
            for value in parts.headers.get_all(&name) {
                forwarded.headers_mut().append(name.clone(), value.clone());
            }
        }
        // Only internal jobs carry this extension. A public HTTP client cannot
        // switch a ticket into deferred verification or supply a final digest.
        if let Some(wire) = parts.extensions.get::<crate::tunnel::WireStats>() {
            forwarded.extensions_mut().insert(wire.clone());
            if let Some(sha) = parts.headers.get("x-ssmcp-final-sha256") {
                forwarded
                    .headers_mut()
                    .insert("x-ssmcp-final-sha256", sha.clone());
            }
        }
        match send_to_publisher(&peer, forwarded).await {
            Ok(response) => {
                if method == Method::DELETE && response.status().is_success() {
                    self.transfers.remove(&token);
                }
                public_response(response, billing).await
            }
            Err(status) => failure(
                status,
                "Device transfer failed; inspect HEAD before retrying",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(owner: &str) -> Ticket {
        Ticket {
            owner: owner.into(),
            bearer: HeaderValue::from_static("Bearer private-credential"),
            audience: "https://receiver.example/mcp".into(),
            client: "client".into(),
            device: "light".into(),
            path: "/files/movie.bin".into(),
            direction: Direction::Upload,
            overwrite: false,
            expires: Instant::now() + TTL,
            upstream_id: None,
            publisher_session: None,
            lan_v1: false,
        }
    }

    #[test]
    fn transfer_paths_are_explicit_own_device_native_paths() {
        let valid = parse_input(
            Direction::Download,
            r#"{"path":"/_hosts/light/files/视频 clip.mp4"}"#,
        )
        .unwrap();
        assert_eq!(valid.device, "light");
        assert_eq!(valid.path, "/files/视频 clip.mp4");
        for path in [
            "/files/movie",
            "movie",
            "/_users/alice/files/movie",
            "/_hosts/light",
            "/_hosts/light/",
            "/_hosts/light/files/../secret",
            "/_hosts/light/files//secret",
            "/_hosts/light/_/transfer",
            "/_hosts/light/files/.ssmcp-edit-secret",
            "/_hosts/light/files/a\\b",
        ] {
            assert!(
                parse_input(Direction::Download, &json!({"path":path}).to_string()).is_err(),
                "{path}"
            );
        }
        assert!(!is_public_path("/mcp/_transfer-other"));
        assert!(is_public_path("/mcp/_transfer"));
    }

    #[test]
    fn upload_requires_exact_size_digest_and_known_fields() {
        let input = json!({"path":"/_hosts/light/files/a","size":0,"sha256":"a".repeat(64)});
        assert!(parse_input(Direction::Upload, &input.to_string()).is_ok());
        for bad in [
            json!({"path":"/_hosts/light/files/a","sha256":"a".repeat(64)}),
            json!({"path":"/_hosts/light/files/a","size":1,"sha256":"a"}),
            json!({"path":"/_hosts/light/files/a","size":MAX_FILE_SIZE+1,"sha256":"a".repeat(64)}),
            json!({"path":"/_hosts/light/files/a","size":1,"sha256":"a".repeat(64),"url":"http://localhost"}),
        ] {
            assert!(parse_input(Direction::Upload, &bad.to_string()).is_err());
        }
        assert!(parse_input(Direction::Download, &input.to_string()).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn capabilities_expire_and_pending_entries_are_not_usable() {
        let transfers = Transfers::default();
        let token = transfers.insert(ticket("owner")).unwrap();
        assert!(safe_id(&token, 64));
        assert!(transfers.get(&token).is_none());
        assert!(transfers.ready(
            &token,
            "a".repeat(32),
            HeaderValue::from_static("publisher"),
            false
        ));
        assert!(transfers.get(&token).is_some());
        tokio::time::advance(TTL).await;
        assert!(transfers.get(&token).is_none());
        assert!(!transfers.ready(
            &token,
            "b".repeat(32),
            HeaderValue::from_static("publisher"),
            false
        ));
    }

    #[test]
    fn registry_bounds_each_owner_and_cancel_removes_only_that_ticket() {
        let transfers = Transfers::default();
        let first = transfers.insert(ticket("owner")).unwrap();
        for _ in 1..MAX_OWNER_TRANSFERS {
            transfers.insert(ticket("owner")).unwrap();
        }
        assert!(transfers.insert(ticket("owner")).is_err());
        assert!(transfers.insert(ticket("other")).is_ok());
        transfers.remove(&first);
        assert!(transfers.insert(ticket("owner")).is_ok());
    }

    fn test_relay() -> Relay {
        Relay {
            credentials: crate::tunnel::auth::Credentials::OAuth(ring::hmac::Key::new(
                ring::hmac::HMAC_SHA256,
                b"transfer-test-signing-key",
            )),
            meter: None,
            public_url: "https://receiver.example".into(),
            accounts: Mutex::new(std::collections::BTreeMap::new()),
            publishers_changed: tokio::sync::Notify::new(),
            root_sessions: Mutex::new(HashMap::new()),
            root_scopes: Default::default(),
            empty_meta: crate::proxy::Proxy::empty_meta(),
            access_sessions: super::super::access::AccessSessions::default(),
            transfers: Transfers::default(),
            networks: crate::tunnel::server::network::Networks::default(),
        }
    }

    fn signed_bearer(resource: &str, scope: &str, seconds: u64) -> HeaderValue {
        let audience = data_encoding::BASE64URL_NOPAD
            .encode(digest::digest(&digest::SHA256, resource.as_bytes()).as_ref());
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + seconds;
        let payload = format!("gh-oauth1.42~{scope}~{audience}.{expires}");
        let signature = ring::hmac::sign(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, b"transfer-test-signing-key"),
            payload.as_bytes(),
        );
        format!(
            "Bearer {payload}.{}",
            data_encoding::BASE64URL_NOPAD.encode(signature.as_ref())
        )
        .parse()
        .unwrap()
    }

    #[tokio::test]
    async fn every_http_request_rechecks_the_original_authorization() {
        for (audience, scope, seconds, owner) in [
            ("https://receiver.example/mcp", "mcp", 0, "github:github-42"),
            (
                "https://receiver.example/mcp/other",
                "mcp",
                600,
                "github:github-42",
            ),
            (
                "https://receiver.example/mcp",
                "publish",
                600,
                "github:github-42",
            ),
            (
                "https://receiver.example/mcp",
                "mcp",
                600,
                "github:github-99",
            ),
        ] {
            let relay = test_relay();
            let mut entry = ticket(owner);
            entry.bearer = signed_bearer(audience, scope, seconds);
            let token = relay.transfers.insert(entry).unwrap();
            relay.transfers.ready(
                &token,
                "a".repeat(32),
                HeaderValue::from_static("publisher"),
                false,
            );
            let response = relay
                .serve_transfer(
                    Request::builder()
                        .method(Method::HEAD)
                        .uri(format!("{PUBLIC_PREFIX}{token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(relay.transfers.get(&token).is_none());
        }
    }

    #[tokio::test]
    async fn capability_origin_and_url_cannot_be_repurposed() {
        let relay = test_relay();
        let mut entry = ticket("github:github-42");
        entry.bearer = signed_bearer("https://receiver.example/mcp", "mcp", 600);
        let token = relay.transfers.insert(entry).unwrap();
        relay.transfers.ready(
            &token,
            "a".repeat(32),
            HeaderValue::from_static("publisher"),
            true,
        );
        let external = Request::builder()
            .method(Method::POST)
            .uri(format!("{PUBLIC_PREFIX}{token}"))
            .body(Body::from(r#"{"op":"offer","offset":0,"length":1}"#))
            .unwrap();
        assert_eq!(
            relay.serve_transfer(external).await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        for request in [
            Request::builder()
                .method(Method::HEAD)
                .uri(format!("{PUBLIC_PREFIX}{token}?path=/other"))
                .body(Body::empty())
                .unwrap(),
            Request::builder()
                .method(Method::HEAD)
                .uri(format!("{PUBLIC_PREFIX}{token}"))
                .header(header::HOST, "receiver.example")
                .header(header::ORIGIN, "https://attacker.example")
                .body(Body::empty())
                .unwrap(),
        ] {
            assert_eq!(
                relay.serve_transfer(request).await.status(),
                StatusCode::FORBIDDEN
            );
        }
        let wrong = relay
            .serve_transfer(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("{PUBLIC_PREFIX}{token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(wrong.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn capability_methods_cannot_change_direction() {
        assert!(Direction::Upload.allows(&Method::PUT));
        assert!(!Direction::Upload.allows(&Method::GET));
        assert!(Direction::Download.allows(&Method::GET));
        assert!(!Direction::Download.allows(&Method::PUT));
        for direction in [Direction::Upload, Direction::Download] {
            assert!(direction.allows(&Method::HEAD));
            assert!(direction.allows(&Method::DELETE));
            assert!(!direction.allows(&Method::POST));
        }
        assert!(command("resume ctx upload {}").is_none());
        assert_eq!(command("upload {}"), Some(("upload", "{}")));
    }
}
