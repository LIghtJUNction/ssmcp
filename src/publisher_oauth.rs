//! OAuth authorization for the publisher. Account sign-in is provided by Meter.
use std::{
    env,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderValue, Method, Request, StatusCode, Uri, header},
    routing::get,
};
use data_encoding::BASE64URL_NOPAD;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use rustls::{ClientConfig, pki_types::ServerName};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};

use tokio_rustls::TlsConnector;
use url::{Position, Url};

use crate::{Result, config::Host, tunnel};

#[derive(Deserialize)]
struct Metadata {
    issuer: Url,
    authorization_endpoint: Url,
    token_endpoint: Url,
    registration_endpoint: Url,
}

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: Url,
    authorization_servers: Vec<Url>,
}

#[derive(Deserialize)]
struct Registration {
    client_id: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    token_type: String,
}

#[derive(Deserialize, Serialize)]
struct Saved {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires: u64,
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

struct Listener {
    state: String,
    sender: Mutex<Option<oneshot::Sender<Callback>>>,
}

pub(crate) struct Session {
    tls: Arc<ClientConfig>,
    issuer: Url,
    resource: String,
    path: PathBuf,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| "could not generate OAuth randomness")?;
    Ok(BASE64URL_NOPAD.encode(&bytes))
}

fn same_origin_endpoint(origin: &Url, url: &Url) -> bool {
    url.origin() == origin.origin()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

impl Session {
    pub(crate) fn new(destination: &str, host: &Host) -> Result<Self> {
        Self::at(destination, host, state_directory(None)?)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn for_android(
        destination: &str,
        host: &Host,
        state: &std::path::Path,
    ) -> Result<Self> {
        Self::at(
            destination,
            host,
            state_directory(Some(state.join(".local/state")))?,
        )
    }

    fn at(destination: &str, host: &Host, directory: PathBuf) -> Result<Self> {
        let (username, hostname) = destination.split_once('@').ok_or("expected user@server")?;
        let issuer = Url::parse(&format!("https://{hostname}:{}", host.server_port))?;
        let resource = issuer.join(&format!("tunnel/{username}"))?.to_string();
        let key = ring::digest::digest(&ring::digest::SHA256, resource.as_bytes());
        Ok(Self {
            tls: Arc::new(tunnel::client_tls(host)?),
            issuer,
            resource,
            path: directory.join(format!("{}.json", BASE64URL_NOPAD.encode(key.as_ref()))),
        })
    }

    async fn json_response<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: Option<(&str, String)>,
        allow_missing: bool,
    ) -> Result<Option<T>> {
        let bytes = timeout(Duration::from_secs(12), async {
            let host = url
                .host_str()
                .ok_or("missing OAuth host")?
                .trim_matches(['[', ']']);
            let port = url.port_or_known_default().ok_or("missing OAuth port")?;
            let stream = TcpStream::connect((host, port)).await?;
            let tls = TlsConnector::from(self.tls.clone());
            let stream = tls
                .connect(ServerName::try_from(host.to_owned())?, stream)
                .await?;
            let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
            let mut request = Request::builder()
                .method(method)
                .uri(&url[Position::BeforePath..Position::AfterQuery])
                .header(
                    header::HOST,
                    &url[Position::BeforeHost..Position::AfterPort],
                )
                .header(header::ACCEPT, "application/json")
                .header(header::CONNECTION, "close");
            let body = match body {
                Some((kind, body)) => {
                    request = request.header(header::CONTENT_TYPE, kind);
                    Body::from(body)
                }
                None => Body::empty(),
            };
            let request = request.body(body)?;
            let exchange = async {
                let response = sender.send_request(request).await?;
                if allow_missing && response.status() == StatusCode::NOT_FOUND {
                    return Ok(None);
                }
                if !response.status().is_success() {
                    return Err(
                        format!("OAuth endpoint returned HTTP {}", response.status()).into(),
                    );
                }
                Result::Ok(Some(
                    to_bytes(Body::new(response.into_body()), 64 * 1024).await?,
                ))
            };
            tokio::pin!(exchange);
            tokio::select! {
                biased;
                result = &mut exchange => result,
                result = connection => match result {
                    Ok(()) => exchange.await,
                    Err(error) => Err(error.into()),
                },
            }
        })
        .await??;
        bytes
            .map(|bytes| serde_json::from_slice(&bytes).map_err(Into::into))
            .transpose()
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: Option<(&str, String)>,
    ) -> Result<T> {
        self.json_response(method, url, body, false)
            .await?
            .ok_or_else(|| "missing OAuth response".into())
    }

    async fn metadata(&self) -> Result<Metadata> {
        let resource = Url::parse(&self.resource)?;
        let discovery = self.issuer.join(&format!(
            "/.well-known/oauth-protected-resource{}",
            resource.path()
        ))?;
        let issuer = match self
            .json_response::<ResourceMetadata>(Method::GET, discovery, None, true)
            .await?
        {
            Some(document) => {
                let [issuer] = document.authorization_servers.as_slice() else {
                    return Err("publisher resource must advertise one authorization server".into());
                };
                if document.resource != resource || !same_origin_endpoint(&self.issuer, issuer) {
                    return Err(
                        "publisher resource metadata identifies an unexpected resource or issuer"
                            .into(),
                    );
                }
                issuer.clone()
            }
            None => self.issuer.clone(),
        };
        let discovery = self.issuer.join(&format!(
            "/.well-known/oauth-authorization-server{}",
            issuer.path().trim_end_matches('/')
        ))?;
        let document: Metadata = self.json(Method::GET, discovery, None).await?;
        if document.issuer != issuer
            || [
                &document.authorization_endpoint,
                &document.token_endpoint,
                &document.registration_endpoint,
            ]
            .into_iter()
            .any(|url| !same_origin_endpoint(&self.issuer, url))
        {
            return Err("OAuth metadata must come from the selected host and advertise same-origin HTTPS endpoints".into());
        }
        Ok(document)
    }

    pub(crate) async fn login(&self) -> Result<()> {
        self.authorize(true).await
    }

    #[cfg(target_os = "android")]
    pub(crate) async fn login_from_menu(&self) -> Result<()> {
        self.authorize(false).await
    }

    async fn authorize(&self, show_url: bool) -> Result<()> {
        let metadata = self.metadata().await?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let redirect = format!("http://{}/callback", listener.local_addr()?);
        let registration: Registration = self.json(Method::POST, metadata.registration_endpoint,
            Some(("application/json", serde_json::json!({
                "client_name":"SSMCP Publisher","redirect_uris":[redirect],
                "token_endpoint_auth_method":"none",
                "grant_types":["authorization_code","refresh_token"],"response_types":["code"]
            }).to_string()))).await?;
        if !valid_value(&registration.client_id) {
            return Err("invalid OAuth client ID".into());
        }
        let verifier = random()?;
        let challenge = BASE64URL_NOPAD
            .encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref());
        let state = random()?;
        let mut authorization = metadata.authorization_endpoint;
        authorization.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", &registration.client_id),
            ("redirect_uri", &redirect),
            ("resource", &self.resource),
            ("scope", "publish"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        let (send, receive) = oneshot::channel();
        let (stop, stopping) = oneshot::channel::<()>();
        let app = Router::new()
            .route("/callback", get(receive_callback))
            .with_state(Arc::new(Listener {
                state,
                sender: Mutex::new(Some(send)),
            }));
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopping.await;
                })
                .await
        });
        if show_url {
            eprintln!("Authorize this publisher in your browser:\n{authorization}");
        }
        let callback: Result<Callback> = async {
            let browser = open_browser(&authorization);
            if !show_url
                && let Some(mut opener) = browser?
                && !timeout(Duration::from_secs(10), opener.wait())
                    .await??
                    .success()
            {
                return Err("could not open the authorization page in the browser".into());
            }
            timeout(Duration::from_secs(300), receive)
                .await
                .map_err(|_| "OAuth login timed out")?
                .map_err(Into::into)
        }
        .await;
        let _ = stop.send(());
        let mut server = server;
        if timeout(Duration::from_secs(1), &mut server).await.is_err() {
            server.abort();
        }
        let callback: Callback = callback?;
        if let Some(error) = callback.error {
            return Err(match error.as_str() {
                "connection_name_taken" => "This connection name belongs to another account.",
                "invalid_connection_name" => "Choose a valid, unreserved connection name.",
                "connection_name_limit" => {
                    "This account has reached its limit of connection names."
                }
                "server_error" => "The server could not register this connection name.",
                _ => "OAuth authorization was declined.",
            }
            .into());
        }
        let code = callback.code.ok_or("OAuth authorization was declined")?;
        let saved = self
            .exchange(
                metadata.token_endpoint,
                registration.client_id,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("redirect_uri", &redirect),
                    ("code_verifier", &verifier),
                    ("resource", &self.resource),
                ],
            )
            .await?;
        let _lock = self.lock().await?;
        self.save(&saved)?;
        Ok(())
    }

    async fn exchange(
        &self,
        url: Url,
        client_id: String,
        fields: &[(&str, &str)],
    ) -> Result<Saved> {
        let mut form: Vec<_> = fields.to_vec();
        form.push(("client_id", &client_id));
        let token: Token = self
            .json(
                Method::POST,
                url,
                Some((
                    "application/x-www-form-urlencoded",
                    serde_urlencoded::to_string(form)?,
                )),
            )
            .await?;
        if !token.token_type.eq_ignore_ascii_case("bearer")
            || !(1..=86_400).contains(&token.expires_in)
            || !valid_value(&token.access_token)
            || !valid_value(&token.refresh_token)
        {
            return Err("authorization server returned invalid credentials".into());
        }
        Ok(Saved {
            client_id,
            access_token: token.access_token,
            refresh_token: token.refresh_token,
            expires: now()? + token.expires_in,
        })
    }

    pub(crate) async fn header(&self) -> Result<HeaderValue> {
        let initial = self.load()?;
        let saved = if initial.expires > now()? + 30 {
            initial
        } else {
            let _lock = self.lock().await?;
            let previous = self.load()?;
            if previous.expires > now()? + 30 {
                previous
            } else {
                let endpoint = self.metadata().await?.token_endpoint;
                let refreshed = self
                    .exchange(
                        endpoint,
                        previous.client_id,
                        &[
                            ("grant_type", "refresh_token"),
                            ("refresh_token", &previous.refresh_token),
                            ("resource", &self.resource),
                        ],
                    )
                    .await
                    .map_err(|error| {
                        format!("could not refresh publishing authorization: {error}; run ssmcp login again")
                    })?;
                self.save(&refreshed)?;
                refreshed
            }
        };
        let mut header = HeaderValue::from_str(&format!("Bearer {}", saved.access_token))?;
        header.set_sensitive(true);
        Ok(header)
    }

    fn load(&self) -> Result<Saved> {
        let file = open_private(&self.path, false).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                "no publishing authorization saved; run ssmcp login with this host or alias".into()
            } else {
                error.to_string()
            }
        })?;
        let mut bytes = Vec::new();
        file.take(16 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 16 * 1024 {
            return Err("OAuth credential file exceeds its size limit".into());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save(&self, saved: &Saved) -> Result<()> {
        let temp = self.path.with_extension(format!("{}.tmp", random()?));
        let result = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp)?;
            file.write_all(&serde_json::to_vec(saved)?)?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    async fn lock(&self) -> Result<File> {
        let file = open_private(&self.path.with_extension("lock"), true)?;
        timeout(Duration::from_secs(15), async {
            loop {
                match file.try_lock() {
                    Ok(()) => return Ok(file),
                    Err(TryLockError::WouldBlock) => {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                    Err(TryLockError::Error(error)) => return Err(error),
                }
            }
        })
        .await?
        .map_err(Into::into)
    }
}

fn valid_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())
}

async fn receive_callback(
    State(listener): State<Arc<Listener>>,
    uri: Uri,
) -> (StatusCode, &'static str) {
    let callback = uri
        .query()
        .filter(|query| query.len() <= 8192)
        .and_then(|query| serde_urlencoded::from_str::<Callback>(query).ok());
    let Some(callback) = callback.filter(|callback| {
        callback.state == listener.state
            && (callback.code.as_deref().is_some_and(valid_value) || callback.error.is_some())
    }) else {
        return (StatusCode::BAD_REQUEST, "Invalid OAuth callback.");
    };
    if let Ok(mut sender) = listener.sender.lock()
        && let Some(sender) = sender.take()
    {
        let _ = sender.send(callback);
        (
            StatusCode::OK,
            "Authorization response received. Return to SSMCP.",
        )
    } else {
        (StatusCode::GONE, "Authorization is already complete.")
    }
}

fn open_browser(url: &Url) -> io::Result<Option<tokio::process::Child>> {
    let mut command = if cfg!(target_os = "android") {
        let mut command = tokio::process::Command::new("/system/bin/am");
        command.args([
            "start",
            "--user",
            "current",
            "-a",
            "android.intent.action.VIEW",
            "-d",
        ]);
        command
    } else if cfg!(target_os = "macos") {
        tokio::process::Command::new("open")
    } else if cfg!(windows) {
        return Ok(None);
    } else {
        tokio::process::Command::new("xdg-open")
    };
    command
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Some)
}

fn state_directory(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let dir = explicit
        .or_else(|| {
            env::var_os("XDG_STATE_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            crate::config::home_dir().map(|home| {
                home.join(if cfg!(windows) {
                    "AppData/Local"
                } else {
                    ".local/state"
                })
            })
        })
        .filter(|path| path.is_absolute())
        .ok_or("cannot determine the OAuth credential directory")?;
    let parent = dir.join("ssmcp");
    fs::create_dir_all(&parent)?;
    let directory = parent.join("oauth");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&directory)?;
    if !metadata.is_dir() || !private(&metadata) {
        return Err("OAuth credential directory must be private and owned by you".into());
    }
    Ok(directory)
}

fn private(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid requires no arguments.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn open_private(path: &Path, lock: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(lock).create(lock);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !private(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "OAuth credential file must be private and owned by you",
        ));
    }
    Ok(file)
}
