//! Receiver-local copies. Only receipts cross MCP; file bodies stay in the tunnel.
mod receive;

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
const SEGMENT_BYTES: u64 = 8 * 1024 * 1024;
const BUSY_RETRIES: usize = 20;
const BUSY_DELAY: Duration = Duration::from_millis(100);
const MAX_PATH_BYTES: usize = 4096;
const REQUEST_IDLE: Duration = Duration::from_secs(20);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);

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
    sent: AtomicU64,
    received: AtomicU64,
    import: Option<receive::Import>,
    state: Mutex<State>,
}

struct State {
    status: &'static str,
    active: bool,
    size: Option<u64>,
    sha256: Option<String>,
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
        let state = self.state.lock().expect("transfer job poisoned");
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
            "transferred_bytes": self.sent.load(Ordering::Relaxed),
            "error": state.error,
            "expires_in": self.expires.saturating_duration_since(Instant::now()).as_secs(),
        })
    }

    fn tickets(&self) -> (Option<String>, Option<String>) {
        let state = self.state.lock().expect("transfer job poisoned");
        (state.download.clone(), state.upload.clone())
    }

    fn metadata(&self) -> (u64, String) {
        let state = self.state.lock().expect("transfer job poisoned");
        (
            state.size.expect("prepared source"),
            state.sha256.clone().expect("prepared source"),
        )
    }

    fn finish(&self, status: &'static str, error: Option<String>) {
        let mut state = self.state.lock().expect("transfer job poisoned");
        state.status = status;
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
    let args: CopyInput = if input.starts_with('{') {
        serde_json::from_str(input)
            .map_err(|_| "provide source, destination and optional overwrite as JSON")?
    } else {
        let mut words = input.split_whitespace();
        let source = words.next().ok_or("usage: transfer SOURCE DESTINATION, or transfer {\"source\":\"...\",\"destination\":\"...\"}")?;
        let destination = words
            .next()
            .ok_or("provide both source and destination paths")?;
        if words.next().is_some() {
            return Err("use JSON for paths containing spaces or an overwrite option");
        }
        CopyInput {
            source: source.to_owned(),
            destination: destination.to_owned(),
            overwrite: false,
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
    pub(super) fn http(message: impl Into<String>, status: StatusCode) -> Self {
        Self {
            message: message.into(),
            retryable: status.is_server_error()
                || status == StatusCode::REQUEST_TIMEOUT
                || status == StatusCode::TOO_MANY_REQUESTS,
        }
    }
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
    Failure::http(format!("{operation}: HTTP {status}: {detail}"), status)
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
                .issue_transfer(key, bearer, audience, verb, input)
                .await;
        }
        let client = data_encoding::HEXLOWER
            .encode(digest::digest(&digest::SHA256, bearer.as_bytes()).as_ref());
        let (action, argument) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
        if matches!(action, "list" | "status" | "resume" | "cancel") {
            let argument = argument.trim();
            let mut jobs = self
                .transfers
                .jobs
                .0
                .lock()
                .expect("transfer jobs poisoned");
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
            drop(jobs);
            if action == "status" {
                return output(job.receipt());
            }
            let launch = {
                let mut state = job.state.lock().expect("transfer job poisoned");
                if matches!(state.status, "complete" | "cancelled") {
                    false
                } else if action == "cancel" {
                    job.cancel.cancel();
                    state.status = "cancelling";
                    let launch = !state.active;
                    state.active = true;
                    launch
                } else if state.active {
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
                self.launch_copy(job.clone());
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
            expires: now + TTL,
            cancel: CancellationToken::new(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            import: None,
            state: Mutex::new(State {
                status: "preparing",
                active: true,
                size: None,
                sha256: None,
                offset: 0,
                download: None,
                upload: None,
                error: None,
                spool: None,
                import_permit: None,
            }),
        });
        {
            let mut jobs = self
                .transfers
                .jobs
                .0
                .lock()
                .expect("transfer jobs poisoned");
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
                        let state = job.state.lock().expect("transfer job poisoned");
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
        // Snapshot before spawn: even a tiny file always gets an immediate start receipt.
        let receipt = job.receipt();
        self.launch_copy(job);
        output(receipt)
    }

    fn launch_copy(self: &Arc<Self>, job: Arc<Job>) {
        let relay = self.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout_at(job.expires, relay.copy_file(&job))
                .await
                .unwrap_or_else(|_| {
                    Err(Failure::terminal("Transfer job expired; start a new job"))
                });
            if tokio::time::timeout(CLEANUP_TIMEOUT, relay.finish_copy(&job, result))
                .await
                .is_err()
            {
                let mut state = job.state.lock().expect("transfer job poisoned");
                // A final receipt may already have confirmed publication before
                // ticket cleanup stalled. Never downgrade that evidence.
                if !matches!(state.status, "complete" | "cancelled") {
                    state.status = "failed";
                    state.error = Some("Transfer cleanup timed out; publication/cancellation could not be confirmed. Retry transfer cancel before expiry".to_owned());
                }
                state.active = false;
            }
            let mut state = job.state.lock().expect("transfer job poisoned");
            if state.status != "paused" {
                state.spool = None;
                state.import_permit = None;
            }
        });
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
            )
            .await
            .map_err(|error| {
                let mut failure = match error {
                    PreparationError::Authorization(response) => {
                        Failure::terminal(message(&response))
                    }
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
            if number(headers, "upload-length") != Some(size)
                || headers
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    != Some(format!("\"{sha}\"").as_str())
            {
                return Err(Failure::terminal(
                    "Destination metadata changed; start a new transfer",
                ));
            }
            job.state.lock().expect("transfer job poisoned").offset = offset;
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
            let mut state = job.state.lock().expect("transfer job poisoned");
            state.download = Some(token);
            state.size = Some(size);
            state.sha256 = Some(sha);
        }
        // A cancel during a slow source hash or destination preparation must collect
        // the returned ticket before the cancellation worker can clean it up.
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let (size, sha) = job.metadata();
        if job.tickets().1.is_none() {
            let (token,_,_) = self.prepare_copy_ticket(job,"upload",json!({"path":job.destination,"size":size,"sha256":sha,"overwrite":job.overwrite})).await?;
            job.state.lock().expect("transfer job poisoned").upload = Some(token);
        }
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let (download, upload) = job.tickets();
        let (download, upload) = (
            download.expect("prepared download"),
            upload.expect("prepared upload"),
        );
        let mut offset = match self.destination_head(job, &upload).await? {
            Destination::Complete => return Ok(()),
            Destination::Partial(offset) => offset,
        };
        job.state.lock().expect("transfer job poisoned").status = "running";
        loop {
            if job.cancel.is_cancelled() {
                return Err(Failure::terminal("Cancellation requested"));
            }
            let count = (size - offset).min(SEGMENT_BYTES);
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
                .job_request(
                    job,
                    &upload,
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
            job.state.lock().expect("transfer job poisoned").offset = next;
            match receipt["status"].as_str() {
                Some("complete") if next == size => return Ok(()),
                Some("partial") if next < size => offset = next,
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
            job.state.lock().expect("transfer job poisoned").download = None;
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
                job.state.lock().expect("transfer job poisoned").upload = None;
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
                    job.state.lock().expect("transfer job poisoned").upload = None;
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
            let mut state = job.state.lock().expect("transfer job poisoned");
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
                let mut state = job.state.lock().expect("transfer job poisoned");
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
    fn temporary_http_failures_retry_but_permanent_rejections_do_not() {
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
        ] {
            assert!(Failure::http("temporary device outage", status).retryable);
        }
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
            StatusCode::CONFLICT,
            StatusCode::UNPROCESSABLE_ENTITY,
        ] {
            assert!(!Failure::http("permanent device rejection", status).retryable);
        }
    }

    #[test]
    fn copy_paths_are_explicit_and_never_identical() {
        assert!(parse_copy("/_hosts/a/files/x /_hosts/b/files/x").is_ok());
        assert!(parse_copy("/_hosts/a/files/x /_hosts/a/files/x").is_err());
        assert!(
            parse_copy(
                r#"{"source":"/_hosts/a/files/猫 猫","destination":"/_hosts/b/files/猫 猫"}"#
            )
            .is_ok()
        );
        for input in [
            "https://example.test/a /_hosts/a/files/x",
            "/_hosts/a/files/../x /_hosts/b/files/x",
            "/_hosts/a/files/x /_hosts/b/files/x extra",
            r#"{"source":"/_hosts/a/files/x","destination":"/_hosts/b/files/x","extra":1}"#,
        ] {
            assert!(parse_copy(input).is_err(), "{input}");
        }
    }
}
