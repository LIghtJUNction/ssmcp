//! Publisher-side network resources; called only through the authenticated relay.
use super::{Proxy, shell};
use crate::{
    Result,
    config::{Mount, TunnelConnect},
    network::{
        self, Grant, Policy,
        io::{Metered, Usage},
    },
    publisher_oauth::Session,
};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, client_async_with_config, tungstenite::client::IntoClientRequest,
};
use url::Url;

#[derive(Clone)]
pub(crate) struct RelayConnection {
    pub(crate) authorization: Arc<Session>,
    pub(crate) connection: Option<TunnelConnect>,
}
struct Adapter {
    usage: Arc<Usage>,
    secret: String,
    address: std::net::SocketAddr,
    mode: String,
    target: Option<String>,
}
pub(crate) struct State {
    connection: RwLock<Option<RelayConnection>>,
    leases: Mutex<HashMap<String, (Grant, Arc<Usage>)>>,
    adapters: Mutex<HashMap<String, Arc<Adapter>>>,
    permits: Arc<tokio::sync::Semaphore>,
}
impl State {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            connection: RwLock::new(None),
            leases: Mutex::new(HashMap::new()),
            adapters: Mutex::new(HashMap::new()),
            permits: Arc::new(tokio::sync::Semaphore::new(64)),
        })
    }
    pub(crate) fn configure(&self, connection: RelayConnection) {
        *self.connection.write().expect("network connector") = Some(connection);
    }
    pub(crate) fn invalidate(&self) {
        for (_, usage) in self.leases.lock().expect("network leases").values() {
            usage.cancel.cancel();
        }
        for (_, adapter) in self.adapters.lock().expect("network adapters").drain() {
            adapter.usage.cancel.cancel();
        }
    }
    fn usage(&self, policy: &Policy, grant: &Grant) -> Result<Arc<Usage>> {
        let grant = policy.bounds(grant)?;
        let mut leases = self.leases.lock().expect("network leases");
        // Keep cancelled identities until their original deadline to reject replay.
        leases.retain(|_, (_, u)| u.expires > tokio::time::Instant::now());
        if let Some((old, usage)) = leases.get(&grant.id) {
            if old != &grant || !usage.live() {
                return Err("network lease closed or changed".into());
            }
            return Ok(usage.clone());
        }
        if leases.len() >= 256 {
            return Err("network lease limit reached".into());
        }
        let usage = Usage::new(&grant);
        leases.insert(grant.id.clone(), (grant, usage.clone()));
        Ok(usage)
    }
    fn close(&self, id: &str) {
        if let Some((_, usage)) = self.leases.lock().expect("network leases").get(id) {
            usage.cancel.cancel();
        }
        if let Some(adapter) = self.adapters.lock().expect("network adapters").remove(id) {
            adapter.usage.cancel.cancel();
        }
    }
}
pub(crate) fn policy(proxy: &Proxy) -> Policy {
    match proxy.mounts.get(network::PATH).map(Mount::unrestricted) {
        Some(Mount::Network(policy)) => policy.as_ref().clone(),
        _ => Policy::default(),
    }
}
fn response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}
fn failure(error: impl std::fmt::Display) -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error":error.to_string()}).to_string(),
    )
        .into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusQuery {
    id: String,
    side: StatusSide,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum StatusSide {
    Ingress,
    Exit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    grant: Grant,
    host: Option<String>,
    port: Option<u16>,
    url: Option<String>,
    output: Option<String>,
    #[serde(default)]
    overwrite: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    grant: Grant,
    token: String,
    #[serde(default = "socks_mode")]
    mode: String,
    host: Option<String>,
    port: Option<u16>,
    #[serde(default)]
    listen_port: u16,
}
fn socks_mode() -> String {
    "socks5".into()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    id: String,
    command: Vec<String>,
    cwd: Option<std::path::PathBuf>,
    #[serde(default)]
    proxy_aware: bool,
}
pub(super) async fn forward(proxy: &Arc<Proxy>, mut request: Request) -> Response {
    let op = request
        .uri()
        .path()
        .strip_prefix(network::INTERNAL)
        .unwrap_or("");
    let state = &proxy.transports.network;
    let policy = policy(proxy);
    if op == "/info" && request.method() == axum::http::Method::GET {
        if proxy
            .mounts
            .get(network::PATH)
            .is_some_and(|m| m.mode() & 0o400 == 0)
        {
            return failure("network resource is not readable");
        }
        return response(
            json!({"protocol":network::PROTOCOL,"resource":network::PATH,"policy":policy,
            "capabilities":["tcp","dns","fetch","socks5-connect","run-proxy-aware"],
            "extensions":{"udp":false,"p2p":false,"shared_cache":false,"delta_transfer":false,"automatic_selection":false}}),
        );
    }
    if request.method() != axum::http::Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let op = op.to_owned();
    let bytes = match to_bytes(
        std::mem::replace(request.body_mut(), Body::empty()),
        network::CONTROL_LIMIT,
    )
    .await
    {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    if op == "/close" {
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return failure(e),
        };
        let Some(id) = value["id"].as_str().filter(|s| network::valid_id(s)) else {
            return failure("invalid network lease");
        };
        state.close(id);
        return response(json!({"id":id,"status":"closed"}));
    }
    if op == "/status" {
        let query: StatusQuery = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return failure(e),
        };
        if !network::valid_id(&query.id) {
            return failure("invalid network lease");
        }
        // A device can be both ends of the same lease. Keep the two physical
        // accounting boundaries distinct even when their publisher is shared.
        match query.side {
            StatusSide::Exit => {
                if let Some((_, usage)) =
                    state.leases.lock().expect("network leases").get(&query.id)
                {
                    return response(usage.snapshot());
                }
            }
            StatusSide::Ingress => {
                if let Some(adapter) = state
                    .adapters
                    .lock()
                    .expect("network adapters")
                    .get(&query.id)
                {
                    let mut value = adapter.usage.snapshot();
                    let sent = value["received_bytes"].clone();
                    value["received_bytes"] = value["sent_bytes"].clone();
                    value["sent_bytes"] = sent;
                    value["mode"] = json!(adapter.mode);
                    value["listen"] = json!(adapter.address.to_string());
                    if let Some(target) = &adapter.target {
                        value["target"] = json!(target);
                    }
                    return response(value);
                }
            }
        }
        return response(json!({"active":false}));
    }
    if !proxy
        .mounts
        .get(network::PATH)
        .is_some_and(|m| m.mode() & 0o100 != 0)
    {
        return failure("network resource is not executable on this device");
    }
    if op == "/adapter" {
        let open: Open = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return failure(e),
        };
        return match open_adapter(state.clone(), open).await {
            Ok(v) => response(v),
            Err(e) => failure(e),
        };
    }
    if op == "/run" {
        let run: Run = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return failure(e),
        };
        if !policy.allow_run {
            return failure("network command execution is disabled on this device");
        }
        return match run_command(state, run).await {
            Ok(v) => response(v),
            Err(e) => failure(e),
        };
    }
    if !matches!(op.as_str(), "/connect" | "/dns" | "/test" | "/fetch") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let input: Operation = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return failure(e),
    };
    let grant = match policy.bounds(&input.grant) {
        Ok(g) => g,
        Err(e) => return failure(e),
    };
    let usage = match state.usage(&policy, &grant) {
        Ok(u) => u,
        Err(e) => return failure(e),
    };
    let permit = match usage.permits.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return failure("network connection limit reached"),
    };
    let global = match state.permits.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return failure("device network limit reached"),
    };
    let usage_for_end = usage.clone();
    let result = tokio::select! {
        _=usage_for_end.ended()=>Err("network lease ended".into()),
        result=async {
            if op=="/fetch" {return fetch(proxy,&policy,&grant,usage.clone(),input).await.map(response);}
            let host=input.host.as_deref().ok_or("missing target host")?;
            let port=input.port.ok_or("missing target port")?;
            if op=="/dns" {return Ok(response(json!({"addresses":network::resolve(&policy,&grant,host,port).await?})));}
            let started=tokio::time::Instant::now();
            let tcp=network::dial(&policy,&grant,host,port).await?;
            let address=tcp.peer_addr()?;
            if op=="/test" {return Ok(response(json!({"connected":true,"address":address,"latency_ms":started.elapsed().as_secs_f64()*1000.0})));}
            if request.headers().get(header::UPGRADE).is_none_or(|v|v!=network::PROTOCOL)
                || request.headers().get(header::CONNECTION).is_none_or(|v| !v.to_str().unwrap_or("").eq_ignore_ascii_case("upgrade")) {
                return Err("native network upgrade required".into());
            }
            let upgraded=hyper::upgrade::on(&mut request);
            let id=grant.id.clone();
            let host=host.to_owned();
            tokio::spawn(async move {
                let _permits=(permit,global);
                let task=async {
                    let socket=timeout(Duration::from_secs(10),upgraded).await??;
                    let mut tunnel=TokioIo::new(socket);
                    let mut tcp=Metered{inner:tcp,usage:usage.clone()};
                    tokio::io::copy_bidirectional_with_sizes(&mut tunnel,&mut tcp,network::CHUNK,network::CHUNK).await?;
                    Ok::<(),crate::Error>(())
                };
                let outcome=tokio::select!{r=task=>r,_=usage.ended()=>Err("network lease ended".into())};
                eprintln!("{}",json!({"event":"network.connection.closed","id":id,"host":host,"port":port,
                    "address":address,"usage":usage.snapshot(),"ok":outcome.is_ok()}));
            });
            Ok(Response::builder().status(StatusCode::SWITCHING_PROTOCOLS).header(header::CONNECTION,"upgrade")
                .header(header::UPGRADE,network::PROTOCOL).body(Body::empty())?)
        }=>result,
    };
    match result {
        Ok(r) => r,
        Err(e) => failure(e),
    }
}
async fn open_adapter(state: Arc<State>, open: Open) -> Result<Value> {
    open.grant.validate()?;
    if !network::valid_id(&open.token)
        || !matches!(open.mode.as_str(), "socks5" | "tcp")
        || (open.mode == "tcp" && (open.host.is_none() || open.port.is_none()))
    {
        return Err("invalid network adapter request".into());
    }
    let connector = state
        .connection
        .read()
        .expect("network connector")
        .clone()
        .ok_or("publisher connector unavailable")?;
    let listener = TcpListener::bind(("127.0.0.1", open.listen_port)).await?;
    let address = listener.local_addr()?;
    let secret = network::random_id()?;
    let usage = Usage::new(&open.grant);
    let target_label = open
        .host
        .as_deref()
        .zip(open.port)
        .filter(|_| open.mode == "tcp")
        .map(|(host, port)| format!("{host}:{port}"));
    let adapter = Arc::new(Adapter {
        usage: usage.clone(),
        secret: secret.clone(),
        address,
        mode: open.mode.clone(),
        target: target_label.clone(),
    });
    {
        let mut adapters = state.adapters.lock().expect("network adapters");
        adapters.retain(|_, a| a.usage.live());
        if adapters.len() >= 64 || adapters.contains_key(&open.grant.id) {
            return Err("network adapter limit or duplicate lease".into());
        }
        adapters.insert(open.grant.id.clone(), adapter);
    }
    let id = open.grant.id.clone();
    let receipt = json!({"id":id,"status":"open","host":"127.0.0.1","port":address.port(),"listen":address.to_string(),"target":target_label,"mode":open.mode,
        "proxy_url":if open.mode=="socks5"{Some(format!("socks5h://ssmcp:{secret}@{address}"))}else{None},
        "expires_in":open.grant.ttl_secs,"authentication":if open.mode=="socks5"{"username-password"}else{"loopback"}});
    tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                _=usage.ended()=>break,
                accepted=listener.accept()=>{
                    let Ok((mut tcp,_))=accepted else{break;};
                    let Ok(permit)=usage.permits.clone().try_acquire_owned() else{continue;};
                    let Ok(global)=state.permits.clone().try_acquire_owned() else{continue;};
                    let (connector,token,secret,usage,mode,target)=(connector.clone(),open.token.clone(),secret.clone(),usage.clone(),
                        open.mode.clone(),open.host.clone().zip(open.port));
                    tasks.spawn(async move {
                        let _permits=(permit,global);
                        let job=async {
                            tcp.set_nodelay(true)?;
                            let (host,port)=if mode=="socks5" {timeout(Duration::from_secs(10),network::socks::target(&mut tcp,&secret)).await??}
                                else {target.ok_or("missing fixed TCP target")?};
                            let socket=match connect_relay(&connector,&token,&host,port).await {
                                Ok(s)=>s,Err(e)=>{if mode=="socks5"{let _=network::socks::reply(&mut tcp,2).await;}return Err(e);}
                            };
                            if mode=="socks5"{network::socks::reply(&mut tcp,0).await?;}
                            usage.touch();
                            // Count bytes at the ingress; EOF is an empty native frame.
                            crate::tunnel::bridge(socket,Metered{inner:tcp,usage:usage.clone()}).await
                        };
                        tokio::select!{r=job=>r,_=usage.ended()=>Err("network lease ended".into())}
                    });
                }
                Some(_)=tasks.join_next()=>{},
            }
        }
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        state.adapters.lock().expect("network adapters").remove(&id);
    });
    Ok(receipt)
}
async fn connect_relay(
    c: &RelayConnection,
    token: &str,
    host: &str,
    port: u16,
) -> Result<tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>> {
    c.authorization.check_active()?;
    let mut url = c.authorization.tunnel_url();
    url.set_path(network::PUBLIC);
    url.set_query(None);
    url.set_scheme("wss")
        .map_err(|_| "invalid network relay scheme")?;
    let mut request = url.as_str().into_client_request()?;
    request
        .headers_mut()
        .insert("x-ssmcp-network-token", token.parse()?);
    request
        .headers_mut()
        .insert("x-ssmcp-network-host", host.parse()?);
    request
        .headers_mut()
        .insert("x-ssmcp-network-port", port.to_string().parse()?);
    let tls = c.authorization.tls();
    let stream = crate::tunnel::connect_tls(&tls, &url, c.connection.as_ref()).await?;
    c.authorization
        .verify_tunnel_peer(stream.get_ref().1.peer_certificates(), None)?;
    let (socket, _) = timeout(
        Duration::from_secs(15),
        client_async_with_config(
            request,
            MaybeTlsStream::Rustls(stream),
            Some(crate::tunnel::websocket_config()),
        ),
    )
    .await?
    .map_err(|_| "network relay refused the connection; no local fallback")?;
    Ok(socket)
}
struct CurlConfig {
    directory: std::path::PathBuf,
    path: std::path::PathBuf,
}
impl CurlConfig {
    fn new(proxy: &str) -> Result<Self> {
        use std::io::Write;
        let directory =
            std::env::temp_dir().join(format!("ssmcp-network-{}", network::random_id()?));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        let config = Self {
            path: directory.join("curl.conf"),
            directory,
        };
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&config.path)?;
        write!(
            file,
            "proxy = \"{proxy}\"\nnoproxy = \"\"\nproto = \"=http,https\"\n"
        )?;
        Ok(config)
    }
}
impl Drop for CurlConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.directory);
    }
}
struct ChildGroup(Option<u32>);
impl Drop for ChildGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.0 {
            // SAFETY: the child is placed in a new process group with this ID.
            unsafe {
                libc::kill(-(id as i32), libc::SIGKILL);
            }
        }
    }
}
async fn read_limited(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(262145).read_to_end(&mut bytes).await?;
    if bytes.len() > 262144 {
        return Err("command output exceeds 256 KiB".into());
    }
    Ok(bytes)
}
async fn git_proxy_settings(run: &Run, url: &str) -> Result<Vec<(String, String)>> {
    // URL-specific HTTP and per-remote proxy settings override http.proxy. Inspect
    // the same repository, then override every configured route in the child only.
    let mut query = tokio::process::Command::new(&run.command[0]);
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    crate::client::android::shell::prepare(&mut query, false)?;
    query
        .args([
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            "^(http(\\..*)?\\.proxy|remote\\..*\\.proxy|protocol\\..*\\.allow)$",
        ])
        .env("GIT_CONFIG_COUNT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = &run.cwd {
        query.current_dir(cwd);
    }
    let mut child = query.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or("git configuration output unavailable")?;
    let result = timeout(Duration::from_secs(5), async {
        let (bytes, status) = tokio::try_join!(read_limited(stdout), async {
            Ok::<_, crate::Error>(child.wait().await?)
        })?;
        if !status.success() && status.code() != Some(1) {
            return Err("could not inspect Git network settings".into());
        }
        Ok::<_, crate::Error>(bytes)
    })
    .await??;
    let mut settings = vec![
        ("http.proxy".to_owned(), url.to_owned()),
        ("protocol.allow".to_owned(), "never".to_owned()),
    ];
    for key in std::str::from_utf8(&result)?
        .split('\0')
        .filter(|k| !k.is_empty())
    {
        if settings.len() >= 128 || key.len() > 4096 {
            return Err("too many Git network settings".into());
        }
        settings.push((
            key.to_owned(),
            if key.starts_with("protocol.") {
                "never"
            } else {
                url
            }
            .to_owned(),
        ));
    }
    settings.push(("protocol.https.allow".to_owned(), "always".to_owned()));
    Ok(settings)
}
async fn run_command(state: &State, run: Run) -> Result<Value> {
    let adapter = state
        .adapters
        .lock()
        .expect("network adapters")
        .get(&run.id)
        .cloned()
        .ok_or("network adapter unavailable")?;
    if !adapter.usage.live() || adapter.mode != "socks5" {
        return Err("active SOCKS5 lease required".into());
    }
    if run.command.is_empty()
        || run.command.len() > 128
        || run
            .command
            .iter()
            .any(|v| v.len() > 16384 || v.contains('\0'))
    {
        return Err("provide a bounded command argument array".into());
    }
    let executable = std::path::Path::new(&run.command[0])
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if !run.proxy_aware && !matches!(executable, "git" | "curl") {
        return Err("command must support SOCKS5 proxy variables; set proxy_aware=true after checking the application's behavior".into());
    }
    let url = format!("socks5h://ssmcp:{}@{}", adapter.secret, adapter.address);
    // A private, short-lived config keeps SOCKS credentials out of process argv.
    let curl_config = if executable == "curl" {
        Some(CurlConfig::new(&url)?)
    } else {
        None
    };
    let mut command = tokio::process::Command::new(&run.command[0]);
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    crate::client::android::shell::prepare(&mut command, false)?;
    // curl's explicit final options override conflicting environment and config.
    if executable == "curl" {
        command.arg("--disable");
    }
    command.args(&run.command[1..]);
    if executable == "curl" {
        if run.command[1..].iter().any(|s| {
            s == "--next"
                || s == "-:"
                || s.starts_with("-K")
                || s == "--config"
                || s.starts_with("--config=")
        }) {
            return Err(
                "net run curl does not accept config files or multiple option groups".into(),
            );
        }
        command
            .arg("--config")
            .arg(&curl_config.as_ref().expect("curl configuration").path);
    }
    if executable == "git" {
        // CLI -c overrides and alternate transports would defeat environment proxy control.
        if run.command[1..].iter().any(|s| {
            s.starts_with("--config-env")
                || s.starts_with("-c")
                || s.starts_with("-C")
                || s.starts_with("--git-dir")
                || s.starts_with("--work-tree")
        }) {
            return Err("net run git does not accept per-command config overrides".into());
        }
        let settings = git_proxy_settings(&run, &url).await?;
        command
            .env("GIT_CONFIG_COUNT", settings.len().to_string())
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG")
            .env("GIT_TERMINAL_PROMPT", "0");
        for (i, (key, value)) in settings.into_iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{i}"), key)
                .env(format!("GIT_CONFIG_VALUE_{i}"), value);
        }
    }
    for name in [
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
    ] {
        command.env(name, &url);
    }
    for name in ["NO_PROXY", "no_proxy"] {
        command.env(name, "");
    }
    command
        .env_remove("GIT_PROXY_COMMAND")
        .env_remove("GIT_SSH_COMMAND");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = run.cwd {
        command.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let mut child = command.spawn()?;
    let _group = ChildGroup(child.id());
    let stdout = child.stdout.take().ok_or("stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("stderr unavailable")?;
    let completed = async {
        let (stdout, stderr, status) =
            tokio::try_join!(read_limited(stdout), read_limited(stderr), async {
                Ok::<_, crate::Error>(child.wait().await?)
            })?;
        Ok(
            json!({"exit_code":status.code(),"stdout":String::from_utf8_lossy(&stdout),"stderr":String::from_utf8_lossy(&stderr),
            "proxy_scope":"child-process","network_isolation":false,"id":run.id}),
        )
    };
    tokio::select! {result=completed=>result,_=adapter.usage.ended()=>{let _=child.kill().await;Err("network lease ended; command terminated".into())}}
}
trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
struct Driver(tokio::task::JoinHandle<()>);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn fetch(
    proxy: &Arc<Proxy>,
    policy: &Policy,
    grant: &Grant,
    usage: Arc<Usage>,
    input: Operation,
) -> Result<Value> {
    let url = Url::parse(input.url.as_deref().ok_or("missing URL")?)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("fetch requires an HTTP(S) URL without credentials or fragment".into());
    }
    let host = url
        .host_str()
        .ok_or("missing URL host")?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or("missing URL port")?;
    let tcp = network::dial(policy, grant, host, port).await?;
    let tcp = Metered {
        inner: tcp,
        usage: usage.clone(),
    };
    let stream: Box<dyn Stream> = if url.scheme() == "https" {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(crate::tls_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.to_owned())?;
        Box::new(
            timeout(
                Duration::from_secs(10),
                tokio_rustls::TlsConnector::from(Arc::new(tls)).connect(name, tcp),
            )
            .await??,
        )
    } else {
        Box::new(tcp)
    };
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let _driver = Driver(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let host_header = if url.port().is_some() {
        format!("{}:{port}", url.host().ok_or("host")?)
    } else {
        url.host().ok_or("host")?.to_string()
    };
    let request = hyper::Request::get(path)
        .header(header::HOST, host_header)
        .header(
            header::USER_AGENT,
            concat!("ssmcp/", env!("CARGO_PKG_VERSION")),
        )
        .header(header::CONNECTION, "close")
        .body(Body::empty())?;
    let response = timeout(Duration::from_secs(15), sender.send_request(request)).await??;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "fetch returned HTTP {}; redirects require a new authorized fetch",
            status.as_u16()
        )
        .into());
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let mut stream = Body::new(response.into_body()).into_data_stream();
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut size = 0u64;
    let mut memory = Vec::new();
    let mut output = if let Some(path) = input.output.as_deref() {
        let mut filesystem = super::filesystem::Filesystem::default();
        filesystem
            .check(proxy, &proxy.mounts, super::filesystem::parent(path), 0o300)
            .await?;
        if input.overwrite {
            filesystem.check(proxy, &proxy.mounts, path, 0o200).await?;
        }
        let (mount, tail) = shell::native_target(proxy, path)
            .ok_or("output must be inside a native mounted directory")?;
        let mount = mount.clone();
        let tail = tail.to_owned();
        let overwrite = input.overwrite;
        let (stage, file) = tokio::task::spawn_blocking({
            let mount = mount.clone();
            move || mount.prepare_upload(&tail, overwrite)
        })
        .await??;
        Some((mount, stage, tokio::fs::File::from_std(file)))
    } else {
        None
    };
    while let Some(bytes) = timeout(Duration::from_secs(grant.idle_secs), stream.next()).await? {
        let bytes = bytes?;
        size = size
            .checked_add(bytes.len() as u64)
            .ok_or("download too large")?;
        if size > grant.max_bytes {
            return Err("download exceeds network quota".into());
        }
        hash.update(&bytes);
        if let Some((_, _, file)) = &mut output {
            file.write_all(&bytes).await?;
        } else {
            if size > 32 * 1024 {
                return Err(
                    "response exceeds 32 KiB; provide output on the exit device and use transfer"
                        .into(),
                );
            }
            memory.extend_from_slice(&bytes);
        }
    }
    let digest = data_encoding::HEXLOWER.encode(hash.finish().as_ref());
    if let Some((mount, stage, mut file)) = output {
        file.flush().await?;
        file.sync_all().await?;
        let file = file.into_std().await;
        let stamp = crate::config::native::transfer::Stamp::of(&file)?;
        if !usage.live() {
            return Err("network lease ended before file publication".into());
        }
        tokio::task::spawn_blocking(move || mount.commit_upload(stage, &stamp)).await??;
    }
    let mut receipt = json!({"status":status.as_u16(),"size":size,"sha256":digest,"content_type":content_type,"output":input.output,"usage":usage.snapshot()});
    if input.output.is_none() {
        match String::from_utf8(memory) {
            Ok(text) => receipt["text"] = json!(text),
            Err(e) => receipt["base64"] = json!(data_encoding::BASE64.encode(e.as_bytes())),
        }
    }
    Ok(receipt)
}
