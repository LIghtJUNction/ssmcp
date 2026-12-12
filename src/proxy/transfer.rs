//! Bounded-memory binary transfer over the existing publisher HTTP tunnel.
mod lan;
use super::{Proxy, mcp};
use crate::config::native::{
    NativeMount,
    transfer::{StagedUpload, Stamp},
};
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt as _;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _},
    sync::{Mutex as AsyncMutex, Semaphore},
    time::{Instant, timeout},
};

pub(super) const ENDPOINT: &str = "/_/transfer";
pub(super) const MAX_SIZE: u64 = 8 * 1024 * 1024 * 1024;
const MAX_RESERVED: u64 = 16 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;
const TTL: Duration = Duration::from_secs(900);
const IDLE: Duration = Duration::from_secs(30);
const STREAM_HEADER: &str = "x-ssmcp-stream-sha256";
const FINAL_HEADER: &str = "x-ssmcp-final-sha256";
const PENDING: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const ACTIVE: u8 = 0;
const COMMITTING: u8 = 1;
const COMPLETE: u8 = 2;
const CANCELLED: u8 = 3;

pub(super) struct Transfers {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    preparing: Semaphore,
}
struct Entry {
    mount: Arc<NativeMount>,
    path: String,
    tail: String,
    size: u64,
    sha256: String,
    stream_sha256: bool,
    upload: bool,
    overwrite: bool,
    expires: Instant,
    idle_deadline: Option<Mutex<Instant>>,
    lifecycle: AtomicU8,
    phase: Arc<AsyncMutex<Phase>>,
}
impl Entry {
    fn expired(&self) -> bool {
        let now = Instant::now();
        now >= self.expires
            || self
                .idle_deadline
                .as_ref()
                .is_some_and(|deadline| now >= *deadline.lock().expect("idle deadline poisoned"))
    }

    fn progress(&self) {
        if let Some(deadline) = &self.idle_deadline {
            let now = Instant::now();
            let mut deadline = deadline.lock().expect("idle deadline poisoned");
            if now < *deadline {
                *deadline = now + TTL;
            }
        }
    }
}

enum Phase {
    Upload(Box<Upload>),
    Download(Stamp, Option<Arc<Mutex<PrefixHash>>>),
    Complete(String),
    Failed,
}
// The sender may read ahead of the confirmed destination offset. Resending
// an overlapping range must hash only its new suffix. Never accept a gap.
struct PrefixHash {
    offset: u64,
    hash: ring::digest::Context,
}

impl PrefixHash {
    fn new() -> Self {
        Self {
            offset: 0,
            hash: ring::digest::Context::new(&ring::digest::SHA256),
        }
    }

    fn observe(&mut self, start: u64, bytes: &[u8]) -> io::Result<()> {
        let overlap = self
            .offset
            .checked_sub(start)
            .ok_or_else(|| io::Error::other("gap in streaming download"))?;
        if overlap < bytes.len() as u64 {
            let fresh = &bytes[overlap as usize..];
            self.hash.update(fresh);
            self.offset += fresh.len() as u64;
        }
        Ok(())
    }

    fn digest(&self, size: u64) -> Option<String> {
        (self.offset == size)
            .then(|| data_encoding::HEXLOWER.encode(self.hash.clone().finish().as_ref()))
    }
}

struct Upload {
    staged: Option<StagedUpload>,
    file: Option<File>,
    sealed: Option<Stamp>,
    offset: u64,
    hash: ring::digest::Context,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepare {
    action: String,
    path: String,
    size: Option<u64>,
    sha256: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

impl Transfers {
    pub(super) fn new() -> Arc<Self> {
        let transfers = Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            preparing: Semaphore::new(4),
        });
        let weak = Arc::downgrade(&transfers);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                let Some(transfers) = Weak::upgrade(&weak) else {
                    break;
                };
                transfers.reap();
            }
        });
        transfers
    }

    fn reap(&self) {
        self.entries
            .lock()
            .expect("transfer registry poisoned")
            .retain(|_, entry| {
                let live =
                    !entry.expired() && (entry.lifecycle.load(Ordering::Acquire) != CANCELLED);
                if !live {
                    let _ = entry.lifecycle.compare_exchange(
                        ACTIVE,
                        CANCELLED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                live
            });
    }

    pub(super) fn invalidate(&self) {
        let mut entries = self.entries.lock().expect("transfer registry poisoned");
        for entry in entries.values() {
            let _ = entry.lifecycle.compare_exchange(
                ACTIVE,
                CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        entries.clear();
    }
}

fn failure(status: StatusCode, message: impl AsRef<str>) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error":message.as_ref()}).to_string(),
    )
        .into_response()
}
pub(super) fn json_response(value: serde_json::Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}
fn decimal(headers: &HeaderMap, name: &str) -> Result<Option<u64>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let value = value.to_str().map_err(|_| ())?;
    if values.next().is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    value.parse().map(Some).map_err(|_| ())
}
fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// The export ceiling applies to each node. NativeMount independently validates
// effective local permissions against capability handles at open and commit.
async fn access_denial(
    proxy: &Arc<Proxy>,
    path: &str,
    upload: bool,
    overwrite: bool,
) -> Option<Response> {
    let checked: crate::Result<()> = async {
        let mut filesystem = super::filesystem::Filesystem::default();
        if !upload || overwrite {
            let info = filesystem
                .check(
                    proxy,
                    &proxy.mounts,
                    path,
                    if upload { 0o200 } else { 0o400 },
                )
                .await?;
            if info["kind"] != "file" {
                return Err("transfer path must name a regular file".into());
            }
        }
        if upload {
            let direct = super::filesystem::native_target(proxy, path)
                .is_some_and(|(mount, tail)| tail.is_empty() && !mount.is_directory());
            if !direct {
                let parent = filesystem
                    .check(proxy, &proxy.mounts, super::filesystem::parent(path), 0o300)
                    .await?;
                if parent["kind"] != "directory" {
                    return Err("transfer parent must be a directory".into());
                }
            } else if !overwrite {
                return Err("new files require a directory mount".into());
            }
        }
        Ok(())
    }
    .await;
    checked.err().map(|error| {
        let message = error.to_string();
        let status = match error.downcast_ref::<io::Error>().map(io::Error::kind) {
            Some(io::ErrorKind::NotFound) => StatusCode::NOT_FOUND,
            Some(io::ErrorKind::PermissionDenied) => StatusCode::FORBIDDEN,
            _ if message.contains("permission denied") => StatusCode::FORBIDDEN,
            _ => StatusCode::BAD_REQUEST,
        };
        failure(status, message)
    })
}

pub(super) async fn forward(proxy: &Arc<Proxy>, request: Request) -> Response {
    if request.uri().query().is_some() {
        return failure(
            StatusCode::BAD_REQUEST,
            "transfer URLs do not accept query parameters",
        );
    }
    if request.uri().path() == ENDPOINT {
        return prepare(proxy, request).await;
    }
    let Some(id) = request
        .uri()
        .path()
        .strip_prefix("/_/transfer/")
        .filter(|id| valid_id(id))
    else {
        return failure(StatusCode::NOT_FOUND, "transfer not found");
    };
    proxy.transports.transfers.reap();
    let entry = {
        proxy
            .transports
            .transfers
            .entries
            .lock()
            .expect("transfer registry poisoned")
            .get(id)
            .cloned()
    };
    let Some(entry) = entry else {
        return failure(StatusCode::NOT_FOUND, "transfer expired or not found");
    };
    let current = super::shell::native_target(proxy, &entry.path);
    if current.is_none_or(|(mount, _)| !Arc::ptr_eq(mount, &entry.mount)) {
        let _ = entry.lifecycle.compare_exchange(
            ACTIVE,
            CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        return failure(
            StatusCode::FORBIDDEN,
            "mount changed; request a new transfer",
        );
    }
    if let Some(response) = access_denial(proxy, &entry.path, entry.upload, entry.overwrite).await {
        let _ = entry.lifecycle.compare_exchange(
            ACTIVE,
            CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        return response;
    }
    if request.method() == Method::DELETE {
        let completed = match entry.lifecycle.compare_exchange(
            ACTIVE,
            CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) | Err(CANCELLED) => false,
            Err(COMPLETE) => true,
            Err(_) => {
                return failure(
                    StatusCode::CONFLICT,
                    "commit already started; inspect the completion receipt",
                );
            }
        };
        proxy
            .transports
            .transfers
            .entries
            .lock()
            .expect("transfer registry poisoned")
            .remove(id);
        if completed {
            return json_response(
                json!({"status":"complete","cancelled":false,"receipt_removed":true}),
            );
        }
        return StatusCode::NO_CONTENT.into_response();
    }
    let Ok(mut phase) = Arc::clone(&entry.phase).try_lock_owned() else {
        return failure(
            StatusCode::CONFLICT,
            "transfer is busy; inspect its offset before retrying",
        );
    };
    if entry.lifecycle.load(Ordering::Acquire) == CANCELLED || entry.expired() {
        return failure(StatusCode::GONE, "transfer expired or cancelled");
    }
    if request.method() == Method::POST {
        return lan::control(proxy, &entry, phase, request).await;
    }
    if request.method() == Method::HEAD {
        let offset = match &*phase {
            Phase::Upload(upload) => upload.offset,
            Phase::Complete(_) => entry.size,
            _ => 0,
        };
        let mut response = StatusCode::OK.into_response();
        let headers = response.headers_mut();
        headers.insert("upload-offset", HeaderValue::from(offset));
        headers.insert("upload-length", HeaderValue::from(entry.size));
        headers.insert(
            "upload-complete",
            HeaderValue::from_static(if matches!(*phase, Phase::Complete(_)) {
                "true"
            } else {
                "false"
            }),
        );
        headers.insert(
            "ssmcp-transfer-status",
            HeaderValue::from_static(match &*phase {
                Phase::Upload(_) => "partial",
                Phase::Complete(_) => "complete",
                Phase::Download(..) => "ready",
                Phase::Failed => "failed",
            }),
        );
        let digest = match &*phase {
            Phase::Complete(digest) => digest.clone(),
            Phase::Download(stamp, Some(hash)) => {
                let Some(digest) = hash
                    .lock()
                    .expect("source digest poisoned")
                    .digest(entry.size)
                else {
                    return failure(StatusCode::CONFLICT, "source digest is not ready");
                };
                // Re-open the selected source before releasing the final digest.
                // An HTTP stack can stop polling the body at Content-Length.
                let mount = Arc::clone(&entry.mount);
                let path = entry.tail.clone();
                let expected = stamp.clone();
                match tokio::task::spawn_blocking(move || mount.download_reader(&path, &expected))
                    .await
                {
                    Ok(Ok(_)) => digest,
                    Ok(Err(error)) => {
                        return failure(StatusCode::PRECONDITION_FAILED, error.to_string());
                    }
                    Err(_) => {
                        return failure(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "source verification failed",
                        );
                    }
                }
            }
            _ => entry.sha256.clone(),
        };
        headers.insert(
            header::ETAG,
            HeaderValue::from_str(&format!("\"{digest}\"")).expect("hex hash"),
        );
        if !entry.upload {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(entry.size));
        }
        return response;
    }
    if request.method() == Method::PUT && entry.upload {
        // Detaching this task from the HTTP response future preserves the disk
        // offset, digest and final receipt even if that response is cancelled.
        let entry = Arc::clone(&entry);
        let proxy = Arc::clone(proxy);
        return match tokio::spawn(async move { upload(&proxy, &entry, &mut phase, request).await })
            .await
        {
            Ok(response) => response,
            Err(_) => failure(StatusCode::INTERNAL_SERVER_ERROR, "upload worker failed"),
        };
    }
    if request.method() == Method::GET && !entry.upload {
        let Phase::Download(stamp, hash) = &*phase else {
            return failure(StatusCode::CONFLICT, "download is unavailable");
        };
        return download(&entry, stamp.clone(), hash.clone(), request).await;
    }
    failure(
        StatusCode::METHOD_NOT_ALLOWED,
        "method is not available for this transfer direction",
    )
}

async fn prepare(proxy: &Arc<Proxy>, request: Request) -> Response {
    if request.method() != Method::POST {
        return failure(StatusCode::METHOD_NOT_ALLOWED, "prepare requires POST");
    }
    let Ok(_permit) = proxy.transports.transfers.preparing.try_acquire() else {
        return failure(
            StatusCode::TOO_MANY_REQUESTS,
            "too many transfers being prepared",
        );
    };
    let ttl = match decimal(request.headers(), "x-ssmcp-job-ttl-seconds") {
        Ok(None) => TTL,
        Ok(Some(seconds @ 1..=21600)) => Duration::from_secs(seconds),
        _ => {
            return failure(
                StatusCode::BAD_REQUEST,
                "invalid internal transfer lifetime",
            );
        }
    };
    let stream_sha256 = match request.headers().get(STREAM_HEADER) {
        None => false,
        Some(version)
            if version == "v1" && request.headers().get_all(STREAM_HEADER).iter().count() == 1 =>
        {
            true
        }
        _ => {
            return failure(
                StatusCode::BAD_REQUEST,
                "unsupported streaming SHA-256 protocol",
            );
        }
    };
    let bytes = match to_bytes(request.into_body(), 16 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return failure(
                StatusCode::PAYLOAD_TOO_LARGE,
                "transfer metadata exceeds 16 KiB",
            );
        }
    };
    let spec: Prepare = match serde_json::from_slice(&bytes) {
        Ok(spec) => spec,
        Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid transfer metadata"),
    };
    if !spec.path.starts_with('/')
        || spec.path.len() > 4096
        || !spec.path[1..]
            .split('/')
            .all(crate::config::native::valid_segment)
    {
        return failure(
            StatusCode::BAD_REQUEST,
            "expected an absolute mounted file path",
        );
    }
    let checking = spec.action == "check_upload";
    let upload = match spec.action.as_str() {
        "upload" | "check_upload" => true,
        "download" => false,
        _ => {
            return failure(
                StatusCode::BAD_REQUEST,
                "action must be upload, check_upload or download",
            );
        }
    };
    if !upload && (spec.size.is_some() || spec.sha256.is_some() || spec.overwrite) {
        return failure(
            StatusCode::BAD_REQUEST,
            "download does not accept upload options",
        );
    }
    let (mount, tail) = match super::shell::native_target(proxy, &spec.path) {
        Some((mount, tail)) => (Arc::clone(mount), tail.to_owned()),
        None => {
            return failure(
                StatusCode::BAD_REQUEST,
                "path must refer to an explicitly mounted native file",
            );
        }
    };
    if let Some(response) = access_denial(proxy, &spec.path, upload, spec.overwrite).await {
        return response;
    }
    if checking {
        if spec.size.is_some() || spec.sha256.is_some() {
            return failure(
                StatusCode::BAD_REQUEST,
                "check_upload accepts only path and overwrite",
            );
        }
        let native = Arc::clone(&mount);
        let local = tail.clone();
        let checked = tokio::task::spawn_blocking(move || -> io::Result<()> {
            let (staged, file) = native.prepare_upload(&local, spec.overwrite)?;
            drop(file);
            drop(staged);
            Ok(())
        })
        .await;
        return match checked {
            Ok(Ok(())) => (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                json!({"status":"writable","path":spec.path}).to_string(),
            )
                .into_response(),
            Ok(Err(error)) => failure(
                match error.kind() {
                    io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
                    io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
                    io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
                    _ => StatusCode::BAD_REQUEST,
                },
                error.to_string(),
            ),
            Err(_) => failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "destination permission check failed",
            ),
        };
    }
    let size = spec.size.unwrap_or(0);
    let expected = spec.sha256.unwrap_or_default();
    if upload
        && (spec.size.is_none()
            || size > MAX_SIZE
            || !valid_hash(&expected)
            || (stream_sha256 && expected != PENDING))
    {
        return failure(
            StatusCode::BAD_REQUEST,
            "upload requires size <= 8 GiB and a lowercase SHA-256 digest",
        );
    }
    proxy.transports.transfers.reap();
    {
        let entries = proxy
            .transports
            .transfers
            .entries
            .lock()
            .expect("transfer registry poisoned");
        let reserved: u64 = entries
            .values()
            .filter(|entry| entry.upload)
            .map(|entry| entry.size)
            .sum();
        if entries.len() >= MAX_ENTRIES || (upload && reserved.saturating_add(size) > MAX_RESERVED)
        {
            return failure(
                StatusCode::TOO_MANY_REQUESTS,
                "publisher transfer capacity reached",
            );
        }
    }
    let native = Arc::clone(&mount);
    let local = tail.clone();
    let prepared = tokio::task::spawn_blocking(move || -> io::Result<(Phase, u64, String)> {
        if upload {
            let (staged, file) = native.prepare_upload(&local, spec.overwrite)?;
            Ok((
                Phase::Upload(Box::new(Upload {
                    staged: Some(staged),
                    file: Some(File::from_std(file)),
                    sealed: None,
                    offset: 0,
                    hash: ring::digest::Context::new(&ring::digest::SHA256),
                })),
                size,
                expected,
            ))
        } else if stream_sha256 {
            let (_, stamp) = native.open_download(&local, MAX_SIZE)?;
            let size = stamp.size;
            Ok((
                Phase::Download(stamp, Some(Arc::new(Mutex::new(PrefixHash::new())))),
                size,
                PENDING.to_owned(),
            ))
        } else {
            let download = native.prepare_download(&local, MAX_SIZE)?;
            Ok((
                Phase::Download(download.stamp, None),
                download.size,
                download.sha256,
            ))
        }
    })
    .await;
    let (phase, size, sha256) = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => {
            return failure(
                match error.kind() {
                    io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
                    io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
                    io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
                    _ => StatusCode::BAD_REQUEST,
                },
                error.to_string(),
            );
        }
        Err(_) => {
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transfer preparation failed",
            );
        }
    };
    let id = match mcp::new_id() {
        Ok(id) => id,
        Err(_) => {
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transfer identifier unavailable",
            );
        }
    };
    let entry = Arc::new(Entry {
        mount,
        path: spec.path,
        tail,
        size,
        sha256: sha256.clone(),
        stream_sha256,
        upload,
        overwrite: spec.overwrite,
        expires: Instant::now() + ttl,
        idle_deadline: (ttl > TTL).then(|| Mutex::new(Instant::now() + TTL)),
        lifecycle: AtomicU8::new(ACTIVE),
        phase: Arc::new(AsyncMutex::new(phase)),
    });
    {
        let mut entries = proxy
            .transports
            .transfers
            .entries
            .lock()
            .expect("transfer registry poisoned");
        let reserved: u64 = entries
            .values()
            .filter(|entry| entry.upload)
            .map(|entry| entry.size)
            .sum();
        if entries.len() >= MAX_ENTRIES || (upload && reserved.saturating_add(size) > MAX_RESERVED)
        {
            return failure(
                StatusCode::TOO_MANY_REQUESTS,
                "publisher transfer capacity reached",
            );
        }
        entries.insert(id.clone(), entry);
    }
    let mut receipt = json!({"id":id, "size":size, "sha256":sha256, "offset":0, "status":"ready", "expires_in":ttl.as_secs()});
    if size > 0 && lan::available() {
        receipt["lan_v1"] = json!(true);
    }
    if stream_sha256 {
        receipt["stream_sha256"] = json!(true);
    }
    json_response(receipt)
}

// Capture identity from an open handle, including on Windows where std metadata
// exposes file IDs only on nightly. Filesystem queries run off the async executor.
async fn file_stamp(file: &File) -> io::Result<Stamp> {
    let file = file.try_clone().await?.into_std().await;
    tokio::task::spawn_blocking(move || Stamp::of(&file))
        .await
        .map_err(|_| io::Error::other("file identity unavailable"))?
}

async fn upload(
    proxy: &Arc<Proxy>,
    entry: &Entry,
    phase: &mut Phase,
    request: Request,
) -> Response {
    let Phase::Upload(state) = phase else {
        return failure(
            StatusCode::CONFLICT,
            if matches!(phase, Phase::Complete(_)) {
                "transfer is already complete; this receipt cannot write again"
            } else {
                "transfer failed; request a new upload"
            },
        );
    };
    if request.headers().contains_key(header::CONTENT_ENCODING)
        || request.headers().contains_key(header::RANGE)
    {
        return failure(
            StatusCode::BAD_REQUEST,
            "upload requires raw bytes and Upload-Offset, without content encoding",
        );
    }
    let length = match decimal(request.headers(), "content-length") {
        Ok(Some(length)) => length,
        Ok(None) => {
            return failure(
                StatusCode::LENGTH_REQUIRED,
                "Content-Length is required for this segment",
            );
        }
        Err(()) => return failure(StatusCode::BAD_REQUEST, "invalid Content-Length"),
    };
    let offset = match decimal(request.headers(), "upload-offset") {
        Ok(offset) => offset.unwrap_or(0),
        Err(()) => return failure(StatusCode::BAD_REQUEST, "invalid Upload-Offset"),
    };
    if offset != state.offset {
        return failure(
            StatusCode::CONFLICT,
            format!("offset mismatch; current Upload-Offset is {}", state.offset),
        );
    }
    if length > entry.size.saturating_sub(state.offset) {
        return failure(
            StatusCode::PAYLOAD_TOO_LARGE,
            "segment exceeds the declared file size",
        );
    }
    let mut final_headers = request.headers().get_all(FINAL_HEADER).iter();
    let final_digest = match final_headers.next() {
        None => None,
        Some(value) => {
            let Ok(value) = value.to_str() else {
                return failure(StatusCode::BAD_REQUEST, "invalid final SHA-256");
            };
            if !entry.stream_sha256
                || !valid_hash(value)
                || final_headers.next().is_some()
                || length != 0
                || offset != entry.size
            {
                return failure(StatusCode::BAD_REQUEST, "unexpected final SHA-256");
            }
            Some(value.to_owned())
        }
    };
    let reset = async {
        if state.sealed.is_some() {
            return Ok(());
        }
        let file = state.file.as_mut().expect("active upload file");
        file.flush().await?;
        file.set_len(state.offset).await?;
        file.seek(io::SeekFrom::Start(state.offset)).await?;
        Ok::<_, io::Error>(())
    }
    .await;
    if let Err(error) = reset {
        *phase = Phase::Failed;
        return failure(StatusCode::INSUFFICIENT_STORAGE, error.to_string());
    }
    let mut received = 0u64;
    let mut stream = request.into_body().into_data_stream();
    loop {
        if entry.lifecycle.load(Ordering::Acquire) == CANCELLED || entry.expired() {
            *phase = Phase::Failed;
            return failure(StatusCode::GONE, "transfer expired or cancelled");
        }
        let chunk = match timeout(IDLE, stream.next()).await {
            Ok(Some(Ok(chunk))) => chunk,
            Ok(None) => break,
            Ok(Some(Err(_))) => {
                return failure(
                    StatusCode::BAD_REQUEST,
                    "upload interrupted; HEAD the URL before resuming",
                );
            }
            Err(_) => {
                return failure(
                    StatusCode::REQUEST_TIMEOUT,
                    "upload idle timeout; HEAD the URL before resuming",
                );
            }
        };
        if received.saturating_add(chunk.len() as u64) > length {
            *phase = Phase::Failed;
            return failure(StatusCode::PAYLOAD_TOO_LARGE, "body exceeds Content-Length");
        }
        if let Err(error) = state
            .file
            .as_mut()
            .expect("active upload file")
            .write_all(&chunk)
            .await
        {
            let message = error.to_string();
            *phase = Phase::Failed;
            return failure(StatusCode::INSUFFICIENT_STORAGE, message);
        }
        state.hash.update(&chunk);
        received += chunk.len() as u64;
        state.offset += chunk.len() as u64;
        if !chunk.is_empty() {
            entry.progress();
        }
    }
    if received != length {
        return failure(
            StatusCode::BAD_REQUEST,
            "incomplete segment; HEAD the URL before resuming",
        );
    }
    if let Err(error) = state
        .file
        .as_mut()
        .expect("active upload file")
        .sync_data()
        .await
    {
        let message = error.to_string();
        *phase = Phase::Failed;
        return failure(StatusCode::INSUFFICIENT_STORAGE, message);
    }
    if state.offset == entry.size && entry.stream_sha256 {
        let stamp = match file_stamp(state.file.as_ref().expect("active upload file")).await {
            Ok(stamp)
                if stamp.size == entry.size
                    && state.sealed.as_ref().is_none_or(|old| *old == stamp) =>
            {
                stamp
            }
            _ => {
                *phase = Phase::Failed;
                return failure(StatusCode::CONFLICT, "temporary upload changed");
            }
        };
        state.sealed = Some(stamp);
    }
    if state.offset < entry.size || (entry.stream_sha256 && final_digest.is_none()) {
        return json_response(
            json!({"status":"partial","offset":state.offset,"size":entry.size,"sha256":entry.sha256}),
        );
    }
    let hash = std::mem::replace(
        &mut state.hash,
        ring::digest::Context::new(&ring::digest::SHA256),
    )
    .finish();
    let digest = data_encoding::HEXLOWER.encode(hash.as_ref());
    if digest != final_digest.as_deref().unwrap_or(&entry.sha256) {
        *phase = Phase::Failed;
        return failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "SHA-256 mismatch; temporary upload discarded",
        );
    }
    let verified = match state.sealed.take() {
        Some(stamp) => stamp,
        None => match file_stamp(state.file.as_ref().expect("active upload file")).await {
            Ok(stamp) if stamp.size == entry.size => stamp,
            Ok(_) => {
                *phase = Phase::Failed;
                return failure(
                    StatusCode::CONFLICT,
                    "temporary file length differs from the verified upload",
                );
            }
            Err(error) => {
                *phase = Phase::Failed;
                return failure(StatusCode::INSUFFICIENT_STORAGE, error.to_string());
            }
        },
    };
    if let Some(response) = access_denial(proxy, &entry.path, true, entry.overwrite).await {
        entry.lifecycle.store(CANCELLED, Ordering::Release);
        *phase = Phase::Failed;
        return response;
    }
    if entry.expired()
        || entry
            .lifecycle
            .compare_exchange(ACTIVE, COMMITTING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        *phase = Phase::Failed;
        return failure(
            StatusCode::GONE,
            "transfer expired or cancelled before commit",
        );
    }
    drop(state.file.take());
    let staged = state.staged.take().expect("active upload staging");
    let mount = Arc::clone(&entry.mount);
    let committed =
        tokio::task::spawn_blocking(move || mount.commit_upload(staged, &verified)).await;
    match committed {
        Ok(Ok(())) => {
            entry.lifecycle.store(COMPLETE, Ordering::Release);
            *phase = Phase::Complete(digest.clone());
            json_response(
                json!({"status":"complete","offset":entry.size,"size":entry.size,"sha256":digest}),
            )
        }
        Ok(Err(error)) => {
            entry.lifecycle.store(ACTIVE, Ordering::Release);
            *phase = Phase::Failed;
            failure(StatusCode::CONFLICT, error.to_string())
        }
        Err(_) => {
            entry.lifecycle.store(ACTIVE, Ordering::Release);
            *phase = Phase::Failed;
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "commit failed; inspect target before retrying",
            )
        }
    }
}

pub(crate) fn byte_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let parse = |s: &str| -> Option<u64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    if size == 0 {
        return None;
    }
    if start.is_empty() {
        let count = parse(end)?;
        if count == 0 {
            return None;
        }
        return Some((size.saturating_sub(count), size - 1));
    }
    let start = parse(start)?;
    let end = if end.is_empty() {
        size - 1
    } else {
        parse(end)?.min(size - 1)
    };
    (start <= end && start < size).then_some((start, end))
}

async fn download(
    entry: &Arc<Entry>,
    stamp: Stamp,
    hash: Option<Arc<Mutex<PrefixHash>>>,
    request: Request,
) -> Response {
    let etag = format!("\"{}\"", entry.sha256);
    let range = if request
        .headers()
        .get(header::IF_RANGE)
        .is_some_and(|value| value != etag.as_str())
    {
        None
    } else {
        let mut values = request.headers().get_all(header::RANGE).iter();
        let value = values.next();
        if values.next().is_some() {
            return failure(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "only one byte range is supported",
            );
        }
        match value {
            None => None,
            Some(value) => match value
                .to_str()
                .ok()
                .and_then(|value| byte_range(value, entry.size))
            {
                Some(range) => Some(range),
                None => {
                    let mut response =
                        failure(StatusCode::RANGE_NOT_SATISFIABLE, "invalid byte range");
                    response.headers_mut().insert(
                        header::CONTENT_RANGE,
                        HeaderValue::from_str(&format!("bytes */{}", entry.size))
                            .expect("numeric range"),
                    );
                    return response;
                }
            },
        }
    };
    let mount = Arc::clone(&entry.mount);
    let path = entry.tail.clone();
    let expected = stamp.clone();
    let file =
        match tokio::task::spawn_blocking(move || mount.download_reader(&path, &expected)).await {
            Ok(Ok(file)) => file,
            Ok(Err(error)) => return failure(StatusCode::CONFLICT, error.to_string()),
            Err(_) => {
                return failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "download reader unavailable",
                );
            }
        };
    let entry = Arc::clone(entry);
    let mut response = stream_file(file, stamp, range, move |start, bytes| {
        if entry.lifecycle.load(Ordering::Acquire) == CANCELLED || entry.expired() {
            return Err(io::Error::other("download expired or cancelled"));
        }
        if !bytes.is_empty() {
            if let Some(hash) = &hash {
                hash.lock()
                    .expect("source digest poisoned")
                    .observe(start, bytes)?;
            }
            entry.progress();
        }
        Ok(())
    })
    .await;
    if response.status().is_success() {
        response.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(&etag).expect("hex hash"),
        );
    }
    response
}

/// Stream the same open, checked descriptor for private transfers and read-only exports.
pub(super) async fn stream_download(
    file: std::fs::File,
    stamp: Stamp,
    range: Option<(u64, u64)>,
    live: impl Fn() -> bool + Send + 'static,
) -> Response {
    stream_file(file, stamp, range, move |_, _| {
        if !live() {
            return Err(io::Error::other("download expired or cancelled"));
        }
        Ok(())
    })
    .await
}

async fn stream_file(
    file: std::fs::File,
    stamp: Stamp,
    range: Option<(u64, u64)>,
    observe: impl Fn(u64, &[u8]) -> io::Result<()> + Send + 'static,
) -> Response {
    let size = stamp.size;
    let (start, count) = range.map_or((0, size), |(start, end)| (start, end - start + 1));
    let mut file = File::from_std(file);
    if let Err(error) = file.seek(io::SeekFrom::Start(start)).await {
        return failure(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }
    let body = futures_util::stream::try_unfold(
        (file, count, stamp, observe),
        move |(mut file, remaining, stamp, observe)| async move {
            let offset = start + (count - remaining);
            if remaining == 0 {
                observe(offset, &[])?;
                if file_stamp(&file).await? != stamp {
                    return Err(io::Error::other("file changed during download"));
                }
                return Ok(None);
            }
            let mut bytes = vec![0u8; remaining.min(64 * 1024) as usize];
            let read = file.read(&mut bytes).await?;
            if read == 0 {
                return Err(io::Error::other("file truncated during download"));
            }
            bytes.truncate(read);
            observe(offset, &bytes)?;
            Ok(Some((
                Bytes::from(bytes),
                (file, remaining - read as u64, stamp, observe),
            )))
        },
    );
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(count));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Some((start, end)) = range {
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).expect("numeric range"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_bounded_and_unambiguous() {
        assert_eq!(byte_range("bytes=2-5", 10), Some((2, 5)));
        assert_eq!(byte_range("bytes=8-99", 10), Some((8, 9)));
        assert_eq!(byte_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(byte_range("bytes=3-", 10), Some((3, 9)));
        for value in [
            "bytes=0-1,4-5",
            "bytes=10-",
            "bytes=-0",
            "bytes=4-2",
            "bytes=+1-2",
            "items=0-2",
        ] {
            assert_eq!(byte_range(value, 10), None, "{value}");
        }
        assert_eq!(byte_range("bytes=0-", 0), None);
    }

    #[tokio::test]
    async fn transfers_check_node_modes_without_inheriting_directory_write_bits() {
        use crate::config::{Mount, Mounts, native::tests::Scratch};

        async fn probe(
            proxy: &Arc<Proxy>,
            action: &str,
            path: &str,
            overwrite: bool,
        ) -> StatusCode {
            forward(
                proxy,
                Request::post(ENDPOINT)
                    .body(Body::from(
                        json!({"action":action,"path":path,"overwrite":overwrite}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .status()
        }
        let scratch = Scratch::new();
        std::fs::create_dir(scratch.0.join("nested")).unwrap();
        let file = scratch.0.join("nested/note");
        std::fs::write(&file, "note").unwrap();
        let native = Arc::new(scratch.mount(false));
        let make = |mode| {
            Proxy::new(Mounts::from([
                ("/".into(), Mount::Directory),
                (
                    "/files".into(),
                    Mount::Native(native.clone()).with_mode(mode),
                ),
            ]))
        };
        let lookup = make(0o500);
        assert_eq!(
            probe(&lookup, "check_upload", "/files/new", false).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            probe(&lookup, "check_upload", "/files/nested/new", false).await,
            StatusCode::OK
        );
        assert_eq!(
            probe(&lookup, "check_upload", "/files/nested/note", true).await,
            StatusCode::OK
        );
        assert_eq!(
            probe(&lookup, "download", "/files/nested/note", false).await,
            StatusCode::OK
        );
        let blocked = make(0o400);
        assert_eq!(
            probe(&blocked, "check_upload", "/files/nested/new", false).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            probe(&blocked, "download", "/files/nested/note", false).await,
            StatusCode::FORBIDDEN
        );
        let file_only = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/note".into(),
                Mount::Native(Arc::new(NativeMount::open_auto(&file).unwrap())).with_mode(0o200),
            ),
        ]));
        assert_eq!(
            probe(&file_only, "download", "/note", false).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            probe(&file_only, "check_upload", "/note", true).await,
            StatusCode::OK
        );
    }

    #[tokio::test(start_paused = true)]
    async fn expired_and_invalidated_entries_are_not_retained() {
        let transfers = Transfers::new();
        let scratch = crate::config::native::tests::Scratch::new();
        let entry = Arc::new(Entry {
            mount: Arc::new(scratch.mount(false)),
            path: "/files/x".into(),
            tail: "x".into(),
            size: 0,
            sha256: String::new(),
            stream_sha256: false,
            upload: true,
            overwrite: false,
            expires: Instant::now() + TTL,
            idle_deadline: None,
            lifecycle: AtomicU8::new(ACTIVE),
            phase: Arc::new(AsyncMutex::new(Phase::Complete(String::new()))),
        });
        transfers
            .entries
            .lock()
            .unwrap()
            .insert("test".into(), Arc::clone(&entry));
        tokio::time::advance(TTL).await;
        transfers.reap();
        assert!(entry.lifecycle.load(Ordering::Acquire) == CANCELLED);
        assert!(transfers.entries.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod cancellation_tests;

#[cfg(test)]
mod streaming_tests;
