use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::Result;

const STATUS_FILE: &str = "status.json";

pub(super) fn rotate_log(path: &Path, mut input: impl Read, limit: u64) -> Result<()> {
    fn open(path: &Path) -> io::Result<fs::File> {
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)
    }

    fn rotated(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        name.into()
    }

    let first = rotated(path, ".1");
    let second = rotated(path, ".2");
    let mut file = open(path)?;
    let mut size = file.metadata()?.len();
    let mut buffer = [0; 8192];
    loop {
        let length = input.read(&mut buffer)?;
        if length == 0 {
            return Ok(());
        }
        let mut data = &buffer[..length];
        while !data.is_empty() {
            if size >= limit {
                drop(file);
                match fs::rename(&first, &second) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                fs::rename(path, &first)?;
                file = open(path)?;
                size = 0;
            }
            let length = data.len().min((limit - size) as usize);
            file.write_all(&data[..length])?;
            data = &data[length..];
            size += length as u64;
        }
    }
}

fn latest_log(path: &Path) -> io::Result<String> {
    const LOG_VIEW_BYTES: u64 = 16 * 1024;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let start = file.metadata()?.len().saturating_sub(LOG_VIEW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(LOG_VIEW_BYTES).read_to_end(&mut bytes)?;
    let complete = if start == 0 {
        &bytes
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.as_slice(), |newline| &bytes[newline + 1..])
    };
    Ok(String::from_utf8_lossy(complete).into_owned())
}

fn configured_publisher(
    path: &Path,
    contents: &str,
) -> Result<Option<(String, crate::config::Host)>> {
    let config = crate::config::Config::parse(path, contents)?;
    let Some(target) = config.background_target() else {
        return Ok(None);
    };
    let target = target.to_owned();
    config.resolve_publisher(path, &target).map(Some)
}

const CONFIG_NOTE: &str = "# Starting the service opens browser authorization when needed.";

fn remove_stock_background(original: &str, config: &mut toml_edit::DocumentMut) {
    // Older Android templates wrote their unconfigured example as an active target.
    let stock_header = original.lines().any(|line| {
        matches!(
            line,
            "# Set a connection name and server, then select Start service in the Action menu."
                | "# Set a connection name and server, then use Sign in with GitHub in the Action menu."
        )
    });
    if !stock_header
        || !config
            .iter()
            .all(|(key, _)| matches!(key, "background" | "mounts"))
    {
        return;
    }
    let stock_target = config
        .get("background")
        .and_then(|item| item.as_table_like())
        .filter(|table| table.len() == 1)
        .and_then(|table| table.get("target"))
        .and_then(|item| item.as_str())
        .and_then(|target| target.split_once('@'))
        .is_some_and(|(name, _)| matches!(name, "your-name" | "your-connection-name"));
    if stock_target {
        config.remove("background");
    }
}

fn without_publisher(document: &mut toml_edit::DocumentMut) {
    if let Some(hosts) = document
        .get_mut("hosts")
        .and_then(|value| value.as_table_like_mut())
    {
        for (_, host) in hosts.iter_mut() {
            if let Some(profile) = host.as_table_like_mut() {
                profile.remove("publisher");
            }
        }
    }
}

pub(super) fn upgrade_config(path: &Path, defaults: &Path) -> Result<()> {
    use toml_edit::DocumentMut;

    let original = fs::read_to_string(path)?;
    let cleaned = original
        .lines()
        .filter(|line| {
            !line.trim_start().starts_with("# token_env")
                && !line.trim_start().starts_with("# publisher")
                && !line.starts_with("# For a token issued by your receiver")
                && !line.starts_with("# and uncomment the matching host profile.")
                && *line != "# SSMCP uses OAuth. Run ssmcp login with the configured connection before starting."
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut config = cleaned.parse::<DocumentMut>()?;
    without_publisher(&mut config);
    remove_stock_background(&original, &mut config);
    let stock = original
        .contains("# SSMCP Android publisher. Edit the receiving account in start.sh.")
        && config.as_table().iter().all(|(key, item)| {
            key == "mounts"
                && item.as_table_like().is_some_and(|mounts| {
                    mounts.iter().all(|(path, value)| {
                        path == "/bin/!sh" && value.as_str() == Some("!/system/bin/sh")
                    })
                })
        });
    let updated = if stock {
        fs::read_to_string(defaults)?
    } else {
        if let Some(hosts) = config
            .get_mut("hosts")
            .and_then(|item| item.as_table_like_mut())
        {
            for (_, host) in hosts.iter_mut() {
                if let Some(profile) = host.as_table_like_mut() {
                    profile.remove("token_env");
                }
            }
        }
        let mut updated = config.to_string();
        if !updated.contains(CONFIG_NOTE) {
            updated.insert(0, '\n');
            updated.insert_str(0, CONFIG_NOTE);
        }
        if !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated
    };
    if updated != original {
        atomic_write(path, updated.as_bytes(), 0o600)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Locale {
    English,
    Chinese,
}

impl Locale {
    fn for_tag(tag: &str) -> Self {
        match tag.split(['-', '_', '.']).next() {
            Some("zh") => Self::Chinese,
            _ => Self::English,
        }
    }

    fn messages(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let text = match self {
            Self::English => include_str!("android-en.txt"),
            Self::Chinese => include_str!("android-zh-CN.txt"),
        };
        text.lines().filter_map(|line| line.split_once('='))
    }

    fn text(self, key: &str) -> &'static str {
        self.messages()
            .find_map(|(name, value)| (name == key).then_some(value))
            .expect("missing Android locale key")
    }
}

pub(super) struct Status {
    module: PathBuf,
    state: PathBuf,
    locale: Locale,
}

impl Status {
    pub(super) fn new(module: PathBuf, state: PathBuf) -> Self {
        let language = std::env::var("SSMCP_LANG").unwrap_or_default();
        Self {
            module,
            state,
            locale: Locale::for_tag(&language),
        }
    }

    pub(super) fn update(&self, state: &str, server: Option<&str>) -> Result<()> {
        let description = match (state, server) {
            ("connected", Some(server)) if !server.contains(['\r', '\n']) => self
                .locale
                .text("status_connected")
                .replace("{server}", server),
            ("connecting", None) => self.locale.text("status_connecting").to_owned(),
            ("stopped", None) => self.locale.text("status_stopped").to_owned(),
            ("failed", None) => self.locale.text("status_failed").to_owned(),
            _ => return Err("invalid Android status".into()),
        };
        let data = json!({"state": state, "server": server, "description": description});
        atomic_write(
            &self.state.join(STATUS_FILE),
            &serde_json::to_vec(&data)?,
            0o600,
        )?;
        let metadata = self.module.join("module.prop");
        let current = fs::read_to_string(&metadata)?;
        let mut updated = String::new();
        for line in current.lines() {
            if !line.starts_with("description=") {
                updated.push_str(line);
                updated.push('\n');
            }
        }
        updated.push_str(&format!("description={description}\n"));
        if updated != current {
            atomic_write(&metadata, updated.as_bytes(), 0o644)?;
        }
        Ok(())
    }

    fn read(&self) -> Value {
        let active = fs::read_to_string(self.state.join("supervisor.pid"))
            .ok()
            .and_then(|identity| {
                let (pid, start) = identity.trim().split_once(' ')?;
                let pid = pid.parse::<u32>().ok().filter(|pid| *pid > 1)?;
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let actual = stat.rsplit_once(") ")?.1.split_whitespace().nth(19)?;
                Some(actual == start)
            })
            .unwrap_or(false);
        if active
            && let Ok(bytes) = fs::read(self.state.join(STATUS_FILE))
            && let Ok(status) = serde_json::from_slice(&bytes)
        {
            return status;
        }
        json!({"state": "stopped", "server": null, "description": self.locale.text("status_stopped")})
    }
}

fn nonce() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "random source unavailable")?;
    Ok(data_encoding::HEXLOWER.encode(&bytes))
}

fn atomic_write(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let temp = path.with_file_name(format!(".ssmcp-{}", nonce()?));
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(&temp)?;
        file.write_all(contents)?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    Ok(result?)
}

#[cfg(target_os = "android")]
pub(crate) use runtime::{Connection, PublisherStatus};
#[cfg(target_os = "android")]
pub(super) use runtime::{menu, start};

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod runtime {
    use std::{
        process::Stdio,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use super::*;
    use crate::publisher_oauth::{Browser, Session};
    use crate::server_trust::{Store, UntrustedServer};
    use axum::{
        Router,
        extract::{DefaultBodyLimit, State},
        http::{HeaderMap, StatusCode, header},
        response::{Html, IntoResponse, Response},
        routing::{get, post},
    };
    use tokio::{net::TcpListener, process::Command, sync::Mutex as AsyncMutex, time::timeout};

    const GUIDE: &str =
        "https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md";
    const CONFIG_LIMIT: u64 = 128 * 1024;

    #[derive(Debug)]
    struct MissingPublisher;

    impl std::fmt::Display for MissingPublisher {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Configure [background].target as name@host in config.toml before starting the service")
        }
    }

    impl std::error::Error for MissingPublisher {}

    fn read_config(path: &Path) -> Result<String> {
        let mut config = String::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?
            .take(CONFIG_LIMIT + 1)
            .read_to_string(&mut config)?;
        if config.len() as u64 > CONFIG_LIMIT {
            return Err("config.toml exceeds 128 KiB".into());
        }
        Ok(config)
    }

    fn control_lock(state: &Path) -> Result<fs::File> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(state.join("control.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err("invalid Android control lock".into());
        }
        lock.try_lock()?;
        Ok(lock)
    }

    fn json_response(status: StatusCode, value: Value) -> Response {
        (
            status,
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::CONTENT_TYPE, "application/json"),
            ],
            value.to_string(),
        )
            .into_response()
    }

    #[cfg(target_os = "android")]
    #[derive(Clone)]
    pub(crate) struct PublisherStatus(Arc<Mutex<PublisherState>>);

    #[cfg(target_os = "android")]
    struct PublisherState {
        status: Status,
        server: String,
        connections: usize,
    }

    #[cfg(target_os = "android")]
    impl PublisherStatus {
        pub(crate) fn from_env(server: String) -> Option<Self> {
            let module = PathBuf::from(std::env::var_os("SSMCP_ANDROID_MODULE")?);
            let state = PathBuf::from(std::env::var_os("SSMCP_STATE")?);
            Some(Self(Arc::new(Mutex::new(PublisherState {
                status: Status::new(module, state),
                server,
                connections: 0,
            }))))
        }

        pub(crate) fn connected(&self) -> Connection {
            let mut state = self.0.lock().expect("Android connection status");
            state.connections += 1;
            if state.connections == 1
                && let Err(error) = state.status.update("connected", Some(&state.server))
            {
                eprintln!("ssmcp: cannot update Android status: {error}");
            }
            Connection(self.clone())
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) struct Connection(PublisherStatus);
    #[cfg(target_os = "android")]
    impl Drop for Connection {
        fn drop(&mut self) {
            let mut state = self.0.0.lock().expect("Android connection status");
            state.connections -= 1;
            if state.connections == 0
                && let Err(error) = state.status.update("connecting", None)
            {
                eprintln!("ssmcp: cannot update Android status: {error}");
            }
        }
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TrustDecision {
        challenge: String,
        authority: String,
        fingerprint: String,
    }

    struct PendingTrust {
        challenge: String,
        peer: UntrustedServer,
        config: String,
    }

    impl PendingTrust {
        fn matches(&self, decision: &TrustDecision) -> bool {
            self.challenge == decision.challenge
                && self.peer.authority == decision.authority
                && self.peer.fingerprint == decision.fingerprint
        }

        fn value(&self) -> Value {
            json!({
                "challenge": self.challenge,
                "authority": self.peer.authority,
                "fingerprint": self.peer.fingerprint,
                "purpose": self.peer.purpose,
            })
        }
    }

    struct Menu {
        status: Status,
        token: String,
        host: String,
        operation: Arc<AsyncMutex<()>>,
        start: Mutex<Value>,
        pending_trust: Mutex<Option<PendingTrust>>,
    }

    impl Menu {
        fn accepts(&self, headers: &HeaderMap) -> bool {
            headers
                .get(header::HOST)
                .is_some_and(|host| host == self.host.as_str())
                && headers
                    .get(header::ORIGIN)
                    .is_none_or(|origin| origin == format!("http://{}", self.host).as_str())
        }

        fn authorized(&self, headers: &HeaderMap) -> bool {
            self.accepts(headers)
                && headers
                    .get(header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("Bearer "))
                    .is_some_and(|token| token == self.token)
        }

        async fn control(&self, action: &str, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let _guard = self.operation.lock().await;
            let reset = action == "reset";
            let mut command = Command::new("/system/bin/sh");
            command
                .arg(self.status.module.join("control.sh"))
                .arg(action)
                .env("SSMCP_STATE", &self.status.state)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                // A state reset must finish even if the browser menu expires.
                .kill_on_drop(!reset);
            let result = if reset {
                Ok(command.status().await)
            } else {
                timeout(Duration::from_secs(12), command.status()).await
            };
            if matches!(result, Ok(Ok(status)) if status.success()) {
                self.pending_trust
                    .lock()
                    .expect("Android server trust")
                    .take();
                if reset {
                    *self.start.lock().expect("Android start status") = Value::Null;
                }
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        }

        fn config(&self, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            match read_config(&self.status.state.join("config.toml")) {
                Ok(contents) => ([(header::CACHE_CONTROL, "no-store")], contents).into_response(),
                Err(error) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({"detail": error.to_string()}),
                ),
            }
        }

        fn save_config(&self, headers: &HeaderMap, contents: &str) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if contents.len() as u64 > CONFIG_LIMIT {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            }
            let Ok(_lock) = control_lock(&self.status.state) else {
                return StatusCode::CONFLICT.into_response();
            };
            let path = self.status.state.join("config.toml");
            let result = (|| -> Result<String> {
                let mut document = contents.parse::<toml_edit::DocumentMut>()?;
                without_publisher(&mut document);
                let updated = document.to_string();
                crate::config::Config::parse(&path, &updated)?;
                atomic_write(&path, updated.as_bytes(), 0o600)?;
                Ok(updated)
            })();
            match result {
                Ok(updated) => {
                    self.pending_trust
                        .lock()
                        .expect("Android server trust")
                        .take();
                    *self.start.lock().expect("Android start status") = Value::Null;
                    ([(header::CACHE_CONTROL, "no-store")], updated).into_response()
                }
                Err(error) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({"detail": error.to_string()}),
                ),
            }
        }

        fn trust_decision(&self, headers: &HeaderMap, contents: &str, approve: bool) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if contents.len() > 2048 {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            }
            let Ok(decision) = serde_json::from_str::<TrustDecision>(contents) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let Ok(_operation) = self.operation.try_lock() else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            let Ok(_lock) = control_lock(&self.status.state) else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            let mut pending = self.pending_trust.lock().expect("Android server trust");
            let Some(observed) = pending.as_ref().filter(|peer| peer.matches(&decision)) else {
                return json_response(StatusCode::CONFLICT, json!({"key": "trust_stale"}));
            };
            let unchanged = read_config(&self.status.state.join("config.toml"))
                .is_ok_and(|current| current == observed.config);
            if !unchanged {
                pending.take();
                *self.start.lock().expect("Android start status") = Value::Null;
                return json_response(StatusCode::CONFLICT, json!({"key": "trust_stale"}));
            }
            if approve {
                // Use the module's explicit state root, never the root manager's HOME.
                let result = Store::at(self.status.state.join(".local/state/ssmcp"))
                    .and_then(|store| store.approve(&observed.peer));
                if let Err(error) = result {
                    pending.take();
                    return json_response(
                        StatusCode::CONFLICT,
                        json!({"key": "trust_failure", "detail": error.to_string()}),
                    );
                }
            }
            pending.take();
            *self.start.lock().expect("Android start status") = json!({
                "key": if approve { "trust_saved" } else { "trust_cancelled" }
            });
            StatusCode::NO_CONTENT.into_response()
        }

        async fn prepare_start(&self) -> Result<()> {
            {
                let _lock = control_lock(&self.status.state)
                    .map_err(|_| "another module operation is in progress")?;
                let path = self.status.state.join("config.toml");
                let contents = read_config(&path)?;
                if let Err(error) =
                    prepare_publisher(&self.status.state, &contents, Browser::AndroidMenu).await
                {
                    if let Some(peer) = error.downcast_ref::<UntrustedServer>() {
                        *self.pending_trust.lock().expect("Android server trust") =
                            Some(PendingTrust {
                                challenge: nonce()?,
                                peer: peer.clone(),
                                config: contents,
                            });
                    }
                    return Err(error);
                }
            }
            Ok(())
        }

        async fn start_flow(&self) -> Result<()> {
            self.prepare_start().await?;
            launch_publisher(
                &self.status.module,
                &self.status.state,
                Browser::AndroidMenu,
            )
            .await
        }

        fn start(self: Arc<Self>, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(operation) = self.operation.clone().try_lock_owned() else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            self.pending_trust
                .lock()
                .expect("Android server trust")
                .take();
            *self.start.lock().expect("Android start status") = json!({"key": "start_pending"});
            tokio::spawn(async move {
                let _operation = operation;
                let result = self.start_flow().await;
                let feedback = match result {
                    Ok(()) => json!({"key": "start_success"}),
                    Err(_)
                        if self
                            .pending_trust
                            .lock()
                            .expect("Android server trust")
                            .is_some() =>
                    {
                        json!({"key": "trust_required"})
                    }
                    Err(error) if error.is::<MissingPublisher>() => {
                        json!({"key": "publisher_missing_target"})
                    }
                    Err(error) => json!({"key": "start_failure", "detail": error.to_string()}),
                };
                *self.start.lock().expect("Android start status") = feedback;
            });
            StatusCode::ACCEPTED.into_response()
        }
    }

    async fn prepare_publisher(state: &Path, contents: &str, browser: Browser) -> Result<()> {
        let path = state.join("config.toml");
        let (destination, host) = configured_publisher(&path, contents)?.ok_or(MissingPublisher)?;
        Session::for_android(&destination, &host, state, browser)
            .await?
            .ensure_authorized(browser)
            .await?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub(in crate::client) async fn start(
        module: &Path,
        state: &Path,
        browser: Browser,
    ) -> Result<()> {
        {
            let _lock =
                control_lock(state).map_err(|_| "another module operation is in progress")?;
            let path = state.join("config.toml");
            prepare_publisher(state, &read_config(&path)?, browser).await?;
        }
        launch_publisher(module, state, browser).await
    }

    async fn launch_publisher(module: &Path, state: &Path, browser: Browser) -> Result<()> {
        let mut command = Command::new("/system/bin/sh");
        command
            .arg(module.join("control.sh"))
            .arg("start")
            .env("SSMCP_STATE", state)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if matches!(browser, Browser::AndroidMenu) {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        if !timeout(Duration::from_secs(12), command.status())
            .await??
            .success()
        {
            return Err("Android publisher could not be started".into());
        }
        Ok(())
    }

    fn router(context: Arc<Menu>) -> Router {
        Router::new()
            .route("/", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                if !menu.accepts(&headers) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                ([
                    (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'"),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ], Html(include_str!("android-menu.html").replace("SSMCP_GUIDE_URL", GUIDE))).into_response()
            }))
            .route("/menu.js", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                if !menu.accepts(&headers) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                let catalog = |locale: Locale| locale.messages().collect::<std::collections::BTreeMap<_, _>>();
                let locales = json!({"en": catalog(Locale::English), "zh-CN": catalog(Locale::Chinese)});
                ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("android-menu.js").replace("SSMCP_LOCALES", &locales.to_string())).into_response()
            }))
            .route("/status", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                if !menu.authorized(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let mut status = menu.status.read();
                status["start"] = menu.start.lock().expect("Android start status").clone();
                status["trust"] = menu.pending_trust.lock().expect("Android server trust")
                    .as_ref().map(PendingTrust::value).unwrap_or(Value::Null);
                let log = menu.status.state.join("service.log");
                let recent = tokio::task::spawn_blocking(move || latest_log(&log)).await;
                match recent {
                    Ok(Ok(text)) => status["log"] = json!(text),
                    Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => {},
                    _ => status["logError"] = json!(true),
                }
                ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
                    status.to_string()).into_response()
            }))
            .route("/config", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.config(&headers)
            }).put(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.save_config(&headers, &contents)
            }))
            .route("/start", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.start(&headers)
            }))
            .route("/stop", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.control("stop", &headers).await
            }))
            .route("/reset", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.control("reset", &headers).await
            }))
            .route("/trust/approve", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.trust_decision(&headers, &contents, true)
            }).layer(DefaultBodyLimit::max(2048)))
            .route("/trust/reject", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.trust_decision(&headers, &contents, false)
            }).layer(DefaultBodyLimit::max(2048)))
            .with_state(context)
    }

    #[cfg(target_os = "android")]
    pub(in crate::client) async fn menu(module: PathBuf, state: PathBuf) -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let host = listener.local_addr()?.to_string();
        let context = Arc::new(Menu {
            status: Status::new(module, state),
            token: nonce()?,
            host,
            operation: Arc::new(AsyncMutex::new(())),
            start: Mutex::new(Value::Null),
            pending_trust: Mutex::new(None),
        });
        let url = format!("http://{}/#{}", context.host, context.token);
        let router = router(context.clone());
        let browser = Command::new("/system/bin/am")
            .args([
                "start",
                "--user",
                "current",
                "-a",
                "android.intent.action.VIEW",
                "-d",
                &url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut browser = browser;
        let server = axum::serve(listener, router);
        tokio::select! {
            result = server => result?,
            result = async {
                if !timeout(Duration::from_secs(10), browser.wait()).await??.success() {
                    return Err("cannot open SSMCP action in the Android browser".into());
                }
                loop {
                    tokio::time::sleep(Duration::from_mins(5)).await;
                    if !context.start.lock().expect("Android start status")["key"].as_str().is_some_and(|key| key == "start_pending") {
                        break;
                    }
                }
                Ok::<(), crate::Error>(())
            } => result?,
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        include!("android-menu-tests.rs");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_log_keeps_current_and_two_rotations() {
        let directory = std::env::temp_dir().join(format!("ssmcp-log-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let log = directory.join("service.log");
        rotate_log(&log, &b"abcdefghijklmn"[..], 4).unwrap();
        rotate_log(&log, &b"opq"[..], 4).unwrap();
        assert_eq!(fs::read(&log).unwrap(), b"q");
        assert_eq!(fs::read(directory.join("service.log.1")).unwrap(), b"mnop");
        assert_eq!(fs::read(directory.join("service.log.2")).unwrap(), b"ijkl");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn upgrade_refreshes_stock_but_keeps_custom_mounts_and_removes_manual_login() {
        let directory = std::env::temp_dir().join(format!("ssmcp-config-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let config = directory.join("config.toml");
        let defaults = directory.join("defaults.toml");
        fs::write(
            &config,
            "# SSMCP Android publisher. Edit the receiving account in start.sh.\n[mounts]\n",
        )
        .unwrap();
        let bundled = "# Starting the service opens browser authorization when needed.\n[mounts]\n\"/bin/!sh\" = \"!/system/bin/sh\"\n";
        fs::write(&defaults, bundled).unwrap();
        upgrade_config(&config, &defaults).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), bundled);
        fs::write(
            &config,
            r#"[hosts."me@example.org"]
alias = "phone"
token_env = "SSMCP_TOKEN"
[mounts]
"/custom" = "meta" # keep
"#,
        )
        .unwrap();
        upgrade_config(&config, &defaults).unwrap();
        let updated = fs::read_to_string(&config).unwrap();
        assert!(updated.contains("alias = \"phone\"") && updated.contains(" # keep"));
        assert!(
            updated.contains(CONFIG_NOTE)
                && !updated.contains("token_env")
                && !updated.contains("/bin/!sh")
        );
        upgrade_config(&config, &defaults).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), updated);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn log_view_only_reads_recent_complete_lines() {
        let directory = std::env::temp_dir().join(format!("ssmcp-log-view-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("service.log");
        let body = format!("{}\nconnected\n", "x".repeat(17_000));
        fs::write(&path, body).unwrap();
        assert_eq!(latest_log(&path).unwrap(), "connected\n");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_start_requires_a_saved_connection() {
        let path = Path::new("/data/adb/ssmcp/config.toml");
        assert!(configured_publisher(path, "[mounts]").unwrap().is_none());
        let config = r#"
[background]
target = "phone"
[hosts."your-name@relay.example"]
alias = "phone"
server_port = 8443
ca_file = "receiver.pem"
"#;
        let (destination, host) = configured_publisher(path, config).unwrap().unwrap();
        assert_eq!(destination, "your-name@relay.example");
        assert_eq!(host.server_port, 8443);
        assert_eq!(
            host.ca_file.as_deref(),
            Some(Path::new("/data/adb/ssmcp/receiver.pem"))
        );
    }

    #[test]
    fn upgrade_removes_generated_example_without_removing_a_configured_receiver() {
        let header =
            "# Set a connection name and server, then select Start service in the Action menu.";
        let stock = format!(
            "{header}\n[background]\ntarget = \"your-name@relay.example\"\n[mounts]\n\"/custom\" = \"meta\""
        );
        let mut document = stock.parse().unwrap();
        remove_stock_background(&stock, &mut document);
        assert!(document.get("background").is_none());
        assert_eq!(document["mounts"]["/custom"].as_str(), Some("meta"));

        let configured =
            format!("{stock}\n[hosts.\"your-name@relay.example\"]\nserver_port = 8443");
        let mut document = configured.parse().unwrap();
        remove_stock_background(&configured, &mut document);
        assert_eq!(
            document["background"]["target"].as_str(),
            Some("your-name@relay.example")
        );
    }

    #[test]
    fn module_status_preserves_metadata_and_rejects_stale_pid() {
        let directory = std::env::temp_dir().join(format!("ssmcp-status-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let property = directory.join("module.prop");
        fs::write(&property, "id=ssmcp\nname=SSMCP\ndescription=old\n").unwrap();
        let mut status = Status::new(directory.clone(), directory.clone());
        status.locale = Locale::for_tag("zh_TW");
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let start = stat
            .rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap();
        fs::write(
            directory.join("supervisor.pid"),
            format!("{} {start}\n", std::process::id()),
        )
        .unwrap();
        status
            .update("connected", Some("example.org:8443"))
            .unwrap();
        assert_eq!(status.read()["server"], "example.org:8443");
        assert_eq!(
            fs::read_to_string(&property).unwrap(),
            "id=ssmcp\nname=SSMCP\ndescription=✅ 已连接到 example.org:8443\n"
        );
        let stale_start = start.parse::<u64>().unwrap() + 1;
        fs::write(
            directory.join("supervisor.pid"),
            format!("{} {stale_start}\n", std::process::id()),
        )
        .unwrap();
        assert_eq!(status.read()["state"], "stopped");
        status.locale = Locale::for_tag("en-US");
        status.update("stopped", None).unwrap();
        assert!(
            fs::read_to_string(property)
                .unwrap()
                .ends_with("description=❌ Stopped\n")
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
