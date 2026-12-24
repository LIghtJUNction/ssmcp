use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{Result, config::sources::Snapshot};

mod app;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) mod runtime_plugin;
pub(crate) mod shell;
mod traffic;
#[cfg(target_os = "android")]
pub(super) async fn flush_traffic() {
    traffic::flush_active().await;
}
mod upgrade;

#[cfg(target_os = "android")]
pub(super) async fn app_action(state: &Path) -> bool {
    let locale = Locale::for_tag(&std::env::var("SSMCP_LANG").unwrap_or_default());
    let result = app::run(state).await;
    let key = result["key"].as_str().unwrap_or("app_unknown");
    let version = result["version"]
        .as_str()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    println!("{}", locale.text(key).replace("{version}", &version));
    matches!(key, "app_installed" | "app_current" | "app_available")
}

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
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    // Validate the opened file, not the path, before reading any log bytes.
    // SAFETY: geteuid takes no arguments and has no side effects.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service log is unavailable",
        ));
    }
    let start = metadata.len().saturating_sub(LOG_VIEW_BYTES);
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

fn configured_publishers_snapshot(
    path: &Path,
    snapshot: &Snapshot,
) -> Result<Vec<(String, crate::config::Host)>> {
    let config = crate::config::Config::parse_snapshot(path, snapshot)?;
    let targets: Vec<_> = config
        .background_targets()
        .into_iter()
        .map(str::to_owned)
        .collect();
    targets
        .into_iter()
        .map(|target| {
            crate::config::Config::parse_snapshot(path, snapshot)?.resolve_publisher(path, &target)
        })
        .collect()
}

#[cfg(test)]
fn configured_publishers(
    path: &Path,
    contents: &str,
) -> Result<Vec<(String, crate::config::Host)>> {
    configured_publishers_snapshot(path, &Snapshot::with_main(path, contents)?)
}

#[cfg(test)]
fn configured_publisher(
    path: &Path,
    contents: &str,
) -> Result<Option<(String, crate::config::Host)>> {
    Ok(configured_publishers(path, contents)?.into_iter().next())
}

fn ensure_named_config(path: &Path) -> Result<()> {
    let contents = fs::read_to_string(path)?;
    let mut document = contents.parse::<toml_edit::DocumentMut>()?;
    if let Some(value) = document.get("publisher_name") {
        if let Some(name) = value.as_str() {
            if crate::config::valid_publisher_setting(name) {
                crate::config::Config::parse_with_dropins(path, &contents)?;
                return Ok(());
            }
            if !name.is_empty() && name != "default" {
                return Err("invalid publisher_name; use a device name of at most 64 ASCII letters, digits, dots, underscores or hyphens".into());
            }
        } else {
            return Err("publisher_name must be a string".into());
        }
        document.remove("publisher_name");
    }
    let mut snapshot = Snapshot::with_main(path, &document.to_string())?;
    if crate::config::Config::parse_snapshot(path, &snapshot)?
        .publisher_name()
        .is_none()
    {
        document["publisher_name"] = toml_edit::value(crate::config::HOSTNAME_PUBLISHER);
    }
    let updated = document.to_string();
    if updated != contents {
        snapshot.contents = updated.clone();
        crate::config::Config::parse_snapshot(path, &snapshot)?;
        atomic_write(path, updated.as_bytes(), 0o600)?;
    }
    Ok(())
}

pub(super) fn ensure_device_name(path: &Path) -> Result<()> {
    ensure_named_config(path)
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
    upgrade::run(path, defaults)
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

// Module managers may display only a short, plain-text description. Keep the
// localized, per-receiver details in status.json rather than publishing them here.
fn module_description(state: &str, servers: &std::collections::BTreeMap<String, usize>) -> String {
    let (zh, en) = match state {
        "connected" => ("已连接", "connected"),
        "partial" => ("部分连接", "partly connected"),
        "connecting" => ("连接中", "connecting"),
        "stopped" => ("已停止", "stopped"),
        "failed" => ("连接失败", "failed"),
        _ => unreachable!("validated Android status"),
    };
    let count = if servers.is_empty() || matches!(state, "stopped" | "failed") {
        String::new()
    } else {
        format!(
            " {}/{}",
            servers.values().filter(|count| **count > 0).count(),
            servers.len()
        )
    };
    format!(
        "安全资源共享 · {zh}{count} | MCP gateway · {en}{count} | https://github.com/LIghtJUNction/ssmcp"
    )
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
        self.update_connections(state, server, &Default::default())
    }

    fn update_connections(
        &self,
        state: &str,
        server: Option<&str>,
        servers: &std::collections::BTreeMap<String, usize>,
    ) -> Result<()> {
        let description = match (state, server) {
            (kind @ ("connected" | "partial"), Some(server)) if !server.contains(['\r', '\n']) => {
                self.locale
                    .text(if kind == "partial" {
                        "status_partial"
                    } else {
                        "status_connected"
                    })
                    .replace("{server}", server)
            }
            ("connecting", None) => self.locale.text("status_connecting").to_owned(),
            ("stopped", None) => self.locale.text("status_stopped").to_owned(),
            ("failed", None) => self.locale.text("status_failed").to_owned(),
            _ => return Err("invalid Android status".into()),
        };
        let connections: Vec<_> = servers
            .iter()
            .map(|(target, count)| json!({"target": target, "connected": *count > 0}))
            .collect();
        let data = json!({"state": state, "server": server, "description": description, "connections": connections});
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
        updated.push_str(&format!(
            "description={}\n",
            module_description(state, servers)
        ));
        if updated != current {
            atomic_write(&metadata, updated.as_bytes(), 0o644)?;
        }
        Ok(())
    }

    pub(super) fn read(&self) -> Value {
        let mut status = self.read_connection();
        status["traffic"] = traffic::view(&self.state);
        status
    }

    fn read_connection(&self) -> Value {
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
    use crate::publisher_oauth::{
        AndroidLoginCapabilities, AndroidLoginMode, Browser, DevicePrompt, Session,
    };
    use crate::server_trust::{Store, UntrustedServer};
    use axum::{
        Router,
        extract::{DefaultBodyLimit, RawQuery, State},
        http::{HeaderMap, StatusCode, header},
        response::{Html, IntoResponse, Response},
        routing::{get, post},
    };
    use tokio::sync::watch;
    use tokio::{net::TcpListener, process::Command, sync::Mutex as AsyncMutex, time::timeout};
    use tokio_util::task::AbortOnDropHandle;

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

    struct ControlLock(fs::File);

    impl Drop for ControlLock {
        fn drop(&mut self) {
            // flock is attached to the open file description, not this Rust File.
            // A concurrently forked subprocess may temporarily retain a copy even
            // with CLOEXEC. Release the lock before closing our descriptor.
            let _ = self.0.unlock();
        }
    }

    fn control_lock(state: &Path) -> Result<ControlLock> {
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
        Ok(ControlLock(lock))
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
    pub(crate) struct PublisherStatus {
        shared: Arc<Mutex<PublisherState>>,
        server: String,
    }

    #[cfg(target_os = "android")]
    struct PublisherState {
        status: Status,
        servers: std::collections::BTreeMap<String, usize>,
        traffic: Option<traffic::Meter>,
    }

    #[cfg(any(target_os = "android", test))]
    fn connection_view(
        servers: &std::collections::BTreeMap<String, usize>,
    ) -> (&'static str, Option<String>) {
        let connected = servers.values().filter(|count| **count > 0).count();
        if connected == 0 {
            return ("connecting", None);
        }
        if connected == servers.len() {
            return (
                "connected",
                Some(servers.keys().cloned().collect::<Vec<_>>().join(", ")),
            );
        }
        let detail = servers
            .iter()
            .map(|(server, count)| format!("{} {server}", if *count > 0 { "✓" } else { "…" }))
            .collect::<Vec<_>>()
            .join(" · ");
        ("partial", Some(detail))
    }

    #[cfg(target_os = "android")]
    impl PublisherState {
        fn update(&self) {
            let (kind, servers) = connection_view(&self.servers);
            if let Err(error) =
                self.status
                    .update_connections(kind, servers.as_deref(), &self.servers)
            {
                eprintln!("ssmcp: cannot update Android status: {error}");
            }
        }
    }

    #[cfg(target_os = "android")]
    impl PublisherStatus {
        pub(crate) fn from_env(server: String) -> Option<Self> {
            static SHARED: std::sync::OnceLock<Arc<Mutex<PublisherState>>> =
                std::sync::OnceLock::new();
            let module = PathBuf::from(std::env::var_os("SSMCP_ANDROID_MODULE")?);
            let state = PathBuf::from(std::env::var_os("SSMCP_STATE")?);
            let shared = SHARED
                .get_or_init(|| {
                    Arc::new(Mutex::new(PublisherState {
                        traffic: traffic::Meter::open(state.clone()),
                        status: Status::new(module, state),
                        servers: std::collections::BTreeMap::new(),
                    }))
                })
                .clone();
            {
                let mut state = shared.lock().expect("Android connection status");
                if !state.servers.contains_key(&server) {
                    state.servers.insert(server.clone(), 0);
                    if let Some(meter) = &state.traffic {
                        meter.record(&server, true, 0);
                    }
                    state.update();
                }
            }
            Some(Self { shared, server })
        }

        pub(crate) fn payload_meter(&self) -> Option<crate::tunnel::PayloadMeter> {
            let meter = self.shared.lock().ok()?.traffic.clone()?;
            let server = self.server.clone();
            Some(Arc::new(move |outgoing, bytes| {
                meter.record(&server, outgoing, bytes)
            }))
        }

        pub(crate) fn connected(&self) -> Connection {
            let mut state = self.shared.lock().expect("Android connection status");
            let count = state
                .servers
                .get_mut(&self.server)
                .expect("registered Android server");
            *count += 1;
            if *count == 1 {
                state.update();
            }
            Connection(self.clone())
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) struct Connection(PublisherStatus);
    #[cfg(target_os = "android")]
    impl Drop for Connection {
        fn drop(&mut self) {
            let mut state = self.0.shared.lock().expect("Android connection status");
            let count = state
                .servers
                .get_mut(&self.0.server)
                .expect("registered Android server");
            *count -= 1;
            if *count == 0 {
                state.update();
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

    enum Phase {
        Connecting,
        Trust(PendingTrust),
        Authorized,
        Failed(String),
    }

    // Only the authenticated menu owns the prompts. Replacing one attempt
    // cancels its poller and discards its challenge without touching siblings.
    struct Relay {
        target: String,
        config: Arc<Snapshot>,
        prompt: watch::Receiver<Option<DevicePrompt>>,
        mode: AndroidLoginMode,
        capabilities: Arc<Mutex<Option<AndroidLoginCapabilities>>>,
        phase: Arc<Mutex<Phase>>,
        task: AbortOnDropHandle<()>,
    }

    impl Relay {
        fn launch(state: &Path, target: String, config: Arc<Snapshot>) -> Self {
            Self::launch_mode(state, target, config, AndroidLoginMode::Auto)
        }

        fn launch_mode(
            state: &Path,
            target: String,
            config: Arc<Snapshot>,
            mode: AndroidLoginMode,
        ) -> Self {
            let directory = state.to_owned();
            let destination = target.clone();
            let snapshot = config.clone();
            let capabilities = Arc::new(Mutex::new(None));
            let advertised = capabilities.clone();
            let browser = match mode {
                AndroidLoginMode::Auto => Browser::AndroidMenu,
                _ => Browser::AndroidMenuChoice(mode),
            };
            let mut relay = Self::attempt(target, config, move |prompt| async move {
                let path = directory.join("config.toml");
                let (_, host) = crate::config::Config::parse_snapshot(&path, &snapshot)?
                    .resolve_publisher(&path, &destination)?;
                Session::for_android(&destination, &host, &directory, browser)
                    .await?
                    .with_device_prompt(prompt)
                    .with_android_login_capabilities(advertised)
                    .ensure_authorized(browser)
                    .await
            });
            relay.mode = mode;
            relay.capabilities = capabilities;
            relay
        }

        fn attempt<F>(
            target: String,
            config: Arc<Snapshot>,
            run: impl FnOnce(watch::Sender<Option<DevicePrompt>>) -> F,
        ) -> Self
        where
            F: std::future::Future<Output = Result<()>> + Send + 'static,
        {
            let (sender, prompt) = watch::channel(None);
            let phase = Arc::new(Mutex::new(Phase::Connecting));
            let result = phase.clone();
            let authorize = run(sender);
            let task = AbortOnDropHandle::new(tokio::spawn(async move {
                let completed = match authorize.await {
                    Ok(()) => Phase::Authorized,
                    Err(error) => match error.downcast::<UntrustedServer>() {
                        Ok(peer) => match nonce() {
                            Ok(challenge) => Phase::Trust(PendingTrust {
                                challenge,
                                peer: *peer,
                            }),
                            Err(error) => Phase::Failed(error.to_string()),
                        },
                        Err(error) => Phase::Failed(error.to_string()),
                    },
                };
                *result.lock().expect("Android login") = completed;
            }));
            Self {
                target,
                config,
                prompt,
                mode: AndroidLoginMode::Auto,
                capabilities: Arc::new(Mutex::new(None)),
                phase,
                task,
            }
        }

        fn retry(&mut self, state: &Path, mode: Option<AndroidLoginMode>) {
            *self = Self::launch_mode(
                state,
                self.target.clone(),
                self.config.clone(),
                mode.unwrap_or(self.mode),
            );
        }

        fn view(&self, trust: &mut Value) -> Value {
            let mut row = json!({"target":self.target,"login_mode":self.mode,
                "login_modes": *self.capabilities.lock().expect("Android login capabilities")});
            let phase = self.phase.lock().expect("Android login");
            let state = match &*phase {
                Phase::Connecting => match &*self.prompt.borrow() {
                    Some(prompt) => {
                        row["prompt"] = json!(prompt);
                        "authorizing"
                    }
                    None => "connecting",
                },
                Phase::Trust(challenge) => {
                    if trust.is_null() {
                        *trust = challenge.value();
                        trust["target"] = json!(self.target);
                    }
                    "trust"
                }
                Phase::Authorized => "authorized",
                Phase::Failed(detail) => {
                    row["detail"] = json!(detail);
                    "failed"
                }
            };
            row["state"] = json!(state);
            row
        }

        fn pending(&self) -> bool {
            matches!(
                *self.phase.lock().expect("Android login"),
                Phase::Connecting | Phase::Trust(_)
            )
        }
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Retry {
        target: String,
        #[serde(default)]
        mode: Option<AndroidLoginMode>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PluginRequest {
        id: String,
        action: String,
        #[serde(default)]
        fingerprint: Option<String>,
        #[serde(default)]
        port: Option<u16>,
    }

    // Presentation preferences live separately from publisher/sudo config.
    // No saved preference ever grants permissions or changes a backend locale.
    #[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "kebab-case")]
    enum UiLanguage {
        Auto,
        En,
        #[serde(rename = "zh-CN")]
        ZhCn,
    }

    #[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "kebab-case")]
    enum UiTheme {
        System,
        Light,
        Dark,
    }

    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(deny_unknown_fields)]
    struct UiPreferences {
        language: UiLanguage,
        theme: UiTheme,
    }

    impl Default for UiPreferences {
        fn default() -> Self {
            Self {
                language: UiLanguage::Auto,
                theme: UiTheme::System,
            }
        }
    }

    const UI_PREFS_FILE: &str = "menu-ui.json";

    fn private_ui_file(state: &Path, metadata: &fs::Metadata) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        if !metadata.is_file()
            || metadata.uid() != fs::metadata(state)?.uid()
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
        {
            return Err("invalid Android presentation preferences file".into());
        }
        Ok(())
    }

    fn read_ui_preferences(state: &Path) -> Result<UiPreferences> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(state.join(UI_PREFS_FILE))?;
        private_ui_file(state, &file.metadata()?)?;
        let mut bytes = Vec::new();
        file.take(513).read_to_end(&mut bytes)?;
        if bytes.len() > 512 {
            return Err("Android presentation preferences exceed size limit".into());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save_ui_preferences(state: &Path, contents: &str) -> Result<()> {
        if contents.len() > 512 {
            return Err("Android presentation preferences exceed size limit".into());
        }
        let prefs: UiPreferences = serde_json::from_str(contents)?;
        let path = state.join(UI_PREFS_FILE);
        match fs::symlink_metadata(&path) {
            Ok(meta) => private_ui_file(state, &meta)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        atomic_write(&path, &serde_json::to_vec(&prefs)?, 0o600)
    }

    // Privileged Action only exposes the two reviewed presets. No arbitrary
    // file paths, shell strings, arguments, package install, or remote URLs.
    fn menu_plugin(id: &str) -> bool {
        matches!(id, "p2mcp" | "desktop-commander")
    }

    #[derive(Clone, Copy)]
    enum MenuFile {
        Publisher,
        Shell,
    }

    struct Menu {
        status: Status,
        token: String,
        host: String,
        operation: Arc<AsyncMutex<()>>,
        start: Mutex<Value>,
        relays: Mutex<Vec<Relay>>,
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

        fn busy(&self) -> bool {
            let starting =
                self.start.lock().expect("Android start status")["key"] == "start_pending";
            starting
                || self
                    .relays
                    .lock()
                    .expect("Android relays")
                    .iter()
                    .any(Relay::pending)
        }

        async fn cancel_relays(&self) {
            let relays = std::mem::take(&mut *self.relays.lock().expect("Android relays"));
            for relay in &relays {
                relay.task.abort();
            }
            for relay in relays {
                let _ = relay.task.await;
            }
        }

        async fn control(&self, action: &str, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let _guard = self.operation.lock().await;
            self.cancel_relays().await;
            *self.start.lock().expect("Android start status") = Value::Null;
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
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        }

        async fn plugin_cli(&self, args: &[&str]) -> Result<Value> {
            let mut command = Command::new(self.status.module.join("bin/ssmcp"));
            command
                .arg("-F")
                .arg(self.status.state.join("config.toml"))
                .arg("plugin")
                .args(args)
                .stdin(Stdio::null())
                .kill_on_drop(true);
            let result = timeout(Duration::from_secs(12), command.output()).await??;
            if !result.status.success() {
                return Err(
                    "Plugin command failed; check the module configuration and CLI.".into(),
                );
            }
            if result.stdout.len() > 1024 * 1024 {
                return Err("Plugin command response was too large.".into());
            }
            Ok(serde_json::from_slice(&result.stdout)?)
        }

        async fn plugin_catalog(&self, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            // The Unix companion is a module-manager runtime, not an MCP
            // manifest. Its status is inspected independently of config.d.
            let module = self.status.module.clone();
            let runtime = tokio::task::spawn_blocking(move || runtime_plugin::view(&module))
                .await
                .unwrap_or(Value::Null);
            let result: Result<Value> = async {
                let installed = self.plugin_cli(&["list"]).await?;
                let registry = self.plugin_cli(&["search"]).await?;
                Ok(json!({
                    "installed": installed["plugins"], "registry": registry["plugins"],
                    "runtime": runtime
                }))
            }
            .await;
            match result {
                Ok(value) => json_response(StatusCode::OK, value),
                Err(_) => json_response(
                    StatusCode::OK,
                    json!({
                        "installed": [], "registry": [], "runtime": runtime,
                        "preset_error": true
                    }),
                ),
            }
        }

        async fn plugin_action(&self, headers: &HeaderMap, contents: &str) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(request) = serde_json::from_str::<PluginRequest>(contents) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            if !menu_plugin(&request.id) {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let id = request.id.as_str();
            let action = request.action.as_str();
            let Ok(_operation) = self.operation.try_lock() else {
                return json_response(StatusCode::CONFLICT, json!({"key":"config_busy"}));
            };
            let Ok(_lock) = control_lock(&self.status.state) else {
                return json_response(StatusCode::CONFLICT, json!({"key":"config_busy"}));
            };
            if self.busy() {
                return json_response(StatusCode::CONFLICT, json!({"key":"config_busy"}));
            }
            // Root Action never enables a locally substituted manifest.
            // Only the fingerprint of the exact preview enters a child argv;
            // reviewed manifests can contain sensitive local arguments.
            let result = async {
                let fingerprint = || {
                    request
                        .fingerprint
                        .as_deref()
                        .filter(|value| {
                            value.len() == 64
                                && value
                                    .bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        })
                        .ok_or("plugin_review_stale")
                };
                match action {
                    "inspect" => {
                        let installed = self.plugin_cli(&["inspect", id, "--fingerprint"]).await?;
                        if !crate::config::plugin::reviewed_preset(&installed["manifest"]) {
                            return Err("plugin_review_stale".into());
                        }
                        Ok(installed)
                    }
                    "configure_port" if id == "p2mcp" => {
                        let installed = self.plugin_cli(&["inspect", id, "--fingerprint"]).await?;
                        let old_port = crate::config::plugin::reviewed_port(&installed["manifest"])
                            .ok_or("plugin_review_stale")?;
                        if installed["fingerprint"].as_str() != Some(fingerprint()?) {
                            return Err("plugin_review_stale".into());
                        }
                        let port = request
                            .port
                            .filter(|port| *port > 0)
                            .ok_or("invalid port")?;
                        self.plugin_cli(&[
                            "configure",
                            id,
                            "port",
                            &old_port.to_string(),
                            &port.to_string(),
                        ])
                        .await
                    }
                    "inspect_registry" => {
                        self.plugin_cli(&["inspect", id, "--registry", "--fingerprint"])
                            .await
                    }
                    "inspect_update" => {
                        self.plugin_cli(&["inspect", id, "--update", "--fingerprint"])
                            .await
                    }
                    "config" => self.plugin_cli(&["config", id]).await,
                    "install" | "enable" | "update" => {
                        let expected = fingerprint()?;
                        let observed = match action {
                            "enable" => {
                                let installed =
                                    self.plugin_cli(&["inspect", id, "--fingerprint"]).await?;
                                if !crate::config::plugin::reviewed_preset(&installed["manifest"]) {
                                    return Err("plugin_review_stale".into());
                                }
                                installed
                            }
                            "update" => {
                                self.plugin_cli(&["inspect", id, "--update", "--fingerprint"])
                                    .await?
                            }
                            _ => {
                                self.plugin_cli(&["inspect", id, "--registry", "--fingerprint"])
                                    .await?
                            }
                        };
                        if observed["fingerprint"].as_str() != Some(expected) {
                            return Err("plugin_review_stale".into());
                        }
                        match action {
                            "enable" => {
                                self.plugin_cli(&["enable-reviewed", id, expected, "--yes"])
                                    .await
                            }
                            "update" => {
                                self.plugin_cli(&["update-reviewed", id, expected, "--yes"])
                                    .await
                            }
                            _ => self.plugin_cli(&["install-reviewed", id, expected]).await,
                        }
                    }
                    "disable" | "remove" => self.plugin_cli(&[action, id]).await,
                    _ => Err("invalid plugin action".into()),
                }
            }
            .await;
            match result {
                Ok(value) => json_response(StatusCode::OK, value),
                Err(error) if error.to_string() == "plugin_review_stale" => {
                    json_response(StatusCode::CONFLICT, json!({"key":"plugin_review_stale"}))
                }
                Err(_) => json_response(StatusCode::BAD_REQUEST, json!({"key":"plugin_failure"})),
            }
        }

        fn status_view(&self, include_log: bool) -> Value {
            let mut status = self.status.read();
            status["start"] = self.start.lock().expect("Android start status").clone();
            let mut trust = Value::Null;
            let relays: Vec<_> = self
                .relays
                .lock()
                .expect("Android relays")
                .iter()
                .map(|relay| relay.view(&mut trust))
                .collect();
            status["ui_preferences"] =
                json!(read_ui_preferences(&self.status.state).unwrap_or_default());
            status["trust"] = trust;
            status["relays"] = Value::Array(relays);
            if self.busy() {
                status["start"] = json!({"key": "start_pending"});
            }
            if include_log {
                let log = self.status.state.join("service.log");
                match latest_log(&log) {
                    Ok(text) => status["log"] = Value::String(text),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    _ => status["logError"] = json!(true),
                }
            }
            status
        }

        fn config(&self, headers: &HeaderMap, file: MenuFile) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let result = match file {
                MenuFile::Publisher => read_config(&self.status.state.join("config.toml")),
                MenuFile::Shell => shell::read_config(&self.status.state),
            };
            match result {
                Ok(contents) => ([(header::CACHE_CONTROL, "no-store")], contents).into_response(),
                Err(error) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({"detail": error.to_string()}),
                ),
            }
        }

        async fn shell_response(&self, mut response: Response) -> Response {
            // Only authorized successful reads/saves reach the package manager. No network I/O.
            if response.status().is_success() && shell::needs_verifier(&self.status.state) {
                let hint = match app::verifier().await {
                    app::Verifier::Missing => "missing",
                    app::Verifier::Old => "old",
                    app::Verifier::Unknown => "unknown",
                    app::Verifier::Ready => "ready",
                };
                response
                    .headers_mut()
                    .insert("x-ssmcp-verifier", header::HeaderValue::from_static(hint));
            }
            response
        }

        async fn save_config(
            &self,
            headers: &HeaderMap,
            file: MenuFile,
            contents: &str,
        ) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(_operation) = self.operation.try_lock() else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            if contents.len() as u64 > CONFIG_LIMIT {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            }
            let Ok(_lock) = control_lock(&self.status.state) else {
                return StatusCode::CONFLICT.into_response();
            };
            let result = (|| -> Result<String> {
                if let MenuFile::Shell = file {
                    shell::save_config(&self.status.state, contents)?;
                    return Ok(contents.to_owned());
                }
                let path = self.status.state.join("config.toml");
                let mut document = contents.parse::<toml_edit::DocumentMut>()?;
                without_publisher(&mut document);
                let updated = document.to_string();
                crate::config::Config::parse_with_dropins(&path, &updated)?;
                atomic_write(&path, updated.as_bytes(), 0o600)?;
                Ok(updated)
            })();
            match result {
                Ok(updated) => {
                    // Shell policy is independent of pending relay sign-ins and trust decisions.
                    if let MenuFile::Publisher = file {
                        self.cancel_relays().await;
                        *self.start.lock().expect("Android start status") = Value::Null;
                    }
                    ([(header::CACHE_CONTROL, "no-store")], updated).into_response()
                }
                Err(error) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({"detail": error.to_string()}),
                ),
            }
        }

        fn retry(&self, headers: &HeaderMap, contents: &str) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(request) = serde_json::from_str::<Retry>(contents) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            self.resume_relay(|relay| relay.target == request.target, None, request.mode)
        }

        fn trust_decision(&self, headers: &HeaderMap, contents: &str, approve: bool) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(decision) = serde_json::from_str::<TrustDecision>(contents) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            self.resume_relay(
                |relay| {
                    matches!(&*relay.phase.lock().expect("Android login"),
                    Phase::Trust(peer) if peer.matches(&decision))
                },
                Some(approve),
                None,
            )
        }

        fn resume_relay(
            &self,
            matches: impl Fn(&Relay) -> bool,
            approve: Option<bool>,
            mode: Option<AndroidLoginMode>,
        ) -> Response {
            let Ok(_operation) = self.operation.try_lock() else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            let Ok(_lock) = control_lock(&self.status.state) else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            let mut relays = self.relays.lock().expect("Android relays");
            let Some(relay) = relays.iter_mut().find(|relay| matches(relay)) else {
                return json_response(StatusCode::CONFLICT, json!({"key": "trust_stale"}));
            };
            let unchanged = read_config_snapshot(&self.status.state.join("config.toml"))
                .is_ok_and(|current| current == *relay.config);
            if !unchanged {
                relays.clear();
                *self.start.lock().expect("Android start status") = Value::Null;
                return json_response(StatusCode::CONFLICT, json!({"key": "trust_stale"}));
            }
            if let Some(approve) = approve {
                let mut phase = relay.phase.lock().expect("Android login");
                let Phase::Trust(observed) = &*phase else {
                    return json_response(StatusCode::CONFLICT, json!({"key": "trust_stale"}));
                };
                if !approve {
                    *phase = Phase::Failed(String::new());
                    *self.start.lock().expect("Android start status") =
                        json!({"key":"trust_cancelled"});
                    return StatusCode::NO_CONTENT.into_response();
                }
                // Use the module's explicit state root, never the root manager's HOME.
                let result = Store::at(self.status.state.join(".local/state/ssmcp"))
                    .and_then(|store| store.approve(&observed.peer));
                if let Err(error) = result {
                    *phase = Phase::Failed(error.to_string());
                    return json_response(
                        StatusCode::CONFLICT,
                        json!({"key": "trust_failure", "detail": error.to_string()}),
                    );
                }
            }
            if let Some(mode) = mode
                && mode != AndroidLoginMode::Auto
                && !relay
                    .capabilities
                    .lock()
                    .expect("Android login capabilities")
                    .is_some_and(|value| value.supports(mode))
            {
                return json_response(
                    StatusCode::CONFLICT,
                    json!({"key": "login_mode_unavailable"}),
                );
            }
            relay.retry(&self.status.state, mode);
            *self.start.lock().expect("Android start status") = json!({"key":"start_success"});
            if approve.is_some() {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::ACCEPTED
            }
            .into_response()
        }

        fn prepare_start(&self) -> Result<()> {
            let _lock = control_lock(&self.status.state)
                .map_err(|_| "another module operation is in progress")?;
            let snapshot = Arc::new(start_config(&self.status.state)?);
            let config = crate::config::Config::parse_snapshot(
                &self.status.state.join("config.toml"),
                &snapshot,
            )?;
            let mut relays = self.relays.lock().expect("Android relays");
            for target in config.background_targets() {
                let (destination, _) = config.host(target)?;
                relays.push(Relay::launch(
                    &self.status.state,
                    destination.to_owned(),
                    snapshot.clone(),
                ));
            }
            Ok(())
        }

        async fn start_flow(&self) -> Result<()> {
            {
                let _lock = control_lock(&self.status.state)
                    .map_err(|_| "another module operation is in progress")?;
                start_config(&self.status.state)?;
            }
            // A receiver awaiting trust or login must not block healthy receivers.
            launch_publisher(
                &self.status.module,
                &self.status.state,
                Browser::AndroidMenu,
            )
            .await?;
            self.prepare_start()
        }

        fn start(self: Arc<Self>, headers: &HeaderMap) -> Response {
            if !self.authorized(headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Ok(operation) = self.operation.clone().try_lock_owned() else {
                return json_response(StatusCode::CONFLICT, json!({"key": "config_busy"}));
            };
            *self.start.lock().expect("Android start status") = json!({"key": "start_pending"});
            tokio::spawn(async move {
                let _operation = operation;
                self.cancel_relays().await;
                let result = self.start_flow().await;
                let feedback = match result {
                    Ok(()) => json!({"key": "start_success"}),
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

    // Call while holding control.lock so naming and validation precede startup.
    fn read_config_snapshot(path: &Path) -> Result<Snapshot> {
        Snapshot::with_main(path, &read_config(path)?)
    }

    fn start_config(state: &Path) -> Result<Snapshot> {
        let path = state.join("config.toml");
        ensure_device_name(&path)?;
        let snapshot = read_config_snapshot(&path)?;
        if crate::config::Config::parse_snapshot(&path, &snapshot)?
            .background_targets()
            .is_empty()
        {
            return Err(MissingPublisher.into());
        }
        Ok(snapshot)
    }

    async fn authorize_each<F>(attempts: impl IntoIterator<Item = F>) -> Result<()>
    where
        F: std::future::Future<Output = Result<()>>,
    {
        let mut first_error = None;
        for result in futures_util::future::join_all(attempts).await {
            if let Err(error) = result {
                // Preserve the concrete challenge for the explicit trust UI.
                if error.is::<UntrustedServer>() {
                    return Err(error);
                }
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    #[cfg(target_os = "android")]
    async fn prepare_publisher(state: &Path, snapshot: &Snapshot, browser: Browser) -> Result<()> {
        let path = state.join("config.toml");
        let publishers = configured_publishers_snapshot(&path, snapshot)?;
        if publishers.is_empty() {
            return Err(MissingPublisher.into());
        }
        authorize_each(
            publishers
                .into_iter()
                .map(|(destination, host)| async move {
                    Session::for_android(&destination, &host, state, browser)
                        .await?
                        .ensure_authorized(browser)
                        .await
                }),
        )
        .await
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
            start_config(state)?;
        }
        launch_publisher(module, state, browser).await?;
        let snapshot = {
            let _lock =
                control_lock(state).map_err(|_| "another module operation is in progress")?;
            start_config(state)?
        };
        prepare_publisher(state, &snapshot, browser).await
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
            .route("/status", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap, RawQuery(query): RawQuery| async move {
                if !menu.authorized(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                // Older menus expect the log unless explicitly omitted.
                let include_log = query.as_deref() != Some("log=0");
                let Ok(status) = tokio::task::spawn_blocking(move || menu.status_view(include_log)).await else {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                };
                ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
                    status.to_string()).into_response()
            }))
            .route("/ui-preferences", axum::routing::put(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                if !menu.authorized(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                match save_ui_preferences(&menu.status.state, &contents) {
                    Ok(()) => StatusCode::NO_CONTENT.into_response(),
                    Err(_) => StatusCode::BAD_REQUEST.into_response(),
                }
            }).layer(DefaultBodyLimit::max(512)))
            .route("/config", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.config(&headers, MenuFile::Publisher)
            }).put(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.save_config(&headers, MenuFile::Publisher, &contents).await
            }))
            .route("/shell", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.shell_response(menu.config(&headers, MenuFile::Shell)).await
            }).put(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                let response = menu.save_config(&headers, MenuFile::Shell, &contents).await;
                menu.shell_response(response).await
            }).layer(DefaultBodyLimit::max(shell::CONFIG_LIMIT)))
            .route("/plugins", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.plugin_catalog(&headers).await
            }).post(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.plugin_action(&headers, &contents).await
            }).layer(DefaultBodyLimit::max(32 * 1024)))
            .route("/app", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                if !menu.authorized(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let outcome = app::run(&menu.status.state).await;
                let status = match outcome["key"].as_str() {
                    Some("app_busy" | "app_feed_old") => StatusCode::CONFLICT,
                    Some("app_check_failed" | "app_install_failed") => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::OK,
                };
                json_response(status, outcome)
            }))
            .route("/start", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.start(&headers)
            }))
            .route("/retry", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap, contents: String| async move {
                menu.retry(&headers, &contents)
            }).layer(DefaultBodyLimit::max(2048)))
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
        {
            let _lock =
                control_lock(&state).map_err(|_| "another module operation is in progress")?;
            if let Err(error) = ensure_device_name(&state.join("config.toml")) {
                // Keep the editor available so an invalid config can be repaired.
                eprintln!("ssmcp: cannot set the Android device name: {error}");
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let host = listener.local_addr()?.to_string();
        let context = Arc::new(Menu {
            status: Status::new(module, state),
            token: nonce()?,
            host,
            operation: Arc::new(AsyncMutex::new(())),
            start: Mutex::new(Value::Null),
            relays: Mutex::new(Vec::new()),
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
                    if !context.busy() && !app::in_progress(&context.status.state) {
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

        #[test]
        fn connection_view_tracks_all_receivers_and_overlapping_connections() {
            let mut servers = std::collections::BTreeMap::new();
            assert_eq!(super::connection_view(&servers), ("connecting", None));
            servers.insert("alice@one.example".to_owned(), 0);
            servers.insert("bob@two.example".to_owned(), 0);
            assert_eq!(super::connection_view(&servers), ("connecting", None));
            servers.insert("alice@one.example".to_owned(), 2);
            assert_eq!(
                super::connection_view(&servers),
                (
                    "partial",
                    Some("✓ alice@one.example · … bob@two.example".into())
                )
            );
            servers.insert("bob@two.example".to_owned(), 1);
            assert_eq!(
                super::connection_view(&servers),
                (
                    "connected",
                    Some("alice@one.example, bob@two.example".into())
                )
            );
            servers.insert("alice@one.example".to_owned(), 1);
            assert_eq!(super::connection_view(&servers).0, "connected");
            servers.insert("alice@one.example".to_owned(), 0);
            assert_eq!(
                super::connection_view(&servers),
                (
                    "partial",
                    Some("… alice@one.example · ✓ bob@two.example".into())
                )
            );
            servers.insert("bob@two.example".to_owned(), 0);
            assert_eq!(super::connection_view(&servers), ("connecting", None));
        }

        #[tokio::test]
        async fn authorization_continues_after_errors_and_preserves_the_first() {
            let attempts: Vec<Result<()>> = vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "first receiver offline",
                )
                .into()),
                Ok(()),
                Err("last receiver needs login".into()),
            ];
            let visited = std::cell::Cell::new(0);
            let error = super::authorize_each(attempts.into_iter().map(|result| {
                visited.set(visited.get() + 1);
                std::future::ready(result)
            }))
            .await
            .unwrap_err();
            assert_eq!(visited.get(), 3);
            assert_eq!(
                error.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::ConnectionRefused
            );
            assert_eq!(error.to_string(), "first receiver offline");
            super::authorize_each([std::future::ready(Ok(()))])
                .await
                .unwrap();
        }

        #[tokio::test]
        async fn authorization_surfaces_each_explicit_trust_challenge() {
            for authority in ["one.example:443", "two.example:443"] {
                let attempts: Vec<Result<()>> = vec![
                    Err("previous receiver offline".into()),
                    Err(UntrustedServer {
                        authority: authority.into(),
                        fingerprint: "SHA256:observed-key".into(),
                        purpose: "publisher discovery".into(),
                    }
                    .into()),
                    Ok(()),
                ];
                let visited = std::cell::Cell::new(0);
                let error = super::authorize_each(attempts.into_iter().map(|result| {
                    visited.set(visited.get() + 1);
                    std::future::ready(result)
                }))
                .await
                .unwrap_err();
                assert_eq!(visited.get(), 3);
                assert_eq!(
                    error.downcast_ref::<UntrustedServer>().unwrap().authority,
                    authority
                );
            }
        }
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
        let bundled = "# Starting the service opens browser authorization when needed.\n[mounts]\n\"/bin/sh\" = { source = \"/data/local/ssmcp/bin/bash\", mode = \"0555\" }\n";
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
        let migrated = updated.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(migrated["mounts"]["/custom"].as_str(), Some(""));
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
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        assert_eq!(latest_log(&path).unwrap(), "connected\n");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn log_view_rejects_non_private_or_non_regular_files() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("ssmcp-log-policy-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("service.log");
        assert_eq!(
            latest_log(&path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(&path, "synthetic diagnostic").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            latest_log(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(latest_log(&path).unwrap(), "synthetic diagnostic");
        assert_eq!(
            latest_log(&directory).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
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
            "{header}\n[background]\ntarget = \"your-name@relay.example\"\n[mounts]\n\"/custom\" = \"\""
        );
        let mut document = stock.parse().unwrap();
        remove_stock_background(&stock, &mut document);
        assert!(document.get("background").is_none());
        assert_eq!(document["mounts"]["/custom"].as_str(), Some(""));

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
            "id=ssmcp\nname=SSMCP\ndescription=安全资源共享 · 已连接 | MCP gateway · connected | https://github.com/LIghtJUNction/ssmcp\n"
        );
        let partial = "✓ example.org:8443 · … other.example:9443";
        status.update("partial", Some(partial)).unwrap();
        assert_eq!(status.read()["state"], "partial");
        assert_eq!(status.read()["server"], partial);
        let description = fs::read_to_string(&property).unwrap();
        assert!(description.starts_with("id=ssmcp\nname=SSMCP\ndescription="));
        assert!(!description.contains("example.org"));
        assert_eq!(
            status.read()["description"],
            format!("部分服务器已连接：{partial}")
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
                .ends_with("description=安全资源共享 · 已停止 | MCP gateway · stopped | https://github.com/LIghtJUNction/ssmcp\n")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn module_description_is_bilingual_bounded_and_keeps_receiver_details_private() {
        let directory = std::env::temp_dir().join(format!("ssmcp-status-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let property = directory.join("module.prop");
        let metadata = "id=ssmcp\nname=SSMCP\nversionCode=3004\n";
        fs::write(&property, format!("{metadata}description=old\n")).unwrap();
        let long = format!("{}@private.example", "x".repeat(4096));
        let mut servers = std::collections::BTreeMap::from([
            (long.clone(), 0),
            ("second@private.example".to_owned(), 0),
            ("third@private.example".to_owned(), 0),
        ]);
        let mut status = Status::new(directory.clone(), directory.clone());
        for (state, n, expected) in [
            ("connecting", 0, "连接中 0/3 | MCP gateway · connecting 0/3"),
            (
                "partial",
                2,
                "部分连接 2/3 | MCP gateway · partly connected 2/3",
            ),
            ("connected", 3, "已连接 3/3 | MCP gateway · connected 3/3"),
            ("failed", 0, "连接失败 | MCP gateway · failed"),
            ("stopped", 0, "已停止 | MCP gateway · stopped"),
        ] {
            for (index, count) in servers.values_mut().enumerate() {
                *count = if index < n { 2 } else { 0 };
            }
            for language in ["zh-CN", "en-US"] {
                status.locale = Locale::for_tag(language);
                let detail = matches!(state, "partial" | "connected").then_some(long.as_str());
                status.update_connections(state, detail, &servers).unwrap();
                assert_eq!(
                    fs::read_to_string(&property).unwrap(),
                    format!(
                        "{metadata}description=安全资源共享 · {expected} | https://github.com/LIghtJUNction/ssmcp\n"
                    )
                );
                let data: Value =
                    serde_json::from_slice(&fs::read(directory.join(STATUS_FILE)).unwrap())
                        .unwrap();
                assert_eq!(data["state"], state);
                assert_eq!(data["connections"].as_array().unwrap().len(), 3);
                assert!(
                    data["connections"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item["target"] == long)
                );
            }
        }
        let kam: toml_edit::DocumentMut = include_str!("../../packaging/magisk/kam.toml")
            .parse()
            .unwrap();
        assert_eq!(
            kam["prop"]["description"].as_str().unwrap(),
            module_description("stopped", &Default::default())
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_hostname_placeholder_is_persisted_once_without_rewriting_mounts() {
        let directory = std::env::temp_dir().join(format!("ssmcp-name-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        fs::write(&path, "# keep my setup\n[background]\ntargets = ['alice@one.example', 'bob@two.example']\n[mounts]\n'/custom' = '' # keep this mount\n").unwrap();
        ensure_named_config(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let document = saved.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(
            document["publisher_name"].as_str(),
            Some(crate::config::HOSTNAME_PUBLISHER)
        );
        assert_eq!(document["mounts"]["/custom"].as_str(), Some(""));
        assert!(saved.contains("# keep my setup") && saved.contains("# keep this mount"));
        let publishers = configured_publishers(&path, &saved).unwrap();
        assert_eq!(publishers.len(), 2);
        assert!(
            publishers
                .iter()
                .all(|(_, host)| host.publisher_name.as_deref()
                    == Some(crate::config::HOSTNAME_PUBLISHER))
        );
        ensure_named_config(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_custom_names_are_kept_and_legacy_defaults_are_replaced() {
        let directory =
            std::env::temp_dir().join(format!("ssmcp-custom-name-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let custom = "publisher_name = 'My_Phone-9' # custom\n[hosts.\"alice@one.example\"]\npublisher_name = 'work-phone'\n";
        fs::write(&path, custom).unwrap();
        ensure_named_config(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), custom);
        for old in ["", "default"] {
            fs::write(&path, format!("publisher_name = {old:?}\n[hosts.\"alice@one.example\"]\npublisher_name = 'work-phone'\n")).unwrap();
            ensure_named_config(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            let config = crate::config::Config::parse(&path, &saved).unwrap();
            assert_eq!(
                config
                    .host("alice@direct.example")
                    .unwrap()
                    .1
                    .publisher_name
                    .as_deref(),
                Some(crate::config::HOSTNAME_PUBLISHER)
            );
            assert_eq!(
                config
                    .host("alice@one.example")
                    .unwrap()
                    .1
                    .publisher_name
                    .as_deref(),
                Some("work-phone")
            );
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_invalid_custom_names_are_reported_without_overwriting_config() {
        let directory =
            std::env::temp_dir().join(format!("ssmcp-invalid-name-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        for contents in ["publisher_name = 'my phone'\n", "publisher_name = 7\n"] {
            fs::write(&path, contents).unwrap();
            assert!(ensure_named_config(&path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_dropins_supply_name_connections_and_frozen_snapshot() {
        let directory =
            std::env::temp_dir().join(format!("ssmcp-dropin-name-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let original = "# keep the main file\n[mounts]\n'/local' = 'meta'\n";
        fs::write(&path, original).unwrap();
        let fragments = directory.join("config.d");
        fs::create_dir(&fragments).unwrap();
        let device = fragments.join("10-device.toml");
        let device_contents = "publisher_name = 'my-phone'\n[background]\ntarget = 'phone'\n";
        fs::write(&device, device_contents).unwrap();
        let connection = fragments.join("20-connection.toml");
        fs::write(
            &connection,
            "[hosts.'alice@one.example']\nalias = 'phone'\nserver_port = 8443\nca_file = 'receiver.pem'\n",
        )
        .unwrap();
        ensure_named_config(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        let snapshot = Snapshot::with_main(&path, original).unwrap();
        fs::write(
            &connection,
            "[hosts.'bob@two.example']\nalias = 'phone'\nserver_port = 9443\n",
        )
        .unwrap();
        let observed = configured_publishers_snapshot(&path, &snapshot).unwrap();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].0, "alice@one.example");
        assert_eq!(observed[0].1.server_port, 8443);
        assert_eq!(
            observed[0].1.ca_file.as_ref(),
            Some(&directory.join("receiver.pem"))
        );
        assert_eq!(observed[0].1.publisher_name.as_deref(), Some("my-phone"));
        let current = configured_publishers(&path, original).unwrap();
        assert_eq!(current[0].0, "bob@two.example");

        fs::write(&path, "publisher_name = 'default'\n[mounts]\n").unwrap();
        ensure_named_config(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            !saved
                .parse::<toml_edit::DocumentMut>()
                .unwrap()
                .contains_key("publisher_name")
        );
        assert_eq!(fs::read_to_string(&device).unwrap(), device_contents);
        assert_eq!(
            configured_publishers(&path, &saved).unwrap()[0]
                .1
                .publisher_name
                .as_deref(),
            Some("my-phone")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_invalid_dropins_do_not_trigger_name_generation_or_main_write() {
        let directory =
            std::env::temp_dir().join(format!("ssmcp-invalid-dropin-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let original = "# keep this file\n[mounts]\n";
        fs::write(&path, original).unwrap();
        let fragments = directory.join("config.d");
        fs::create_dir(&fragments).unwrap();
        fs::write(fragments.join("10-device.toml"), "publisher_name = 7\n").unwrap();
        assert!(ensure_named_config(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn android_resolves_every_background_target_with_independent_options() {
        let path = Path::new("/data/adb/ssmcp/config.toml");
        let publishers = configured_publishers(
            path,
            r#"
publisher_name = "pixel-9"
[background]
targets = ["second", "alice@one.example"]
[hosts."alice@one.example"]
server_port = 8443
ca_file = "one.pem"
[hosts."bob@two.example"]
alias = "second"
server_port = 9443
ca_file = "two.pem"
publisher_name = "work-phone"
"#,
        )
        .unwrap();
        assert_eq!(publishers.len(), 2);
        assert_eq!(publishers[0].0, "bob@two.example");
        assert_eq!(publishers[0].1.server_port, 9443);
        assert_eq!(
            publishers[0].1.ca_file.as_deref(),
            Some(Path::new("/data/adb/ssmcp/two.pem"))
        );
        assert_eq!(
            publishers[0].1.publisher_name.as_deref(),
            Some("work-phone")
        );
        assert_eq!(publishers[1].0, "alice@one.example");
        assert_eq!(publishers[1].1.server_port, 8443);
        assert_eq!(
            publishers[1].1.ca_file.as_deref(),
            Some(Path::new("/data/adb/ssmcp/one.pem"))
        );
        assert_eq!(publishers[1].1.publisher_name.as_deref(), Some("pixel-9"));
    }
}
