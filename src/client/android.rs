use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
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

pub(super) struct Status {
    module: PathBuf,
    state: PathBuf,
}

impl Status {
    pub(super) fn new(module: PathBuf, state: PathBuf) -> Self {
        Self { module, state }
    }

    pub(super) fn update(&self, state: &str, server: Option<&str>) -> Result<()> {
        let description = match (state, server) {
            ("connected", Some(server)) if !server.contains(['\r', '\n']) => {
                format!("✅ 已连接到 {server}")
            }
            ("connecting", None) => "⏳ 正在连接".to_owned(),
            ("stopped", None) => "❌ 已停止".to_owned(),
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
        json!({"state": "stopped", "server": null, "description": "❌ 已停止"})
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
pub(super) use runtime::menu;
#[cfg(target_os = "android")]
pub(crate) use runtime::{Connection, PublisherStatus};

#[cfg(target_os = "android")]
mod runtime {
    use std::{
        env,
        process::Stdio,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use super::*;
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap, StatusCode, header},
        response::{Html, IntoResponse, Response},
        routing::{get, post},
    };
    use tokio::{net::TcpListener, process::Command, sync::Mutex as AsyncMutex, time::timeout};

    const GUIDE: &str =
        "https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md";

    #[derive(Clone)]
    pub(crate) struct PublisherStatus(Arc<Mutex<PublisherState>>);

    struct PublisherState {
        status: Status,
        server: String,
        connections: usize,
    }

    impl PublisherStatus {
        pub(crate) fn from_env(server: String) -> Option<Self> {
            let module = PathBuf::from(env::var_os("SSMCP_ANDROID_MODULE")?);
            let state = PathBuf::from(env::var_os("SSMCP_STATE")?);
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

    pub(crate) struct Connection(PublisherStatus);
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

    struct Menu {
        status: Status,
        token: String,
        host: String,
        operation: AsyncMutex<()>,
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
            let result = timeout(
                Duration::from_secs(12),
                Command::new("/system/bin/sh")
                    .arg(self.status.module.join("control.sh"))
                    .arg(action)
                    .env("SSMCP_STATE", &self.status.state)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .status(),
            )
            .await;
            if matches!(result, Ok(Ok(status)) if status.success()) {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        }
    }

    pub(in crate::client) async fn menu(module: PathBuf, state: PathBuf) -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let host = listener.local_addr()?.to_string();
        let context = Arc::new(Menu {
            status: Status::new(module, state),
            token: nonce()?,
            host,
            operation: AsyncMutex::new(()),
        });
        let url = format!("http://{}/#{}", context.host, context.token);
        let router = Router::new()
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
                ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("android-menu.js")).into_response()
            }))
            .route("/status", get(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                if !menu.authorized(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
                    menu.status.read().to_string()).into_response()
            }))
            .route("/start", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.control("start", &headers).await
            }))
            .route("/stop", post(|State(menu): State<Arc<Menu>>, headers: HeaderMap| async move {
                menu.control("stop", &headers).await
            }))
            .with_state(context);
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
                tokio::time::sleep(Duration::from_mins(5)).await;
                Ok::<(), crate::Error>(())
            } => result?,
        }
        Ok(())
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
    fn module_status_preserves_metadata_and_rejects_stale_pid() {
        let directory = std::env::temp_dir().join(format!("ssmcp-status-{}", nonce().unwrap()));
        fs::create_dir(&directory).unwrap();
        let property = directory.join("module.prop");
        fs::write(&property, "id=ssmcp\nname=SSMCP\ndescription=old\n").unwrap();
        let status = Status::new(directory.clone(), directory.clone());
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
        status.update("stopped", None).unwrap();
        assert!(
            fs::read_to_string(property)
                .unwrap()
                .ends_with("description=❌ 已停止\n")
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
