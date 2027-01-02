//! Device copies. The relay authorizes each range and coordinates LAN or tunneled delivery.
use crate::sync::MutexExt;
mod receive;
#[derive(Clone)]
pub(super) struct LanControl;

pub(super) fn receive_descriptor() -> Value {
    receive::descriptor()
}
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

use super::*;

const MAX_JOBS: usize = 1024;
const MAX_OWNER_JOBS: usize = 64;
#[cfg(test)]
const SEGMENT_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const PENDING_SHA: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
const RETRY_DELAYS: [u64; 6] = [1, 2, 4, 8, 16, 30];

// Target a short interval between committed offsets. Only the range grows;
// bodies still stream through bounded tunnel buffers, one PUT at a time.
fn next_segment(current: u64, elapsed: Duration) -> u64 {
    if elapsed < Duration::from_millis(750) {
        (current * 2).min(32 << 20)
    } else if elapsed > Duration::from_secs(3) {
        (current / 2).max(1 << 20)
    } else {
        current
    }
}

const BUSY_RETRIES: usize = 20;
const BUSY_DELAY: Duration = Duration::from_millis(100);
const MAX_PATH_BYTES: usize = 4096;
const REQUEST_IDLE: Duration = Duration::from_secs(20);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const INLINE_WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Jobs(Mutex<HashMap<String, Arc<Job>>>);

struct Job {
    id: String,
    owner: String,
    client: String,
    // This field deliberately has no Debug/Serialize implementation.
    bearer: HeaderValue,
    audience: String,
    source: String,
    destination: String,
    overwrite: bool,
    created: Instant,
    expires: Instant,
    cancel: CancellationToken,
    streaming: bool,
    wire: crate::tunnel::WireStats,
    retry_now: tokio::sync::Notify,
    settled: tokio::sync::Notify,
    sent: AtomicU64,
    received: AtomicU64,
    import: Option<receive::Import>,
    state: Mutex<State>,
}

#[derive(Default)]
struct LanState {
    disabled: bool,
    pending: Option<(u64, u64)>,
    bytes: u64,
}

impl State {
    fn confirm_lan(&mut self, job: &Job, offset: u64) -> Result<(), Failure> {
        if let Some((start, end)) = self.lan.pending.take() {
            if !(start..=end).contains(&offset) {
                return Err(Failure::terminal("Invalid LAN offset"));
            }
            self.lan.bytes += offset - start;
            job.sent.fetch_add(offset - start, Ordering::Relaxed);
        }
        self.offset = offset;
        Ok(())
    }
}

struct State {
    lan: LanState,
    status: &'static str,
    active: bool,
    size: Option<u64>,
    sha256: Option<String>,
    segment: u64,
    retries: u32,
    retry_at: Option<Instant>,
    // Only a destination receipt or HEAD may advance this value.
    offset: u64,
    download: Option<String>,
    upload: Option<String>,
    error: Option<String>,
    spool: Option<Arc<receive::Spool>>,
    import_permit: Option<Arc<receive::Reservation>>,
}

impl Job {
    fn receipt(&self) -> Value {
        let state = self.state.lock_unpoisoned();
        json!({
            "id": self.id,
            "source": self.source,
            "kind": if self.import.is_some() {"receive_file"} else {"device_transfer"},
            "received_bytes": self.received.load(Ordering::Relaxed),
            "source_verified": self.import.as_ref().map(|source| source.expected_sha256.as_ref().is_some_and(|expected|state.sha256.as_ref()==Some(expected))),
            "destination": self.destination,
            "overwrite": self.overwrite,
            "status": state.status,
            "size": state.size,
            "sha256": state.sha256,
            "offset": state.offset,
            "stream_sha256": self.streaming,
            "segment_bytes": state.segment,
            "retry_count": state.retries,
            "retry_in_ms": state.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_millis() as u64),
            "wire": self.wire.snapshot(),
            "lan_bytes": state.lan.bytes,
            "transport": if state.lan.bytes==0 {"relay"} else if state.lan.bytes==state.offset {"lan"} else {"mixed"},
            "transferred_bytes": self.sent.load(Ordering::Relaxed),
            "error": state.error,
            "expires_in": self.expires.saturating_duration_since(Instant::now()).as_secs(),
        })
    }

    fn tickets(&self) -> (Option<String>, Option<String>) {
        let state = self.state.lock_unpoisoned();
        (state.download.clone(), state.upload.clone())
    }

    fn metadata(&self) -> (u64, String) {
        let state = self.state.lock_unpoisoned();
        (
            state.size.expect("prepared source"),
            state.sha256.clone().unwrap_or_else(|| {
                assert!(self.streaming);
                PENDING_SHA.to_owned()
            }),
        )
    }

    fn finish(&self, status: &'static str, error: Option<String>) {
        let mut state = self.state.lock_unpoisoned();
        state.status = status;
        state.retry_at = None;
        state.error = error;
        state.active = false;
        if matches!(status, "complete" | "cancelled" | "failed") {
            // Publishing a terminal receipt also releases import capacity.
            // In-flight block IO keeps its own Spool/Reservation Arc.
            state.spool = None;
            state.import_permit = None;
        }
        if status == "complete" {
            state.offset = state.size.expect("completed source");
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyInput {
    source: String,
    destination: String,
    #[serde(default)]
    overwrite: bool,
}

fn parse_copy(input: &str) -> Result<CopyInput, &'static str> {
    let input = input.trim();
    let args: CopyInput = if input.starts_with('{') {
        serde_json::from_str(input)
            .map_err(|_| "provide source, destination and optional overwrite as JSON")?
    } else {
        let mut rest = input;
        let mut overwrite = false;
        while rest.starts_with('-') {
            let (flag, tail) = crate::shell_program::split_token(rest)?;
            match flag {
                "-f" | "--force" | "--overwrite" => overwrite = true,
                "--" => {
                    rest = tail;
                    break;
                }
                _ => {
                    return Err(
                        "usage: scp [-f] SOURCE DESTINATION (or transfer SOURCE DESTINATION)",
                    );
                }
            }
            rest = tail;
        }
        let (raw_src, after_src) = crate::shell_program::split_token(rest)?;
        if raw_src.is_empty() {
            return Err(
                "usage: scp [-f] SOURCE DESTINATION (e.g. scp light:/files/a dmit:/files/a)",
            );
        }
        let (raw_dst, trailing) = crate::shell_program::split_token(after_src)?;
        if raw_dst.is_empty() {
            return Err("provide both source and destination paths");
        }
        if !trailing.is_empty() {
            return Err("unexpected extra arguments; quote paths containing spaces or use JSON");
        }
        CopyInput {
            source: crate::shell_program::unquote_path(raw_src)?.into_owned(),
            destination: crate::shell_program::unquote_path(raw_dst)?.into_owned(),
            overwrite,
        }
    };
    if args.source.len() > MAX_PATH_BYTES || args.destination.len() > MAX_PATH_BYTES {
        return Err("transfer path is too long");
    }
    let source = parse_input(
        Direction::Download,
        &json!({"path":args.source}).to_string(),
    )?;
    let destination = parse_input(
        Direction::Download,
        &json!({"path":args.destination}).to_string(),
    )?;
    if source.device == destination.device && source.path == destination.path {
        return Err("source and destination must be different files");
    }
    Ok(args)
}

#[derive(Debug)]
pub(super) struct Failure {
    pub(super) message: String,
    retryable: bool,
}

impl Failure {
    pub(super) fn terminal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
    pub(super) fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }
}

fn message(value: &Value) -> String {
    value["error"]
        .as_str()
        .or_else(|| value["content"][0]["text"].as_str())
        .unwrap_or("Device rejected transfer")
        .chars()
        .take(1024)
        .collect()
}

async fn response_error(response: Response, operation: &str) -> Failure {
    let status = response.status();
    let detail = match control_bytes(response.into_body(), CONTROL_LIMIT).await {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .map(|value| message(&value)),
        Err(_) => None,
    }
    .unwrap_or_else(|| "No valid device receipt".to_owned());
    Failure {
        message: format!("{operation}: HTTP {status}: {detail}"),
        retryable: status.is_server_error()
            || status == StatusCode::REQUEST_TIMEOUT
            || status == StatusCode::TOO_MANY_REQUESTS,
    }
}

async fn control_bytes(body: Body, limit: usize) -> Result<axum::body::Bytes, Failure> {
    tokio::time::timeout(REQUEST_IDLE, to_bytes(body, limit))
        .await
        .map_err(|_| Failure::retry("Device receipt timed out"))?
        .map_err(|_| Failure::retry("Device receipt invalid or interrupted"))
}

fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

enum Destination {
    Partial(u64),
    Complete,
}

enum Cancelled {
    Incomplete,
    Complete,
}

impl Relay {
    pub(in crate::tunnel::server) async fn transfer_command(
        self: &Arc<Self>,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        verb: &str,
        input: &str,
    ) -> Value {
        if verb == "receive_file" {
            return match serde_json::from_str(input) {
                Ok(input) => self.receive_file(key, bearer, audience, input).await,
                Err(_) => tool_error("receive_file requires JSON file and destination arguments"),
            };
        }
        if verb != "transfer" {
            return self
                .issue_transfer(key, bearer, audience, verb, input, false)
                .await;
        }
        let client = data_encoding::HEXLOWER
            .encode(digest::digest(&digest::SHA256, bearer.as_bytes()).as_ref());
        let (action, argument) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
        if matches!(action, "help" | "-h" | "--help" | "") {
            return json!({"content":[{"type":"text","text":crate::shell_program::HELP_SSH}]});
        }
        if matches!(action, "list" | "status" | "resume" | "cancel") {
            let argument = argument.trim();
            let job = {
                let mut jobs = self.transfers.jobs.0.lock_unpoisoned();
                jobs.retain(|_, job| job.expires > Instant::now());
                if action == "list" {
                    if !argument.is_empty() {
                        return tool_error("usage: transfer list");
                    }
                    let mut own: Vec<_> = jobs
                        .values()
                        .filter(|job| job.owner == key && job.client == client)
                        .collect();
                    own.sort_by_key(|job| std::cmp::Reverse(job.created));
                    return output(
                        json!({"transfers":own.into_iter().map(|job| job.receipt()).collect::<Vec<_>>()}),
                    );
                }
                let Some(job) = jobs
                    .get(argument)
                    .filter(|job| job.owner == key && job.client == client)
                    .cloned()
                else {
                    return tool_error("Transfer job unavailable or expired for this client");
                };
                job
            };
            if action == "status" {
                return output(job.receipt());
            }
            let launch = {
                let mut state = job.state.lock_unpoisoned();
                if matches!(state.status, "complete" | "cancelled") {
                    false
                } else if action == "cancel" {
                    job.cancel.cancel();
                    state.status = "cancelling";
                    let launch = !state.active;
                    state.active = true;
                    launch
                } else if state.active {
                    if state.retry_at.is_some() {
                        job.retry_now.notify_one();
                    }
                    false
                } else if state.status != "paused" || job.cancel.is_cancelled() {
                    return tool_error(
                        "Only a paused transfer without a pending cancellation can resume; start a new job otherwise",
                    );
                } else {
                    state.active = true;
                    state.status = "running";
                    state.error = None;
                    true
                }
            };
            if launch {
                let notified = job.settled.notified();
                self.launch_copy(job.clone());
                if action == "resume" {
                    let _ = tokio::time::timeout(INLINE_WAIT, notified).await;
                }
            }
            return output(job.receipt());
        }
        let args = match parse_copy(input) {
            Ok(args) => args,
            Err(error) => return tool_error(error),
        };
        let mut nonce = [0u8; 16];
        if SystemRandom::new().fill(&mut nonce).is_err() {
            return tool_error("Could not create transfer job");
        }
        // Capability is scoped to a publisher session. Recheck it on each
        // preparation in case one end has been replaced in the meantime.
        let streaming = self.transfers.policy.streaming_sha256 && {
            let accounts = self.accounts.lock_unpoisoned();
            [&args.source, &args.destination].into_iter().all(|path| {
                let name = super::parse_transfer_target(path)
                    .map(|(_, device, _)| device)
                    .expect("validated device");
                accounts
                    .get(key)
                    .and_then(|p| p.get(name))
                    .and_then(|peer| peer.upgrade())
                    .is_some_and(|peer| peer.streaming.load(Ordering::Acquire))
            })
        };
        let now = Instant::now();
        let job = Arc::new(Job {
            id: data_encoding::HEXLOWER.encode(&nonce),
            owner: key.to_owned(),
            client,
            bearer: bearer.clone(),
            audience: audience.to_owned(),
            source: args.source,
            destination: args.destination,
            overwrite: args.overwrite,
            created: now,
            streaming,
            expires: now + if streaming { JOB_LIMIT } else { TTL },
            cancel: CancellationToken::new(),
            retry_now: tokio::sync::Notify::new(),
            settled: tokio::sync::Notify::new(),
            wire: crate::tunnel::WireStats::default(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            import: None,
            state: Mutex::new(State {
                lan: LanState::default(),
                status: "preparing",
                active: true,
                size: None,
                sha256: None,
                retries: 0,
                retry_at: None,
                segment: self.transfers.policy.segment_bytes(),
                offset: 0,
                download: None,
                upload: None,
                error: None,
                spool: None,
                import_permit: None,
            }),
        });
        {
            let mut jobs = self.transfers.jobs.0.lock_unpoisoned();
            jobs.retain(|_, job| job.expires > now);
            // Terminal receipts may be evicted under pressure; active and paused jobs never are.
            while jobs.len() >= MAX_JOBS
                || jobs.values().filter(|job| job.owner == key).count() >= MAX_OWNER_JOBS
            {
                let own_full =
                    jobs.values().filter(|job| job.owner == key).count() >= MAX_OWNER_JOBS;
                let oldest = jobs
                    .values()
                    .filter(|job| !own_full || job.owner == key)
                    .filter(|job| {
                        let state = job.state.lock_unpoisoned();
                        !state.active && matches!(state.status, "complete" | "failed" | "cancelled")
                    })
                    .min_by_key(|job| job.created)
                    .map(|job| job.id.clone());
                let Some(oldest) = oldest else {
                    return tool_error(
                        "Too many transfer jobs; finish or cancel an existing transfer",
                    );
                };
                jobs.remove(&oldest);
            }
            jobs.insert(job.id.clone(), job.clone());
        }
        // Wait briefly for fast/small transfers to settle in a single round-trip;
        // larger or stalled transfers still return an active receipt after INLINE_WAIT.
        let notified = job.settled.notified();
        self.launch_copy(job.clone());
        let _ = tokio::time::timeout(INLINE_WAIT, notified).await;
        output(job.receipt())
    }

    fn launch_copy(self: &Arc<Self>, job: Arc<Job>) {
        let relay = self.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout_at(job.expires, relay.copy_with_retries(&job))
                .await
                .unwrap_or_else(|_| {
                    Err(Failure::terminal("Transfer job expired; start a new job"))
                });
            if tokio::time::timeout(CLEANUP_TIMEOUT, relay.finish_copy(&job, result))
                .await
                .is_err()
            {
                let mut state = job.state.lock_unpoisoned();
                // A final receipt may already have confirmed publication before
                // ticket cleanup stalled. Never downgrade that evidence.
                if !matches!(state.status, "complete" | "cancelled") {
                    state.status = "failed";
                    state.error = Some("Transfer cleanup timed out; publication/cancellation could not be confirmed. Retry transfer cancel before expiry".to_owned());
                }
                state.active = false;
            }
            let mut state = job.state.lock_unpoisoned();
            if state.status != "paused" {
                state.spool = None;
                state.import_permit = None;
            }
            drop(state);
            job.settled.notify_waiters();
        });
    }

    async fn put_upload_chunk(
        &self,
        job: &Job,
        token: &str,
        count: u64,
        offset: u64,
        body: Body,
    ) -> Result<Response, Failure> {
        let response = self
            .job_request(
                job,
                token,
                Method::PUT,
                &[
                    ("content-length", count.to_string()),
                    ("upload-offset", offset.to_string()),
                    ("content-type", "application/octet-stream".to_owned()),
                ],
                body,
            )
            .await;
        if !response.status().is_success() {
            let mut failure = response_error(response, "Destination write").await;
            // A body can end prematurely when a tunnel drops. The retained
            // publisher offset, not this HTTP response, governs its retry.
            if failure.message.contains("stream")
                || failure.message.contains("body")
                || failure.message.contains("interrupted")
            {
                failure.retryable = true;
            }
            return Err(failure);
        }
        Ok(response)
    }

    async fn job_request(
        &self,
        job: &Job,
        token: &str,
        method: Method,
        headers: &[(&str, String)],
        body: Body,
    ) -> Response {
        let upload = method == Method::PUT;
        let mut request = Request::builder()
            .extension(job.wire.clone())
            .method(method)
            .uri(format!("{PUBLIC_PREFIX}{token}"))
            .header(header::AUTHORIZATION, job.bearer.clone());
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let response = self.serve_transfer(
            request
                .body(body)
                .expect("validated internal transfer request"),
        );
        let timed_out = || {
            failure(
                StatusCode::REQUEST_TIMEOUT,
                "Device transfer request made no progress for 20 seconds; resume to inspect its offset",
            )
        };
        if !upload {
            return tokio::time::timeout(REQUEST_IDLE, response)
                .await
                .unwrap_or_else(|_| timed_out());
        }
        // PUT returns headers after consuming its body. Limit inactivity, not
        // total transfer time, so a slow but advancing stream can keep running.
        tokio::pin!(response);
        let mut sent = job.sent.load(Ordering::Relaxed);
        let mut advanced = Instant::now();
        loop {
            tokio::select! {
                response = &mut response => return response,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {
                    let current = job.sent.load(Ordering::Relaxed);
                    if current != sent {
                        sent = current;
                        advanced = Instant::now();
                    } else if advanced.elapsed() >= REQUEST_IDLE {
                        return timed_out();
                    }
                }
            }
        }
    }

    async fn prepare_copy_ticket(
        &self,
        job: &Job,
        verb: &str,
        input: Value,
    ) -> Result<(String, u64, String), Failure> {
        let result = self
            .prepare_transfer(
                &job.owner,
                &job.bearer,
                &job.audience,
                verb,
                &input.to_string(),
                job.streaming,
            )
            .await
            .map_err(|error| {
                let mut failure = match error {
                    PreparationError::Authorization(error) => Failure {
                        message: message(&error.response),
                        retryable: error.retryable,
                    },
                    PreparationError::Transfer(failure) => failure,
                };
                failure.message = format!("{verb} preparation: {}", failure.message);
                failure
            })?;
        let receipt = &result["structuredContent"];
        let prefix = format!("{}{PUBLIC_PREFIX}", self.public_url);
        let token = receipt["url"]
            .as_str()
            .and_then(|url| url.strip_prefix(&prefix))
            .filter(|token| safe_id(token, 64));
        match (token, receipt["size"].as_u64(), receipt["sha256"].as_str()) {
            (Some(token), Some(size), Some(sha)) => Ok((token.to_owned(), size, sha.to_owned())),
            _ => Err(Failure::terminal(format!(
                "{verb} preparation: {}",
                message(&result)
            ))),
        }
    }

    async fn destination_head(&self, job: &Job, token: &str) -> Result<Destination, Failure> {
        let (size, sha) = job.metadata();
        for attempt in 0..=BUSY_RETRIES {
            let response = self
                .job_request(job, token, Method::HEAD, &[], Body::empty())
                .await;
            if response.status() == StatusCode::CONFLICT {
                let failure = response_error(response, "Destination status").await;
                if failure.message.contains("Publisher changed") {
                    return Err(failure);
                }
                if attempt == BUSY_RETRIES {
                    return Err(Failure::retry(failure.message));
                }
                tokio::time::sleep(BUSY_DELAY).await;
                continue;
            }
            if !response.status().is_success() {
                return Err(response_error(response, "Destination status").await);
            }
            let headers = response.headers();
            let offset = number(headers, "upload-offset")
                .filter(|offset| *offset <= size)
                .ok_or_else(|| Failure::terminal("Invalid destination offset"))?;
            let pending = job.streaming
                && headers
                    .get("ssmcp-transfer-status")
                    .is_some_and(|v| v == "partial");
            let expected = if pending { PENDING_SHA } else { sha.as_str() };
            if (job.streaming && !pending && sha == PENDING_SHA)
                || number(headers, "upload-length") != Some(size)
                || headers
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    != Some(format!("\"{expected}\"").as_str())
            {
                return Err(Failure::terminal(
                    "Destination metadata changed; start a new transfer",
                ));
            }
            job.state.lock_unpoisoned().confirm_lan(job, offset)?;
            let status = headers
                .get("ssmcp-transfer-status")
                .and_then(|value| value.to_str().ok());
            return match status {
                Some("complete")
                    if offset == size
                        && headers
                            .get("upload-complete")
                            .is_some_and(|value| value == "true") =>
                {
                    Ok(Destination::Complete)
                }
                Some("partial")
                    if headers
                        .get("upload-complete")
                        .is_some_and(|value| value == "false") =>
                {
                    Ok(Destination::Partial(offset))
                }
                Some("failed") => Err(Failure::terminal(
                    "Destination transfer failed; start a new job",
                )),
                _ => Err(Failure::terminal("Invalid destination status receipt")),
            };
        }
        unreachable!()
    }

    async fn copy_with_retries(&self, job: &Arc<Job>) -> Result<(), Failure> {
        if !self.transfers.policy.auto_resume {
            return self.copy_file(job).await;
        }
        for seconds in RETRY_DELAYS {
            let failure = match self.copy_file(job).await {
                Ok(()) => return Ok(()),
                Err(err) if err.retryable && job.tickets().1.is_some() => err,
                Err(err) => return Err(err),
            };
            let until = Instant::now() + Duration::from_secs(seconds);
            {
                let mut state = job.state.lock_unpoisoned();
                if job.cancel.is_cancelled() || until >= job.expires {
                    return Err(failure);
                }
                state.status = "paused";
                state.retry_at = Some(until);
                state.error = Some(failure.message);
                if self.transfers.policy.adaptive_segments {
                    state.segment = (state.segment / 2).max(1 << 20);
                }
            }
            tokio::select! {
                _ = job.cancel.cancelled() => return Err(Failure::terminal("Cancellation requested")),
                _ = tokio::time::sleep_until(until) => {}
                _ = job.retry_now.notified() => {}
            }
            let mut state = job.state.lock_unpoisoned();
            if job.cancel.is_cancelled() {
                return Err(Failure::terminal("Cancellation requested"));
            }
            state.retry_at = None;
            state.retries += 1;
            state.status = "running";
            state.error = None;
            // copy_file rechecks authorization and asks the destination for
            // its confirmed offset, including a lost final confirmation.
        }
        self.copy_file(job).await
    }

    async fn finalize_stream(
        &self,
        job: &Job,
        download: &str,
        upload: &str,
        size: u64,
    ) -> Result<(), Failure> {
        let source = self
            .job_request(job, download, Method::HEAD, &[], Body::empty())
            .await;
        if !source.status().is_success() {
            return Err(response_error(source, "Source digest").await);
        }
        let sha = source
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix('"')?.strip_suffix('"'))
            .filter(|v| safe_id(v, 64) && *v != PENDING_SHA)
            .ok_or_else(|| Failure::terminal("Missing source digest"))?
            .to_owned();
        if number(source.headers(), "upload-length") != Some(size) {
            return Err(Failure::terminal("Source size changed"));
        }
        {
            let mut state = job.state.lock_unpoisoned();
            if state.sha256.as_ref().is_some_and(|old| old != &sha) {
                return Err(Failure::terminal("Source digest changed"));
            }
            state.sha256 = Some(sha.clone());
        }
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let response = self
            .job_request(
                job,
                upload,
                Method::PUT,
                &[
                    ("content-length", "0".to_owned()),
                    ("upload-offset", size.to_string()),
                    ("content-type", "application/octet-stream".to_owned()),
                    ("x-ssmcp-final-sha256", sha.clone()),
                ],
                Body::empty(),
            )
            .await;
        if !response.status().is_success() {
            return Err(response_error(response, "Destination verification").await);
        }
        let bytes = control_bytes(response.into_body(), CONTROL_LIMIT).await?;
        let receipt: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Failure::retry("Invalid final verification receipt"))?;
        if receipt["status"] != "complete"
            || receipt["size"] != size
            || receipt["offset"] != size
            || receipt["sha256"] != sha
        {
            return Err(Failure::terminal("Destination failed final verification"));
        }
        Ok(())
    }

    async fn lan_control(
        &self,
        job: &Job,
        token: &str,
        command: Value,
    ) -> Result<Option<Value>, Failure> {
        let encoded = command.to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("{PUBLIC_PREFIX}{token}"))
            .header(header::AUTHORIZATION, job.bearer.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, encoded.len())
            .extension(LanControl)
            .body(Body::from(encoded))
            .expect("validated transfer request");
        let Ok(response) = tokio::time::timeout(REQUEST_IDLE, self.serve_transfer(request)).await
        else {
            return Ok(None);
        };
        match response.status() {
            StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::PAYMENT_REQUIRED
            | StatusCode::NOT_FOUND
            | StatusCode::GONE
            | StatusCode::TOO_MANY_REQUESTS => {
                return Err(Failure::terminal(format!(
                    "Transfer authorization or ticket unavailable ({})",
                    response.status()
                )));
            }
            status if !status.is_success() => return Ok(None),
            _ => {}
        }
        let Ok(bytes) = control_bytes(response.into_body(), 4096).await else {
            return Ok(None);
        };
        Ok(serde_json::from_slice(&bytes).ok())
    }

    async fn lan_segment(
        &self,
        job: &Job,
        download: &str,
        upload: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<Value>, Failure> {
        let Some(offer) = self
            .lan_control(
                job,
                download,
                json!({"op":"offer","offset":offset,"length":length}),
            )
            .await?
        else {
            return Ok(None);
        };
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        // Keep only the range in memory. HEAD resolves a lost or interrupted reply.
        job.state.lock_unpoisoned().lan.pending = Some((offset, offset + length));
        self.lan_control(
            job,
            upload,
            json!({"op":"pull","offset":offset,"length":length,"offer":offer}),
        )
        .await
    }

    async fn copy_file(&self, job: &Arc<Job>) -> Result<(), Failure> {
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        if job.import.is_some() {
            self.receive_source(job).await?;
            return self.send_spooled(job).await;
        }
        if job.tickets().0.is_none() {
            let (token, size, sha) = self
                .prepare_copy_ticket(job, "download", json!({"path":job.source}))
                .await?;
            let mut state = job.state.lock_unpoisoned();
            state.download = Some(token);
            state.size = Some(size);
            if !job.streaming {
                state.sha256 = Some(sha);
            }
        }
        // A cancel during a slow source hash or destination preparation must collect
        // the returned ticket before the cancellation worker can clean it up.
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let (size, sha) = job.metadata();
        if job.tickets().1.is_none() {
            let (token,_,_) = self.prepare_copy_ticket(job,"upload",json!({"path":job.destination,"size":size,"sha256":sha,"overwrite":job.overwrite})).await?;
            job.state.lock_unpoisoned().upload = Some(token);
        }
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let (download, upload) = job.tickets();
        let (download, upload) = (
            download.expect("prepared download"),
            upload.expect("prepared upload"),
        );
        let allow_lan = self.transfers.policy.lan_direct
            && job.source.split('/').nth(3) != job.destination.split('/').nth(3)
            && [&download, &upload].iter().all(|token| {
                self.transfers
                    .get(token)
                    .is_some_and(|ticket| ticket.lan_v1)
            });
        let mut offset = match self.destination_head(job, &upload).await? {
            Destination::Complete => return Ok(()),
            Destination::Partial(offset) => offset,
        };
        job.state.lock_unpoisoned().status = "running";
        loop {
            if job.cancel.is_cancelled() {
                return Err(Failure::terminal("Cancellation requested"));
            }
            if job.streaming && offset == size {
                return self.finalize_stream(job, &download, &upload, size).await;
            }
            let started = Instant::now();
            let count = (size - offset).min(job.state.lock_unpoisoned().segment);
            if count > 0 && allow_lan && !job.state.lock_unpoisoned().lan.disabled {
                let direct = tokio::select! {
                    _ = job.cancel.cancelled() => return Err(Failure::terminal("Cancellation requested")),
                    response = self.lan_segment(job,&download,&upload,offset,count) => response?,
                };
                let next = offset + count;
                let complete = next == size && !job.streaming;
                if direct.is_some_and(|receipt| {
                    receipt["size"] == size
                        && receipt["offset"] == next
                        && receipt["sha256"] == sha
                        && receipt["status"] == if complete { "complete" } else { "partial" }
                }) {
                    let mut state = job.state.lock_unpoisoned();
                    state.confirm_lan(job, next)?;
                    if self.transfers.policy.adaptive_segments {
                        state.segment = next_segment(state.segment, started.elapsed());
                    }
                    if complete {
                        return Ok(());
                    }
                    offset = next;
                } else {
                    job.state.lock_unpoisoned().lan.disabled = true;
                    offset = match self.destination_head(job, &upload).await? {
                        Destination::Complete => return Ok(()),
                        Destination::Partial(resume) => resume,
                    };
                }
                continue;
            }
            // For an already accepted last byte, probe one source byte before the
            // empty finalizing PUT. It also revalidates the source snapshot.
            let probe = count == 0 && size > 0;
            let (start, end) = if probe {
                (0, 0)
            } else {
                (offset, offset.saturating_add(count).saturating_sub(1))
            };
            let mut headers = vec![("if-match", format!("\"{sha}\""))];
            if size > 0 {
                headers.push(("range", format!("bytes={start}-{end}")));
            }
            let response = self
                .job_request(job, &download, Method::GET, &headers, Body::empty())
                .await;
            let expected_status = if size > 0 {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            };
            if response.status() != expected_status {
                return Err(response_error(response, "Source read").await);
            }
            if number(response.headers(), "content-length") != Some(if probe { 1 } else { count })
                || response
                    .headers()
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    != Some(format!("\"{sha}\"").as_str())
                || (size > 0
                    && response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .and_then(|value| value.to_str().ok())
                        != Some(format!("bytes {start}-{end}/{size}").as_str()))
            {
                return Err(Failure::terminal("Source range or digest receipt changed"));
            }
            let body = if probe {
                // One bounded probe byte; never aggregate a file in memory.
                control_bytes(response.into_body(), 1)
                    .await
                    .map_err(|_| Failure::retry("Source snapshot probe interrupted"))?;
                Body::empty()
            } else {
                let progress = job.clone();
                Body::from_stream(
                    response
                        .into_body()
                        .into_data_stream()
                        .take_until(job.cancel.clone().cancelled_owned())
                        .map(move |chunk| {
                            if let Ok(bytes) = &chunk {
                                progress
                                    .sent
                                    .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                            }
                            chunk
                        }),
                )
            };
            let response = self
                .put_upload_chunk(job, &upload, count, offset, body)
                .await?;
            let bytes = control_bytes(response.into_body(), CONTROL_LIMIT)
                .await
                .map_err(|_| {
                    Failure::retry("Destination receipt interrupted; resume to inspect its offset")
                })?;
            let receipt: Value = serde_json::from_slice(&bytes)
                .map_err(|_| Failure::terminal("Invalid destination receipt"))?;
            let next = offset + count;
            if receipt["size"] != size || receipt["sha256"] != sha || receipt["offset"] != next {
                return Err(Failure::terminal(
                    "Destination receipt does not match the source",
                ));
            }
            {
                let mut state = job.state.lock_unpoisoned();
                state.offset = next;
                if self.transfers.policy.adaptive_segments {
                    state.segment = next_segment(state.segment, started.elapsed());
                }
            }
            match receipt["status"].as_str() {
                Some("complete") if next == size && !job.streaming => return Ok(()),
                Some("partial") if next < size || job.streaming => offset = next,
                _ => return Err(Failure::terminal("Invalid destination completion receipt")),
            }
        }
    }

    async fn remove_download(&self, job: &Job) {
        let Some(token) = job.tickets().0 else { return };
        let response = self
            .job_request(job, &token, Method::DELETE, &[], Body::empty())
            .await;
        if response.status().is_success() {
            job.state.lock_unpoisoned().download = None;
        }
        // Revoked permission must not be bypassed for cleanup. Publisher TTL
        // still removes inaccessible receipts and unfinished temporary files.
    }

    async fn cancel_destination(&self, job: &Job) -> Result<Cancelled, Failure> {
        let Some(token) = job.tickets().1 else {
            return Ok(Cancelled::Incomplete);
        };
        for attempt in 0..=BUSY_RETRIES {
            let response = self
                .job_request(job, &token, Method::DELETE, &[], Body::empty())
                .await;
            if response.status() == StatusCode::NO_CONTENT {
                job.state.lock_unpoisoned().upload = None;
                return Ok(Cancelled::Incomplete);
            }
            if response.status().is_success() {
                let bytes = control_bytes(response.into_body(), CONTROL_LIMIT)
                    .await
                    .map_err(|_| {
                        Failure::retry(
                            "Cancellation receipt interrupted; publication is not yet confirmed",
                        )
                    })?;
                let receipt: Value = serde_json::from_slice(&bytes).map_err(|_| {
                    Failure::retry("Invalid cancellation receipt; publication is not yet confirmed")
                })?;
                if receipt["status"] == "complete" && receipt["cancelled"] == false {
                    job.state.lock_unpoisoned().upload = None;
                    return Ok(Cancelled::Complete);
                }
                return Err(Failure::retry(
                    "Cancellation did not confirm whether the destination was published",
                ));
            }
            if response.status() != StatusCode::CONFLICT {
                return Err(response_error(response, "Cancellation not confirmed").await);
            }
            let failure = response_error(response, "Cancellation not confirmed").await;
            if failure.message.contains("Publisher changed") || attempt == BUSY_RETRIES {
                return Err(failure);
            }
            tokio::time::sleep(BUSY_DELAY).await;
        }
        unreachable!()
    }

    async fn finish_copy(&self, job: &Job, result: Result<(), Failure>) {
        if result.is_ok() {
            // A verified commit wins over a concurrently requested cancellation.
            job.finish("complete", None);
            let _ = self.cancel_destination(job).await;
            self.remove_download(job).await;
            if let Some(parent) = std::path::Path::new(&job.destination).parent() {
                let ttl_secs = std::env::var("SSMCP_TRANSFER_STAGING_TTL_SECS")
                    .ok()
                    .and_then(|raw| raw.trim().parse::<u64>().ok())
                    .filter(|secs| *secs > 0)
                    .unwrap_or(3600);
                let ttl = std::time::Duration::from_secs(ttl_secs);
                let dir = parent.to_path_buf();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(entries) = std::fs::read_dir(&dir) {
                        let cutoff = std::time::SystemTime::now()
                            .checked_sub(ttl)
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        for entry in entries.flatten() {
                            let name = entry.file_name();
                            if !name.to_string_lossy().starts_with(".ssmcp-edit-transfer-") {
                                continue;
                            }
                            if let Ok(meta) = entry.metadata()
                                && meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                                    <= cutoff
                            {
                                let _ = if meta.is_dir() {
                                    std::fs::remove_dir_all(entry.path())
                                } else {
                                    std::fs::remove_file(entry.path())
                                };
                            }
                        }
                    }
                })
                .await;
            }
            return;
        }
        let mut failure = result.expect_err("handled success");
        // PUT may have committed even if its final response was lost.
        if let Some(upload) = job.tickets().1 {
            match self.destination_head(job, &upload).await {
                Ok(Destination::Complete) => {
                    job.finish("complete", None);
                    let _ = self.cancel_destination(job).await;
                    self.remove_download(job).await;
                    return;
                }
                // A definitive failed receipt, changed metadata/session or
                // revoked authorization cannot be repaired by another PUT.
                Err(confirmed) if !confirmed.retryable => {
                    failure =
                        Failure::terminal(format!("{}; {}", failure.message, confirmed.message));
                }
                Ok(Destination::Partial(_)) | Err(_) => {}
            }
        }
        if !job.cancel.is_cancelled() && failure.retryable {
            let mut state = job.state.lock_unpoisoned();
            // Checking while holding the state lock closes the cancel/spawn race.
            if !job.cancel.is_cancelled() {
                state.status = "paused";
                state.error = Some(failure.message);
                state.active = false;
                return;
            }
        }
        let resolution = self.cancel_destination(job).await;
        // Record an irreversible outcome before best-effort source cleanup:
        // its timeout must not hide a commit or a confirmed cancellation.
        if matches!(resolution, Ok(Cancelled::Complete)) {
            job.finish("complete", None);
            self.remove_download(job).await;
            return;
        }
        if matches!(resolution, Ok(Cancelled::Incomplete)) && job.cancel.is_cancelled() {
            job.finish("cancelled", None);
            self.remove_download(job).await;
            return;
        }
        // A failed job can be cancelled again. Keep it active until cleanup
        // ends so an older worker cannot overwrite that subsequent attempt.
        self.remove_download(job).await;
        match resolution {
            Ok(Cancelled::Complete) => job.finish("complete",None),
            Ok(Cancelled::Incomplete) => {
                let mut state = job.state.lock_unpoisoned();
                state.status = if job.cancel.is_cancelled() {"cancelled"} else {"failed"};
                state.error = if job.cancel.is_cancelled() {None} else {Some(failure.message)};
                state.active = false;
                state.spool = None;
                state.import_permit = None;
            },
            Err(cleanup) => job.finish("failed",Some(format!("{}; {}. Cancellation/publication is not confirmed; retry transfer cancel before expiry",failure.message,cleanup.message))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_budget_grows_shrinks_and_stays_bounded() {
        let fast = Duration::from_millis(400);
        let slow = Duration::from_secs(5);
        assert_eq!(next_segment(SEGMENT_BYTES, fast), 16 << 20);
        assert_eq!(next_segment(32 << 20, fast), 32 << 20);
        assert_eq!(next_segment(SEGMENT_BYTES, slow), 4 << 20);
        assert_eq!(next_segment(1 << 20, slow), 1 << 20);
        assert_eq!(
            next_segment(SEGMENT_BYTES, Duration::from_secs(2)),
            SEGMENT_BYTES
        );
    }

    #[test]
    fn copy_paths_are_explicit_and_never_identical() {
        assert!(parse_copy("/_users/me/a/files/x /_users/me/b/files/x").is_ok());
        assert!(parse_copy("/_users/me/a/files/x /_users/me/a/files/x").is_err());
        assert!(
            parse_copy(
                r#"{"source":"/_users/me/a/files/猫 猫","destination":"/_users/me/b/files/猫 猫"}"#
            )
            .is_ok()
        );
        for input in [
            "https://example.test/a /_users/me/a/files/x",
            "/_users/me/a/files/../x /_users/me/b/files/x",
            "/_users/me/a/files/x /_users/me/b/files/x extra",
            r#"{"source":"/_users/me/a/files/x","destination":"/_users/me/b/files/x","extra":1}"#,
        ] {
            assert!(parse_copy(input).is_err(), "{input}");
        }
    }
}
