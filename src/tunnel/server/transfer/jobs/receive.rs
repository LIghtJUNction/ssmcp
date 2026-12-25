//! Platform-provided HTTPS file references. Never serialize the signed source URL.
use super::*;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use std::{
    fs::{self, OpenOptions},
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
};
use tokio::{
    net::{TcpStream, lookup_host},
    sync::{Semaphore, SemaphorePermit},
};
use tokio_rustls::TlsConnector;
use url::{Position, Url};

const MAX_URL_BYTES: usize = 16 * 1024;
const MAX_FILE_ID_BYTES: usize = 4096;
const MAX_VISIBLE_FILE_ID_BYTES: usize = 512;
const BUFFER_BYTES: usize = 64 * 1024;
const CONNECT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
// Each slot reserves the entire 8 GiB bound, including a paused delivery.
// This caps receiver scratch storage at 16 GiB and at one import per account.
static IMPORT_SLOTS: Semaphore = Semaphore::const_new(2);

pub(in crate::tunnel::server) fn descriptor() -> Value {
    json!({
        "name":"receive_file",
        "description":"Receive a file into an authorized native device mount without sandbox network access. Follow the client-visible file input: when it requests a local path, pass an existing absolute file path; otherwise select an accessible file through the client. The client supplies the HTTPS file reference. Raw MCP/shell calls require an expanded file object, not a bare path or ID. Never invent download URLs. Returns a background job; use shell transfer status/list/resume/cancel.",
        "_meta":{"openai/fileParams":["file"]},
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true},
        "inputSchema":{
            "type":"object","additionalProperties":false,
            "properties":{
                "file":{"type":"object","description":"Client-managed file input. Follow the host-visible parameter type; a local-path host uploads an existing absolute file path and expands it to this object. Raw MCP callers must supply the platform-provided object.","additionalProperties":false,"properties":{
                    "download_url":{"type":"string","description":"Temporary HTTPS download URL supplied by the file platform."},
                    "file_id":{"type":"string","description":"Platform file identifier; metadata, never a download URL."},
                    "mime_type":{"type":"string"},
                    "file_name":{"type":"string"}
                },"required":["download_url","file_id"]},
                "destination":{"type":"string","description":"Explicit native mounted file path: /_users/OWNER/DEVICE/MOUNT/filename (legacy /_hosts/DEVICE/MOUNT/filename is deprecated)."},
                "expected_size":{"type":"integer","minimum":0,"maximum":MAX_FILE_SIZE},
                "expected_sha256":{"type":"string","pattern":"^[0-9a-fA-F]{64}$"},
                "overwrite":{"type":"boolean","default":false}
            },
            "required":["file","destination"]
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReference {
    download_url: String,
    file_id: String,
    #[serde(rename = "mime_type")]
    _mime_type: Option<String>,
    #[serde(rename = "file_name")]
    _file_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    file: FileReference,
    destination: String,
    expected_size: Option<u64>,
    expected_sha256: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

// No Debug or Serialize: the URL is a temporary secret capability.
pub(super) struct Import {
    url: Url,
    expected_size: Option<u64>,
    pub(super) expected_sha256: Option<String>,
}

pub(super) struct Reservation {
    _permit: SemaphorePermit<'static>,
}

pub(super) struct Spool {
    reservation: Option<Arc<Reservation>>,
    file: Option<fs::File>,
    path: PathBuf,
    directory: PathBuf,
}

impl Drop for Spool {
    fn drop(&mut self) {
        // Close before removing the Windows delete-on-close file and directory.
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.directory);
    }
}

struct Connection(tokio::task::JoinHandle<()>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_documentation()
        && a != 0
        && a < 224
        && !(a == 100 && (64..=127).contains(&b))
        && !(a == 192 && b == 0 && c == 0)
        && !(a == 192 && b == 88 && c == 99)
        && !(a == 198 && (b == 18 || b == 19))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // Only ordinary global unicast. Exclude mapped IPv4, NAT64, 6to4,
    // Teredo and other special-purpose/tunnelling and documentation ranges.
    s[0] & 0xe000 == 0x2000
        && !(s[0] == 0x2001 && s[1] < 0x0200)
        && !(s[0] == 0x2001 && s[1] == 0x0db8)
        && s[0] != 0x2002
        && !(s[0] == 0x3fff && s[1] & 0xf000 == 0)
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn source_url(raw: &str) -> Result<Url, &'static str> {
    if raw.len() > MAX_URL_BYTES {
        return Err("File download URL is too long");
    }
    let url = Url::parse(raw).map_err(|_| "Invalid file download URL")?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err("File download URL must be HTTPS on port 443, without credentials or fragment");
    }
    if let Some(ip) = url
        .host_str()
        .and_then(|host| host.trim_matches(['[', ']']).parse().ok())
        && !public_ip(ip)
    {
        return Err("File source must resolve only to public addresses");
    }
    Ok(url)
}

const FILE_INPUT_HELP: &str = "File input was not expanded by the client. Use the dedicated receive_file tool with the client-advertised file input; when it requests a local path, provide an existing absolute file path. Raw MCP/shell calls require a platform-provided file object with string download_url and file_id fields.";

// Keep ordinary platform IDs recognizable; never echo paths, URLs, control
// characters or unfamiliar opaque identifiers in job receipts.
fn source_label(id: &str) -> String {
    let canonical = id
        .strip_prefix("file_")
        .or_else(|| id.strip_prefix("file-"))
        .is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        });
    if canonical && id.len() <= MAX_VISIBLE_FILE_ID_BYTES {
        format!("file:{id}")
    } else {
        format!(
            "file:sha256:{}",
            data_encoding::HEXLOWER.encode(digest::digest(&digest::SHA256, id.as_bytes()).as_ref())
        )
    }
}

fn parse_input(value: Value) -> Result<(Input, Import), &'static str> {
    let Some(file) = value.get("file") else {
        return Err(
            "Missing file input. Select a file through the client before calling receive_file.",
        );
    };
    if !file.is_object() || !file["download_url"].is_string() || !file["file_id"].is_string() {
        return Err(FILE_INPUT_HELP);
    }
    let mut input: Input = serde_json::from_value(value).map_err(
        |_| "Provide file, destination, and optional expected_size, expected_sha256, overwrite",
    )?;
    if input.destination.len() > MAX_PATH_BYTES {
        return Err("Destination path is too long");
    }
    super::super::parse_input(
        Direction::Download,
        &json!({"path":input.destination}).to_string(),
    )?;
    // This is opaque provenance metadata, not an authority, path or URL.
    // Do not reject client-specific encodings; only bound its storage cost.
    if input.file.file_id.len() > MAX_FILE_ID_BYTES {
        return Err("Platform file identifier is too long");
    }
    if input.expected_size.is_some_and(|size| size > MAX_FILE_SIZE) {
        return Err("File exceeds the 8 GiB transfer limit");
    }
    if let Some(hash) = &mut input.expected_sha256 {
        *hash = hash.to_ascii_lowercase();
        if !safe_id(hash, 64) {
            return Err("expected_sha256 must contain 64 hexadecimal digits");
        }
    }
    let import = Import {
        url: source_url(&input.file.download_url)?,
        expected_size: input.expected_size,
        expected_sha256: input.expected_sha256.clone(),
    };
    Ok((input, import))
}

fn temporary_file() -> io::Result<Spool> {
    let mut nonce = [0u8; 32];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| io::Error::other("temporary file randomness unavailable"))?;
    let directory = std::env::temp_dir().join(format!(
        "ssmcp-receive-{}",
        data_encoding::HEXLOWER.encode(&nonce)
    ));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory)?;
    let path = directory.join("body");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x04000000); // FILE_FLAG_DELETE_ON_CLOSE
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_dir(&directory);
            return Err(error);
        }
    };
    #[cfg(unix)]
    {
        if let Err(error) = fs::remove_file(&path) {
            let _ = fs::remove_dir(&directory);
            return Err(error);
        }
        // No orphan body or directory even if the receiver process crashes.
        let _ = fs::remove_dir(&directory);
    }
    Ok(Spool {
        reservation: None,
        file: Some(file),
        path,
        directory,
    })
}

async fn open_source(
    url: &Url,
) -> Result<(hyper::Response<hyper::body::Incoming>, Connection), Failure> {
    let host = url
        .host_str()
        .expect("validated source host")
        .trim_matches(['[', ']']);
    let addresses: Vec<SocketAddr> = lookup_host((host, 443))
        .await
        .map_err(|_| Failure::terminal("File source DNS lookup failed"))?
        .take(17)
        .collect();
    if addresses.is_empty()
        || addresses.len() > 16
        || addresses.iter().any(|address| !public_ip(address.ip()))
    {
        return Err(Failure::terminal(
            "File source must resolve only to public addresses",
        ));
    }
    let mut connected = None;
    for address in addresses {
        if let Ok(Ok(stream)) =
            tokio::time::timeout(CONNECT_ATTEMPT_TIMEOUT, TcpStream::connect(address)).await
        {
            let _ = stream.set_nodelay(true);
            connected = Some(stream);
            break;
        }
    }
    let stream = connected.ok_or_else(|| Failure::terminal("File source connection failed"))?;
    // Connect only to the validated numeric address, while retaining the original
    // hostname for TLS certificate verification and Host. No second DNS lookup.
    let tls = ClientConfig::builder_with_provider(Arc::new(crate::tls_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| Failure::terminal("File source TLS configuration failed"))?
        .with_root_certificates(RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Failure::terminal("Invalid file source TLS name"))?;
    let stream = TlsConnector::from(Arc::new(tls))
        .connect(name, stream)
        .await
        .map_err(|_| Failure::terminal("File source TLS verification failed"))?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Failure::terminal("File source HTTP handshake failed"))?;
    let connection = Connection(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let request = Request::builder()
        .method(Method::GET)
        .uri(&url[Position::BeforePath..Position::AfterQuery])
        .header(
            header::HOST,
            &url[Position::BeforeHost..Position::AfterPort],
        )
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close")
        .body(Body::empty())
        .map_err(|_| Failure::terminal("Invalid file source request"))?;
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| Failure::terminal("File source HTTP request failed"))?;
    Ok((response, connection))
}

async fn spool_response(
    response: Response,
    import: &Import,
    job: &Arc<Job>,
) -> Result<(Arc<Spool>, u64, String), Failure> {
    if response.status().is_redirection() {
        return Err(Failure::terminal(
            "File source redirects are not accepted; supply a fresh direct HTTPS file reference",
        ));
    }
    if response.status() != StatusCode::OK {
        return Err(Failure::terminal(format!(
            "File source returned HTTP {}; refresh an expired file reference before retrying",
            response.status().as_u16()
        )));
    }
    if response
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|value| value != "identity")
    {
        return Err(Failure::terminal(
            "Encoded file source bodies are not accepted",
        ));
    }
    let declared = number(response.headers(), "content-length");
    if declared.is_some_and(|size| size > MAX_FILE_SIZE)
        || import
            .expected_size
            .zip(declared)
            .is_some_and(|(expected, size)| expected != size)
    {
        return Err(Failure::terminal(
            "File source length exceeds the limit or differs from expected_size",
        ));
    }
    let mut staged = temporary_file()
        .map_err(|_| Failure::terminal("Receiver temporary storage unavailable"))?;
    staged.reservation = job
        .state
        .lock()
        .expect("transfer job poisoned")
        .import_permit
        .clone();
    let spool = Arc::new(staged);
    let mut stream = response.into_body().into_data_stream();
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut size = 0u64;
    while let Some(chunk) = tokio::select! {
        _ = job.cancel.cancelled() => return Err(Failure::terminal("Cancellation requested")),
        chunk = tokio::time::timeout(REQUEST_IDLE, stream.next()) => chunk
            .map_err(|_| Failure::terminal("File source made no progress for 20 seconds"))?,
    } {
        let chunk = chunk.map_err(|_| Failure::terminal("File source body was interrupted"))?;
        size = size
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| Failure::terminal("File source size overflow"))?;
        if size > MAX_FILE_SIZE || import.expected_size.is_some_and(|expected| size > expected) {
            return Err(Failure::terminal(
                "File source exceeds its expected size or the 8 GiB limit",
            ));
        }
        hash.update(&chunk);
        let destination = spool.clone();
        let offset = size - chunk.len() as u64;
        tokio::task::spawn_blocking(move || {
            let file = destination.file.as_ref().expect("open spool");
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                file.write_all_at(&chunk, offset)
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileExt;
                let mut left = chunk.as_ref();
                let mut position = offset;
                while !left.is_empty() {
                    let count = file.seek_write(left, position)?;
                    if count == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "temporary write stopped",
                        ));
                    }
                    position += count as u64;
                    left = &left[count..];
                }
                Ok::<_, io::Error>(())
            }
            #[cfg(not(any(unix, windows)))]
            {
                use std::io::{Seek, Write};
                let mut file = file.try_clone()?;
                file.seek(io::SeekFrom::Start(offset))?;
                file.write_all(&chunk)
            }
        })
        .await
        .map_err(|_| Failure::terminal("Receiver temporary storage worker failed"))?
        .map_err(|_| Failure::terminal("Receiver temporary storage write failed"))?;
        job.received.store(size, Ordering::Relaxed);
    }
    if declared.is_some_and(|length| length != size)
        || import
            .expected_size
            .is_some_and(|expected| expected != size)
    {
        return Err(Failure::terminal(
            "File source length differs from expected_size",
        ));
    }
    let sha = data_encoding::HEXLOWER.encode(hash.finish().as_ref());
    if import
        .expected_sha256
        .as_ref()
        .is_some_and(|expected| expected != &sha)
    {
        return Err(Failure::terminal(
            "File source SHA-256 differs from expected_sha256",
        ));
    }
    Ok((spool, size, sha))
}

async fn expire_import(job: &Job) -> bool {
    tokio::time::sleep_until(job.expires).await;
    job.cancel.cancel();
    let mut state = job.state.lock().expect("transfer job poisoned");
    if state.active || matches!(state.status, "complete" | "cancelled") {
        false
    } else {
        // In-flight block IO holds its own Spool/Reservation Arc. Release
        // paused storage even when the client never polls this job again.
        state.spool = None;
        state.import_permit = None;
        state.active = true;
        state.status = "cancelling";
        true
    }
}

impl Relay {
    pub(in crate::tunnel::server) async fn receive_file(
        self: &Arc<Self>,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        input: Value,
    ) -> Value {
        let (input, import) = match parse_input(input) {
            Ok(input) => input,
            Err(error) => return tool_error(error),
        };
        self.transfers
            .jobs
            .0
            .lock()
            .expect("transfer jobs poisoned")
            .retain(|_, job| job.expires > Instant::now());
        let permit = match IMPORT_SLOTS.try_acquire() {
            Ok(permit) => permit,
            Err(_) => {
                return tool_error(
                    "Receiver file import capacity reached; finish or cancel another import",
                );
            }
        };
        let client = data_encoding::HEXLOWER
            .encode(digest::digest(&digest::SHA256, bearer.as_bytes()).as_ref());
        let mut nonce = [0u8; 16];
        if SystemRandom::new().fill(&mut nonce).is_err() {
            return tool_error("Could not create file receive job");
        }
        let now = Instant::now();
        let job = Arc::new(Job {
            id: data_encoding::HEXLOWER.encode(&nonce),
            owner: key.to_owned(),
            client,
            bearer: bearer.clone(),
            audience: audience.to_owned(),
            source: source_label(&input.file.file_id),
            destination: input.destination,
            overwrite: input.overwrite,
            created: now,
            streaming: false,
            expires: now + TTL,
            cancel: CancellationToken::new(),
            retry_now: tokio::sync::Notify::new(),
            wire: crate::tunnel::WireStats::default(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            import: Some(import),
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
                import_permit: Some(Arc::new(Reservation { _permit: permit })),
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
            let own_import = jobs.values().any(|job| {
                job.owner == key
                    && job.import.is_some()
                    && job
                        .state
                        .lock()
                        .expect("transfer job poisoned")
                        .import_permit
                        .is_some()
            });
            if own_import {
                return tool_error(
                    "One file receive job per account is allowed; finish or cancel the existing import",
                );
            }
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
        let receipt = job.receipt();
        self.expire_receive(job.clone());
        self.launch_copy(job);
        output(receipt)
    }

    fn expire_receive(self: &Arc<Self>, job: Arc<Job>) {
        let weak = Arc::downgrade(self);
        let deadline = job.expires;
        let pending = Arc::downgrade(&job);
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            let Some(job) = pending.upgrade() else { return };
            let cleanup = expire_import(&job).await;
            let Some(relay) = weak.upgrade() else { return };
            relay
                .transfers
                .jobs
                .0
                .lock()
                .expect("transfer jobs poisoned")
                .remove(&job.id);
            if cleanup {
                relay.launch_copy(job);
            }
        });
    }

    async fn check_receive_destination(&self, job: &Job) -> Result<(), Failure> {
        let target = super::super::parse_input(
            Direction::Download,
            &json!({"path":job.destination}).to_string(),
        )
        .map_err(Failure::terminal)?;
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, job.bearer.clone());
        if self
            .credentials
            .bearer(&headers, Scope::Mcp, &job.audience)
            .is_none_or(|identity| identity.key() != job.owner)
        {
            return Err(Failure::terminal(
                "File receive authorization expired or was revoked",
            ));
        }
        if let Some(meter) = &self.meter {
            meter.reserve(&job.bearer, true, 0).await.map_err(|_| {
                Failure::terminal("File receive authorization or quota unavailable")
            })?;
            self.transfer_access_check(
                &job.owner,
                &job.bearer,
                &job.client,
                super::super::super::access::TransferTarget {
                    owner: target.owner.as_deref(),
                    device: &target.device,
                    path: &target.path,
                },
                Direction::Upload.permission(job.overwrite),
            )
            .await
            .map_err(|error| Failure::terminal(message(&error)))?;
        }
        let peer = self
            .wait_for_named_publisher(&job.owner, &target.device)
            .await
            .ok_or_else(|| Failure::terminal("Destination device is offline or unavailable"))?;
        let request = Request::builder()
            .method(Method::POST)
            .uri(INTERNAL_PREFIX)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"action":"check_upload","path":target.path,"overwrite":job.overwrite})
                    .to_string(),
            ))
            .expect("static destination check");
        let response = send_to_publisher(&peer, request)
            .await
            .map_err(|_| Failure::terminal("Destination permission check unavailable"))?;
        if !response.status().is_success() {
            return Err(response_error(
                response,
                "Destination permission check (upgrade the publisher if unsupported)",
            )
            .await);
        }
        let bytes = control_bytes(response.into_body(), CONTROL_LIMIT).await?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
            Failure::terminal("Invalid destination permission receipt; upgrade its publisher")
        })?;
        if value["status"] != "writable" || value["path"] != target.path {
            return Err(Failure::terminal(
                "Destination does not support file receive checks; upgrade its publisher",
            ));
        }
        Ok(())
    }

    pub(super) async fn receive_source(&self, job: &Arc<Job>) -> Result<(), Failure> {
        if job
            .state
            .lock()
            .expect("transfer job poisoned")
            .spool
            .is_some()
        {
            return Ok(());
        }
        // Native mount / read-only / overwrite checks precede any source DNS
        // lookup or request. The final upload checks all of them again.
        self.check_receive_destination(job).await?;
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        job.state.lock().expect("transfer job poisoned").status = "downloading";
        let import = job.import.as_ref().expect("file import");
        let (response, _connection) = tokio::select! {
            _ = job.cancel.cancelled() => return Err(Failure::terminal("Cancellation requested")),
            result = tokio::time::timeout(REQUEST_IDLE,open_source(&import.url)) =>
                result.map_err(|_|Failure::terminal("File source connection timed out"))??,
        };
        let (parts, body) = response.into_parts();
        let (spool, size, sha) =
            spool_response(Response::from_parts(parts, Body::new(body)), import, job).await?;
        let mut state = job.state.lock().expect("transfer job poisoned");
        state.spool = Some(spool);
        state.size = Some(size);
        state.sha256 = Some(sha);
        Ok(())
    }

    pub(super) async fn send_spooled(&self, job: &Arc<Job>) -> Result<(), Failure> {
        let (size, sha) = job.metadata();
        if job.tickets().1.is_none() {
            let (token,_,_) = self.prepare_copy_ticket(job,"upload",
                json!({"path":job.destination,"size":size,"sha256":sha,"overwrite":job.overwrite})).await?;
            job.state.lock().expect("transfer job poisoned").upload = Some(token);
        }
        if job.cancel.is_cancelled() {
            return Err(Failure::terminal("Cancellation requested"));
        }
        let upload = job.tickets().1.expect("prepared upload");
        let mut offset = match self.destination_head(job, &upload).await? {
            Destination::Complete => return Ok(()),
            Destination::Partial(offset) => offset,
        };
        let spool = job
            .state
            .lock()
            .expect("transfer job poisoned")
            .spool
            .clone()
            .expect("spooled source");
        job.state.lock().expect("transfer job poisoned").status = "running";
        loop {
            if job.cancel.is_cancelled() {
                return Err(Failure::terminal("Cancellation requested"));
            }
            let started = Instant::now();
            let count =
                (size - offset).min(job.state.lock().expect("transfer job poisoned").segment);
            let progress = job.clone();
            let body = Body::from_stream(futures_util::stream::try_unfold(
                (spool.clone(), offset, count, progress),
                |(spool, position, left, job)| async move {
                    if left == 0 {
                        return Ok::<_, io::Error>(None);
                    }
                    if job.cancel.is_cancelled() {
                        return Err(io::Error::other("cancelled"));
                    }
                    let source = spool.clone();
                    let bytes = tokio::task::spawn_blocking(move || {
                        let mut bytes = vec![0u8; BUFFER_BYTES.min(left as usize)];
                        #[cfg(unix)]
                        let count = {
                            use std::os::unix::fs::FileExt;
                            source
                                .file
                                .as_ref()
                                .expect("open spool")
                                .read_at(&mut bytes, position)?
                        };
                        #[cfg(windows)]
                        let count = {
                            use std::os::windows::fs::FileExt;
                            source
                                .file
                                .as_ref()
                                .expect("open spool")
                                .seek_read(&mut bytes, position)?
                        };
                        #[cfg(not(any(unix, windows)))]
                        let count = {
                            use std::io::{Read, Seek};
                            let mut file = source.file.as_ref().expect("open spool").try_clone()?;
                            file.seek(io::SeekFrom::Start(position))?;
                            file.read(&mut bytes)?
                        };
                        if count == 0 {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "temporary file interrupted",
                            ));
                        }
                        bytes.truncate(count);
                        Ok::<_, io::Error>(bytes)
                    })
                    .await
                    .map_err(|_| io::Error::other("temporary file reader failed"))??;
                    let count = bytes.len() as u64;
                    job.sent.fetch_add(count, Ordering::Relaxed);
                    Ok(Some((bytes, (spool, position + count, left - count, job))))
                },
            ));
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
                let mut error = response_error(response, "Destination write").await;
                if error.message.contains("body")
                    || error.message.contains("stream")
                    || error.message.contains("interrupted")
                {
                    error.retryable = true;
                }
                return Err(error);
            }
            let bytes = control_bytes(response.into_body(), CONTROL_LIMIT).await?;
            let receipt: Value = serde_json::from_slice(&bytes)
                .map_err(|_| Failure::terminal("Invalid destination receipt"))?;
            let next = offset + count;
            if receipt["size"] != size || receipt["sha256"] != sha || receipt["offset"] != next {
                return Err(Failure::terminal(
                    "Destination receipt does not match the received file",
                ));
            }
            {
                let mut state = job.state.lock().expect("transfer job poisoned");
                state.offset = next;
                if self.transfers.policy.adaptive_segments {
                    state.segment = next_segment(state.segment, started.elapsed());
                }
            }
            match receipt["status"].as_str() {
                Some("complete") if next == size => return Ok(()),
                Some("partial") if next < size => offset = next,
                _ => return Err(Failure::terminal("Invalid destination completion receipt")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_descriptor_obeys_platform_contract() {
        let tool = descriptor();
        assert_eq!(tool["_meta"]["openai/fileParams"], json!(["file"]));
        let file = &tool["inputSchema"]["properties"]["file"];
        assert_eq!(file["required"], json!(["download_url", "file_id"]));
        for name in ["download_url", "file_id", "mime_type", "file_name"] {
            assert_eq!(file["properties"][name]["type"], "string");
        }
    }

    #[test]
    fn sources_require_https_without_userinfo_or_redirect_tricks() {
        assert!(source_url("https://files.example.test/a?signature=private").is_ok());
        for url in [
            "http://example.com/a",
            "file:///tmp/a",
            "https://user:pass@example.com/a",
            "https://example.com:444/a",
            "https://example.com/a#fragment",
            "https://127.0.0.1/a",
            "https://[::1]/a",
            "https://[::ffff:8.8.8.8]/a",
        ] {
            assert!(source_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn public_addresses_exclude_internal_reserved_and_tunnel_ranges() {
        for ip in [
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "192.0.0.8",
            "192.88.99.1",
            "198.18.0.1",
            "198.51.100.1",
            "224.0.0.1",
            "240.0.0.1",
            "::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "fc00::1",
            "fe80::1",
            "2001::1",
            "2001:db8::1",
            "2002:808:808::1",
            "3fff::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn unexpanded_file_inputs_explain_the_client_adapter_without_echoing_inputs() {
        for file in [
            json!("file_00000000000000000000000000000001"),
            json!("/workspace/private-photo.jpg"),
            json!("sandbox:/mnt/data/private-photo.jpg"),
            json!("sediment://private-file"),
            Value::Null,
            json!({"file_id":"file_123"}),
            json!({"download_url":"https://example.com/file?signature=private"}),
            json!({"download_url":17,"file_id":"file_123"}),
            json!({"download_url":"https://example.com/file?signature=private","file_id":17}),
        ] {
            let error = parse_input(json!({
                "file":file,"destination":"/_hosts/light/files/exact.bin"
            }))
            .err()
            .unwrap();
            assert_eq!(error, FILE_INPUT_HELP);
            assert!(!error.contains("private"));
        }
        assert_eq!(
            parse_input(json!({"destination":"/_hosts/light/files/exact.bin"}))
                .err()
                .unwrap(),
            "Missing file input. Select a file through the client before calling receive_file."
        );
    }

    #[test]
    fn opaque_file_identifiers_do_not_block_authorized_transfers_or_leak() {
        for file_id in [
            "",
            "/workspace/private-photo.jpg",
            "artifact://private/视频.mp4",
            "file_unsafe\nprivate",
            "https://example.com/file?signature=private",
        ] {
            let (input, _) = parse_input(json!({
                "file":{"download_url":"https://example.com/file?signature=private","file_id":file_id},
                "destination":"/_hosts/light/files/exact.bin"
            }))
            .unwrap();
            let label = source_label(&input.file.file_id);
            assert!(label.starts_with("file:sha256:"));
            assert_eq!(label.len(), "file:sha256:".len() + 64);
            assert!(!label.contains("private"));
            assert_eq!(label, source_label(file_id));
        }
        assert_eq!(source_label("file_123"), "file:file_123");
        assert_eq!(source_label("file-abc123"), "file:file-abc123");
    }

    #[test]
    fn oversized_file_identifiers_are_rejected_without_echoing_input() {
        let error = parse_input(json!({
            "file":{"download_url":"https://example.com/file?signature=private","file_id":"private".repeat(MAX_FILE_ID_BYTES)},
            "destination":"/_hosts/light/files/exact.bin"
        }))
        .err()
        .unwrap();
        assert_eq!(error, "Platform file identifier is too long");
    }

    #[test]
    fn receive_input_never_uses_file_name_as_a_path() {
        let value = json!({"file":{"download_url":"https://example.com/x","file_id":"file_123","file_name":"../../bad","mime_type":"video/mp4"},
            "destination":"/_hosts/light/files/exact.bin","expected_size":0,
            "expected_sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"});
        let (input, _) = parse_input(value).unwrap();
        assert_eq!(input.destination, "/_hosts/light/files/exact.bin");
        assert_eq!(
            input.expected_sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(parse_input(json!({"file":{"download_url":"https://example.com/x","file_id":"file_123"},"destination":"/_hosts/light/files/../x"})).is_err());
    }

    #[test]
    fn private_spool_is_removed_on_drop() {
        let spool = temporary_file().unwrap();
        let path = spool.path.clone();
        let dir = spool.directory.clone();
        drop(spool);
        assert!(!path.exists());
        assert!(!dir.exists());
    }

    fn test_job(expected_size: Option<u64>, expected_sha256: Option<String>) -> Arc<Job> {
        let now = Instant::now();
        Arc::new(Job {
            id: "test-receive".to_owned(),
            owner: "test".to_owned(),
            client: "client".to_owned(),
            bearer: HeaderValue::from_static("Bearer test"),
            audience: "https://example.test/mcp".to_owned(),
            source: "file:test".to_owned(),
            destination: "/_hosts/light/files/test.bin".to_owned(),
            overwrite: false,
            created: now,
            streaming: false,
            expires: now + TTL,
            cancel: CancellationToken::new(),
            retry_now: tokio::sync::Notify::new(),
            wire: crate::tunnel::WireStats::default(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            import: Some(Import {
                url: source_url("https://example.test/file?private=secret").unwrap(),
                expected_size,
                expected_sha256,
            }),
            state: Mutex::new(State {
                lan: LanState::default(),
                status: "downloading",
                active: true,
                size: None,
                sha256: None,
                retries: 0,
                retry_at: None,
                segment: SEGMENT_BYTES,
                offset: 0,
                download: None,
                upload: None,
                error: None,
                spool: None,
                import_permit: None,
            }),
        })
    }

    #[tokio::test]
    async fn streamed_body_is_hashed_and_source_verified_only_after_comparison() {
        let bytes = b"hello from a file";
        let sha = data_encoding::HEXLOWER.encode(digest::digest(&digest::SHA256, bytes).as_ref());
        let job = test_job(Some(bytes.len() as u64), Some(sha.clone()));
        assert_eq!(job.receipt()["source_verified"], false);
        let response = Response::builder()
            .status(StatusCode::OK)
            .body(Body::from(bytes.to_vec()))
            .unwrap();
        let (spool, size, actual) = spool_response(response, job.import.as_ref().unwrap(), &job)
            .await
            .unwrap();
        assert_eq!(size, bytes.len() as u64);
        assert_eq!(actual, sha);
        {
            let mut state = job.state.lock().unwrap();
            state.size = Some(size);
            state.sha256 = Some(actual);
            state.spool = Some(spool);
        }
        assert_eq!(job.receipt()["source_verified"], true);
        assert_eq!(job.received.load(Ordering::Relaxed), bytes.len() as u64);
        assert!(!job.receipt().to_string().contains("private=secret"));
    }

    #[tokio::test]
    async fn bad_digest_size_and_declared_limit_never_claim_verification() {
        let job = test_job(None, Some("0".repeat(64)));
        let response = Response::builder()
            .status(200)
            .body(Body::from("wrong"))
            .unwrap();
        let result = spool_response(response, job.import.as_ref().unwrap(), &job).await;
        assert!(result.is_err());
        assert_eq!(job.receipt()["source_verified"], false);
        let job = test_job(Some(2), None);
        let response = Response::builder()
            .status(200)
            .body(Body::from("over"))
            .unwrap();
        assert!(
            spool_response(response, job.import.as_ref().unwrap(), &job)
                .await
                .is_err()
        );
        let job = test_job(None, None);
        let response = Response::builder()
            .status(200)
            .header(header::CONTENT_LENGTH, MAX_FILE_SIZE + 1)
            .body(Body::empty())
            .unwrap();
        assert!(
            spool_response(response, job.import.as_ref().unwrap(), &job)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn source_errors_and_redirects_do_not_echo_source_or_response_secrets() {
        for code in [302, 403, 404, 500] {
            let job = test_job(None, None);
            let response = Response::builder()
                .status(code)
                .header(header::LOCATION, "http://127.0.0.1/secret")
                .body(Body::from("private=secret"))
                .unwrap();
            let error = spool_response(response, job.import.as_ref().unwrap(), &job)
                .await
                .err()
                .unwrap();
            assert!(!error.message.contains("secret"));
            assert!(!error.message.contains("127.0.0.1"));
        }
    }

    #[tokio::test]
    async fn cancelled_source_stream_stops_without_waiting_for_bytes() {
        let job = test_job(None, None);
        job.cancel.cancel();
        let body = Body::from_stream(futures_util::stream::pending::<Result<Vec<u8>, io::Error>>());
        let response = Response::builder().status(200).body(body).unwrap();
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            spool_response(response, job.import.as_ref().unwrap(), &job),
        )
        .await;
        assert!(result.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn paused_import_deadline_releases_spool_and_quota_without_client_polling() {
        static SLOTS: Semaphore = Semaphore::const_new(1);
        let job = test_job(None, None);
        let reservation = Arc::new(Reservation {
            _permit: SLOTS.try_acquire().unwrap(),
        });
        let mut spool = temporary_file().unwrap();
        spool.reservation = Some(reservation.clone());
        {
            let mut state = job.state.lock().unwrap();
            state.status = "paused";
            state.active = false;
            state.spool = Some(Arc::new(spool));
            state.import_permit = Some(reservation);
        }
        assert_eq!(SLOTS.available_permits(), 0);
        let waiting = job.clone();
        let expiry = tokio::spawn(async move { expire_import(&waiting).await });
        tokio::time::advance(TTL + Duration::from_secs(1)).await;
        assert!(expiry.await.unwrap());
        assert_eq!(SLOTS.available_permits(), 1);
        assert!(job.cancel.is_cancelled());
        assert!(job.state.lock().unwrap().spool.is_none());
    }

    #[test]
    fn confirmed_terminal_receipt_releases_receive_capacity_immediately() {
        static SLOTS: Semaphore = Semaphore::const_new(1);
        for status in ["complete", "cancelled", "failed"] {
            let job = test_job(None, None);
            let reservation = Arc::new(Reservation {
                _permit: SLOTS.try_acquire().unwrap(),
            });
            let mut spool = temporary_file().unwrap();
            spool.reservation = Some(reservation.clone());
            {
                let mut state = job.state.lock().unwrap();
                state.size = Some(0);
                state.sha256 = Some("0".repeat(64));
                state.import_permit = Some(reservation);
                state.spool = Some(Arc::new(spool));
            }
            assert_eq!(SLOTS.available_permits(), 0);
            job.finish(status, None);
            assert_eq!(job.receipt()["status"], status);
            assert_eq!(SLOTS.available_permits(), 1);
            assert!(job.state.lock().unwrap().spool.is_none());
        }
    }
}
