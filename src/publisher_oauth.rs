//! OAuth authorization for the publisher. Account sign-in is provided by Meter.
pub(crate) mod accounts;
mod device;
mod device_identity;
mod storage;
mod terminal_profile;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
pub(crate) use storage::resolve_publisher_name;
use storage::{open_private, prepare_private_directory, private, state_directory, state_root};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::State,
    http::{HeaderValue, Method, Request, Response, StatusCode, Uri, header},
    routing::get,
};
use data_encoding::BASE64URL_NOPAD;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

use url::{Position, Url};

use crate::{Result, config::Host, server_trust::Store, tunnel};

#[derive(Deserialize)]
struct Metadata {
    issuer: Url,
    authorization_endpoint: Url,
    token_endpoint: Url,
    registration_endpoint: Option<Url>,
    device_authorization_endpoint: Option<Url>,
    #[serde(default)]
    ssmcp_mobile_device_approval: Option<bool>,
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    #[serde(default)]
    grant_types_supported: Option<Vec<String>>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: Option<bool>,
}

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: Url,
    authorization_servers: Vec<Url>,
    ssmcp_connection_name: Option<ConnectionName>,
}

#[derive(Deserialize)]
struct ConnectionName {
    status: String,
    reason: Option<String>,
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

#[derive(Deserialize)]
struct OAuthFailure {
    error: String,
}

#[derive(Debug)]
struct CredentialsRejected;

impl std::fmt::Display for CredentialsRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("authorization server rejected the publisher credentials")
    }
}

impl std::error::Error for CredentialsRejected {}

#[derive(Deserialize, Serialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    refresh_token: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    expires: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<accounts::Account>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    logged_out_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consumer_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consumer_identity: Option<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Saved {
    fn active(&self) -> bool {
        self.logged_out_at.is_none()
    }
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

struct Listener {
    state: String,
    sender: Mutex<Option<oneshot::Sender<Callback>>>,
}

/// A browser-facing prompt. The poll secret never enters this structure.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DevicePrompt {
    pub code: String,
    pub url: String,
    pub expires_at: u64,
}

type PromptSender = tokio::sync::watch::Sender<Option<DevicePrompt>>;

/// Drop on success, failure, timeout or cancellation of the login future.
struct PendingPrompt<'a>(&'a PromptSender);

impl Drop for PendingPrompt<'_> {
    fn drop(&mut self) {
        self.0.send_replace(None);
    }
}

pub(crate) struct Session {
    prompt: Option<PromptSender>,
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    android_capabilities: Option<Arc<Mutex<Option<AndroidLoginCapabilities>>>>,
    tls: Arc<ClientConfig>,
    trust: Store,
    issuer: Url,
    resource: Url,
    requested: Url,
    name: Option<ConnectionName>,
    path: PathBuf,
    lan_token_file: Option<PathBuf>,
    device_name: Option<String>,
    scope: &'static str,
    consumer_profile: Option<String>,
    tunnel_connect: Option<crate::config::TunnelConnect>,
    terminal_profile: Option<terminal_profile::Approved>,
    generation: Mutex<Option<String>>,
}

#[derive(Clone, Copy)]
pub(crate) enum Browser {
    Terminal,
    DeviceCode,
    Mobile,
    Local,
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    AndroidMenu,
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    AndroidMenuChoice(AndroidLoginMode),
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AndroidLoginMode {
    #[default]
    Auto,
    DeviceCode,
    Mobile,
    Oauth,
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub(crate) struct AndroidLoginCapabilities {
    pub(crate) device_code: bool,
    pub(crate) mobile: bool,
    pub(crate) oauth: bool,
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
impl AndroidLoginCapabilities {
    fn from_discovery(metadata: &Metadata, scope: &str, registered: bool) -> Self {
        let grant = |name: &str| {
            metadata
                .grant_types_supported
                .as_ref()
                .is_none_or(|types| types.iter().any(|value| value == name))
        };
        let registration = metadata.registration_endpoint.is_some();
        let device_code = registration
            && metadata.device_authorization_endpoint.is_some()
            && grant("urn:ietf:params:oauth:grant-type:device_code");
        Self {
            device_code,
            mobile: device_code
                && scope == "publish"
                && registered
                && metadata.ssmcp_mobile_device_approval == Some(true),
            oauth: registration && grant("authorization_code"),
        }
    }
    pub(crate) fn supports(self, mode: AndroidLoginMode) -> bool {
        match mode {
            AndroidLoginMode::Auto => true,
            AndroidLoginMode::DeviceCode => self.device_code,
            AndroidLoginMode::Mobile => self.mobile,
            AndroidLoginMode::Oauth => self.oauth,
        }
    }
}

impl Browser {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Terminal | Self::DeviceCode | Self::Mobile | Self::Local
        )
    }

    fn is_mobile(self) -> bool {
        match self {
            Self::Mobile => true,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            Self::AndroidMenuChoice(AndroidLoginMode::Mobile) => true,
            _ => false,
        }
    }

    fn is_browser(self) -> bool {
        match self {
            Self::Local => true,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            Self::AndroidMenuChoice(AndroidLoginMode::Oauth) => true,
            _ => false,
        }
    }

    fn requires_device(self) -> bool {
        match self {
            Self::DeviceCode | Self::Mobile => true,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            Self::AndroidMenuChoice(AndroidLoginMode::DeviceCode | AndroidLoginMode::Mobile) => {
                true
            }
            _ => false,
        }
    }
}

fn saved(client_id: String, token: Token) -> Result<Saved> {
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
        account: None,
        logged_out_at: None,
        consumer_profile: None,
        consumer_identity: None,
    })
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
    url.origin() == origin.origin() && plain_endpoint(url)
}

fn plain_endpoint(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

fn oauth_tunnel_connect_for_url<'a>(
    requested: &Url,
    url: &Url,
    tunnel_connect: Option<&'a crate::config::TunnelConnect>,
) -> Option<&'a crate::config::TunnelConnect> {
    tunnel_connect.filter(|_| url.origin() == requested.origin())
}

async fn request(
    tls: &Arc<ClientConfig>,
    trust: &Store,
    interactive: bool,
    purpose: &str,
    method: Method,
    url: &Url,
    tunnel_connect: Option<&crate::config::TunnelConnect>,
    body: Option<(&str, String)>,
) -> Result<Response<Bytes>> {
    let stream = timeout(
        Duration::from_secs(12),
        tunnel::connect_tls(tls, url, tunnel_connect),
    )
    .await??;
    // Complete CA, hostname and handshake verification before checking the actual
    // peer key. Human confirmation is deliberately outside network timeouts.
    trust.verify(
        url,
        stream.get_ref().1.peer_certificates(),
        interactive,
        purpose,
    )?;
    timeout(Duration::from_secs(12), async {
        let mut builder = Request::builder()
            .method(method)
            .uri(&url[Position::BeforePath..Position::AfterQuery])
            .header(
                header::HOST,
                &url[Position::BeforeHost..Position::AfterPort],
            )
            .header(header::ACCEPT, "application/json")
            .header(header::CONNECTION, "close");
        if url.path() == "/.well-known/oauth-protected-resource/tunnel"
            || url
                .path()
                .starts_with("/.well-known/oauth-protected-resource/tunnel/")
        {
            builder = builder.header("x-ssmcp-discovery", "2");
        }
        let body = match body {
            Some((kind, body)) => {
                builder = builder.header(header::CONTENT_TYPE, kind);
                Body::from(body)
            }
            None => Body::empty(),
        };
        exchange_request(stream, builder.body(body)?).await
    })
    .await?
}

async fn exchange_request(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    request: Request<Body>,
) -> Result<Response<Bytes>> {
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
    let exchange = async {
        let (parts, body) = sender.send_request(request).await?.into_parts();
        let bytes = to_bytes(Body::new(body), 64 * 1024).await?;
        Ok(Response::from_parts(parts, bytes))
    };
    tokio::pin!(exchange);
    tokio::select! {
        biased;
        result = &mut exchange => result,
        result = connection => match result {
            Ok(()) => exchange.await,
            // A queued response still has to pass the complete-body check.
            Err(error) if error.is_shutdown() => exchange.await,
            Err(error) => Err(error.into()),
        },
    }
}

fn decode_json<T: DeserializeOwned>(response: Response<Bytes>) -> Result<T> {
    let status = response.status();
    if !status.is_success() {
        if matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED)
            && let Ok(failure) = serde_json::from_slice::<OAuthFailure>(response.body())
            && matches!(failure.error.as_str(), "invalid_grant" | "invalid_client")
        {
            return Err(CredentialsRejected.into());
        }
        return Err(format!("OAuth endpoint returned HTTP {status}").into());
    }
    if response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|content_type| content_type.to_str().ok())
        .and_then(|content_type| content_type.split(';').next())
        .is_some_and(|content_type| content_type.trim().eq_ignore_ascii_case("text/html"))
    {
        return Err("server returned an HTML page instead of OAuth metadata".into());
    }
    Ok(serde_json::from_slice(response.body())?)
}

async fn discover_publisher(
    tls: &Arc<ClientConfig>,
    trust: &Store,
    interactive: bool,
    requested: &Url,
    tunnel_connect: Option<&crate::config::TunnelConnect>,
) -> Result<(Url, Url, Option<ConnectionName>)> {
    let mut resource = requested.clone();
    let path = format!("/.well-known/oauth-protected-resource{}", resource.path());
    let discovery = resource.join(&path)?;
    let response = request(
        tls,
        trust,
        interactive,
        "publisher discovery",
        Method::GET,
        &discovery,
        oauth_tunnel_connect_for_url(requested, &discovery, tunnel_connect),
        None,
    )
    .await?;
    if response.status() == StatusCode::NOT_FOUND {
        let issuer = resource.join("/")?;
        return Ok((resource, issuer, None));
    }
    // An HTTPS origin can delegate only its own publisher discovery URL. OAuth
    // requests and the authenticated WebSocket go directly to the relay.
    let delegated = matches!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT
    );
    let response = if delegated {
        let location = response
            .headers()
            .get(header::LOCATION)
            .ok_or("missing publisher discovery redirect location")?;
        let relay = Url::parse(location.to_str()?)?;
        if relay.scheme() != "https" || relay.path() != path || !plain_endpoint(&relay) {
            return Err("publisher discovery redirect must use the same path over HTTPS".into());
        }
        resource = relay.join(resource.path())?;
        request(
            tls,
            trust,
            interactive,
            &format!(
                "publisher discovery delegated by {}",
                requested.origin().ascii_serialization()
            ),
            Method::GET,
            &relay,
            oauth_tunnel_connect_for_url(requested, &relay, tunnel_connect),
            None,
        )
        .await?
    } else {
        response
    };
    let document: ResourceMetadata = decode_json(response)?;
    let [issuer] = document.authorization_servers.as_slice() else {
        return Err("publisher resource must advertise one authorization server".into());
    };
    let valid = if delegated {
        document.resource == resource && same_origin_endpoint(&resource, issuer)
    } else {
        // A direct response may designate an HTTPS relay while retaining this origin
        // as the authorization server. Only the resource path may identify the account.
        document.resource.scheme() == "https"
            && document.resource.path() == resource.path()
            && plain_endpoint(&document.resource)
            && same_origin_endpoint(requested, issuer)
    };
    if !valid {
        return Err(
            "publisher resource metadata identifies an unexpected resource or issuer".into(),
        );
    }
    Ok((
        document.resource,
        issuer.clone(),
        document.ssmcp_connection_name,
    ))
}

impl Session {
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn with_device_prompt(mut self, tx: PromptSender) -> Self {
        self.prompt = Some(tx);
        self
    }

    fn present(&self, code: &str, url: &Url, lifetime: u64) -> Result<Option<PendingPrompt<'_>>> {
        let Some(tx) = &self.prompt else {
            return Ok(None);
        };
        tx.send_replace(Some(DevicePrompt {
            code: code.into(),
            url: url.to_string(),
            expires_at: now()?.saturating_add(lifetime),
        }));
        Ok(Some(PendingPrompt(tx)))
    }

    pub(crate) async fn new(
        destination: &str,
        host: &Host,
        browser: Option<Browser>,
    ) -> Result<Self> {
        Self::at(
            destination,
            host,
            state_directory(None, host.lan_token_file.is_none())?,
            browser,
            false,
        )
        .await
    }

    /// MCP consumer credentials are a different OAuth resource from the
    /// publisher's /tunnel/USERNAME capability. Never reuse publisher tokens.
    pub(crate) async fn for_root(
        destination: &str,
        host: &Host,
        browser: Option<Browser>,
    ) -> Result<Self> {
        Self::at(
            destination,
            host,
            state_directory(None, host.lan_token_file.is_none())?,
            browser,
            true,
        )
        .await
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) async fn for_android(
        destination: &str,
        host: &Host,
        state: &std::path::Path,
        browser: Browser,
    ) -> Result<Self> {
        let session = Self::at(
            destination,
            host,
            state_directory(
                Some(state.join(".local/state")),
                host.lan_token_file.is_none(),
            )?,
            Some(browser),
            false,
        )
        .await?;
        // A direct discovery response may designate a separate relay. Show that
        // identity in the Action menu before authorization or background startup.
        // This probe sends no HTTP; the real tunnel verifies its own TLS stream.
        let stream = tunnel::connect_tls(
            &session.tls,
            &session.tunnel_url(),
            host.tunnel_connect.as_ref(),
        )
        .await?;
        session.verify_tunnel_peer(stream.get_ref().1.peer_certificates(), Some(browser))?;
        Ok(session)
    }

    pub(crate) fn publisher_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    async fn at(
        destination: &str,
        host: &Host,
        directory: PathBuf,
        browser: Option<Browser>,
        root: bool,
    ) -> Result<Self> {
        let device_name = if root {
            Some("SSMCP Route".into())
        } else {
            device_identity::resolve(host.publisher_name.as_deref(), &directory)?
        };
        let (username, hostname) = crate::config::split_destination(destination)
            .ok_or("expected server or user@server")?;
        let requested = match username {
            Some(username) => Url::parse(&format!(
                "https://{hostname}:{}/tunnel/{username}",
                host.server_port
            ))?,
            None => Url::parse(&format!("https://{hostname}:{}/tunnel", host.server_port))?,
        };
        let requested = if root && host.lan_token_file.is_none() {
            requested.join("/mcp")?
        } else {
            requested
        };
        let tls = Arc::new(tunnel::client_tls(host)?);
        let trust = Store::at(
            directory
                .parent()
                .ok_or("missing SSMCP state root")?
                .to_owned(),
        )?;
        let interactive = browser.is_some_and(Browser::is_terminal);
        let (resource, issuer, name) = if host.lan_token_file.is_some() {
            let resource = if root {
                requested.join("/mcp")?
            } else {
                requested.clone()
            };
            (resource, requested.join("/")?, None)
        } else {
            discover_publisher(&tls, &trust, interactive, &requested, host.tunnel_connect.as_ref())
                .await
                .map_err(|error| -> crate::Error {
                    if error.is::<crate::server_trust::UntrustedServer>() {
                        return error;
                    }
                    format!(
                        "cannot discover SSMCP publishing at {hostname}. Check the relay address: {error}"
                    ).into()
                })?
        };
        let consumer_profile = root
            .then_some(host.consumer_profile.as_deref())
            .flatten()
            .filter(|profile| *profile != "default")
            .map(str::to_owned);
        if consumer_profile.is_some() && host.lan_token_file.is_some() {
            return Err("consumer profiles require OAuth".into());
        }
        let (directory, key) = if let Some(profile) = &consumer_profile {
            let directory = accounts::consumer_directory_from(&directory, true)?;
            (
                directory,
                accounts::consumer_key(&resource, &issuer, profile),
            )
        } else {
            (directory, accounts::credential_key(&resource, &issuer))
        };
        Ok(Self {
            prompt: None,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            android_capabilities: None,
            tls,
            trust,
            issuer,
            resource,
            requested,
            name,
            path: directory.join(format!("{key}.json")),
            lan_token_file: host.lan_token_file.clone(),
            device_name,
            scope: if root { "mcp" } else { "publish" },
            consumer_profile,
            tunnel_connect: host.tunnel_connect.clone(),
            terminal_profile: None,
            generation: Mutex::new(None),
        })
    }

    pub(crate) fn with_meter_owner_profile(
        mut self,
        path: &Path,
        destination: &str,
    ) -> Result<Self> {
        if self.consumer_profile.is_some() {
            return Err(
                "named consumer_profile cannot be combined with a Meter owner-terminal enrollment"
                    .into(),
            );
        }
        use terminal_profile::{Flow, PilotProfile, Role};
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Enrollment {
            issuer: Url,
            publisher_client: String,
            consumer_client: String,
            consumer_callback_port: std::num::NonZeroU16,
        }
        if self.lan_token_file.is_some() {
            return Err("Meter owner terminal requires an HTTPS OAuth relay".into());
        }
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.len() > 16_384 {
            return Err(
                "Meter owner-terminal profile must be a regular local file (at most 16 KiB)".into(),
            );
        }
        let mut input = String::new();
        File::open(path)?.take(16_385).read_to_string(&mut input)?;
        if input.len() > 16_384 {
            return Err("Meter owner-terminal profile is larger than 16 KiB".into());
        }
        let enrollment: Enrollment =
            toml::from_str(&input).map_err(|_| "invalid Meter owner-terminal profile")?;
        if enrollment.issuer.scheme() != "https" || !plain_endpoint(&enrollment.issuer) {
            return Err("Meter owner-terminal profile must pin a plain HTTPS issuer".into());
        }
        let (owner, _) = destination
            .split_once('@')
            .ok_or("expected exact OAuth USER@RELAY")?;
        let role = if self.scope == "mcp" {
            Role::Consumer
        } else {
            Role::Publisher
        };
        let flow = if self.scope == "mcp" {
            Flow::Browser
        } else {
            Flow::Device
        };
        let approval = PilotProfile::new(
            enrollment.issuer.as_str(),
            &enrollment.publisher_client,
            &enrollment.consumer_client,
            enrollment.consumer_callback_port,
        )
        .and_then(|profile| {
            profile.request(
                role,
                flow,
                self.issuer.as_str(),
                same_origin_endpoint(&self.issuer, &self.resource)
                    && same_origin_endpoint(&self.issuer, &self.requested)
                    && self.requested.path() == self.resource.path(),
                self.resource.path(),
                owner,
            )
        })
        .map_err(|error| format!("refusing Meter owner-terminal profile: {error:?}"))?;
        let root = self
            .path
            .parent()
            .and_then(Path::parent)
            .ok_or("missing OAuth state root")?;
        let parent = root.join("owner-terminal-v1");
        let directory = approval.state_directory(root);
        prepare_private_directory(&parent)?;
        prepare_private_directory(&directory)?;
        self.path = directory.join(format!("{}.json", approval.credential_key()));
        self.terminal_profile = Some(approval);
        Ok(self)
    }

    pub(crate) fn tls(&self) -> Arc<ClientConfig> {
        self.tls.clone()
    }

    pub(crate) fn verify_tunnel_peer(
        &self,
        certificates: Option<&[rustls::pki_types::CertificateDer<'_>]>,
        browser: Option<Browser>,
    ) -> Result<()> {
        self.trust.verify(
            &self.resource,
            certificates,
            browser.is_some_and(Browser::is_terminal),
            "publisher tunnel",
        )
    }

    pub(crate) fn relay_authority(&self) -> &str {
        &self.resource[Position::BeforeHost..Position::AfterPort]
    }

    pub(crate) fn tunnel_url(&self) -> Url {
        let mut url = self.resource.clone();
        url.set_scheme("wss")
            .expect("HTTPS and WSS are special URL schemes");
        url
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: Option<(&str, String)>,
    ) -> Result<T> {
        let tunnel_connect =
            oauth_tunnel_connect_for_url(&self.requested, &url, self.tunnel_connect.as_ref());
        decode_json(
            request(
                &self.tls,
                &self.trust,
                false,
                "OAuth endpoint",
                method,
                &url,
                tunnel_connect,
                body,
            )
            .await?,
        )
    }

    async fn metadata(&self) -> Result<Metadata> {
        let issuer = &self.issuer;
        let discovery = issuer.join(&format!(
            "/.well-known/oauth-authorization-server{}",
            issuer.path().trim_end_matches('/')
        ))?;
        let document: Metadata = self.json(Method::GET, discovery, None).await?;
        if document.issuer != *issuer
            || [&document.authorization_endpoint, &document.token_endpoint]
                .into_iter()
                .chain(document.registration_endpoint.iter())
                .chain(document.device_authorization_endpoint.iter())
                .any(|url| !same_origin_endpoint(issuer, url))
        {
            return Err("OAuth metadata must come from the selected host and advertise same-origin HTTPS endpoints".into());
        }
        Ok(document)
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    fn android_capabilities(&self, metadata: &Metadata) -> AndroidLoginCapabilities {
        AndroidLoginCapabilities::from_discovery(
            metadata,
            self.scope,
            self.name
                .as_ref()
                .is_some_and(|name| name.status == "registered"),
        )
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn with_android_login_capabilities(
        mut self,
        capabilities: Arc<Mutex<Option<AndroidLoginCapabilities>>>,
    ) -> Self {
        self.android_capabilities = Some(capabilities);
        self
    }

    async fn authorize(&self, browser: Browser) -> Result<Saved> {
        let name = self.requested.path().trim_start_matches("/tunnel/");
        if let Some(status) = &self.name
            && status.status == "invalid"
        {
            let reason = status
                .reason
                .as_deref()
                .unwrap_or("the server rejected this connection name");
            return Err(format!("connection name {name:?} is invalid: {reason}. Choose another name and run ssmcp again").into());
        }
        if self.issuer.origin() != self.requested.origin() {
            return Err(format!(
                "{} does not provide publishing authorization on this host. Its discovery points to {}. Ask the server operator to configure publishing OAuth on the original host",
                self.requested.origin().ascii_serialization(),
                self.issuer.origin().ascii_serialization(),
            ).into());
        }
        if browser.is_terminal()
            && self
                .name
                .as_ref()
                .is_some_and(|status| status.status == "available")
        {
            eprintln!(
                "{} {name:?} {}",
                crate::client::setup::tr("Connection name", "连接名"),
                crate::client::setup::tr(
                    "is not registered. Register it in your browser or run ssmcp again with a different name.",
                    "尚未注册，请在浏览器注册，或重新运行并选择其他名称。"
                )
            );
        }
        if self.terminal_profile.is_some()
            && !matches!(
                (self.scope, browser),
                ("publish", Browser::DeviceCode) | ("mcp", Browser::Local)
            )
        {
            return Err("Meter owner-terminal publishing requires explicit device code; access requires explicit browser consent".into());
        }
        let metadata = self.metadata().await?;
        #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
        {
            let capabilities = self.android_capabilities(&metadata);
            if let Some(sender) = &self.android_capabilities {
                use crate::sync::MutexExt;
                *sender.lock_unpoisoned() = Some(capabilities);
            }
            if let Browser::AndroidMenuChoice(mode) = browser
                && !capabilities.supports(mode)
            {
                return Err(
                    "selected sign-in method is not available for this relay account".into(),
                );
            }
        }
        if browser.is_mobile() && metadata.ssmcp_mobile_device_approval != Some(true) {
            return Err("this server does not support mobile confirmation yet; update Meter or use --device-code".into());
        }
        if !browser.is_browser() {
            if let Some(endpoint) = metadata.device_authorization_endpoint.clone() {
                return Box::pin(device::authorize(self, metadata, endpoint, browser)).await;
            }
            if browser.requires_device() {
                return Err("this server does not support device-code login yet; update Meter or use --browser".into());
            }
        }
        let show_url = browser.is_terminal();
        let listener = if let Some(approved) = &self.terminal_profile {
            let listener = approved.bind_browser().map_err(|error| {
                format!("Meter owner-terminal callback port is unavailable: {error}")
            })?;
            listener.set_nonblocking(true)?;
            TcpListener::from_std(listener)?
        } else {
            TcpListener::bind(("127.0.0.1", 0)).await?
        };
        let redirect = format!("http://{}/callback", listener.local_addr()?);
        if let Some(approved) = &self.terminal_profile
            && approved.browser_redirect().as_deref() != Some(redirect.as_str())
        {
            return Err(
                "Meter owner-terminal callback does not match the registered address".into(),
            );
        }
        let registration: Registration = if let Some(approved) = &self.terminal_profile {
            // Meter registration IDs include issuance-derived expiry. Reissuing
            // the same metadata is not enrollment of this exact client.
            Registration {
                client_id: approved.enrolled_client().into(),
            }
        } else {
            let registration_endpoint = metadata.registration_endpoint.ok_or_else(|| {
            format!(
                "{} does not advertise OAuth client registration for SSMCP publishing. Use your SSMCP relay address",
                self.issuer.origin().ascii_serialization(),
            )
        })?;
            self.json(Method::POST, registration_endpoint,
            Some(("application/json", serde_json::json!({
                "client_name": if self.scope == "mcp" {"SSMCP Route"} else {"SSMCP Publisher"},"redirect_uris":[redirect],
                "token_endpoint_auth_method":"none",
                "grant_types":["authorization_code","refresh_token"],"response_types":["code"]
            }).to_string()))).await?
        };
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
            ("resource", self.resource.as_str()),
            ("scope", self.scope),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        if let Some(approved) = &self.terminal_profile {
            let [_, marker] = approved
                .request_parameters(&registration.client_id)
                .map_err(|_| "Meter browser client does not match its explicitly enrolled role")?;
            authorization
                .query_pairs_mut()
                .append_pair(marker.0, marker.1);
        }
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
            crate::client::desktop::event(|| {
                serde_json::json!({
                    "type": "browser_authorization",
                    "url": authorization,
                    "expires_in": 300,
                })
            });
            if self.terminal_profile.is_some() {
                eprintln!("Review owner-terminal access in your browser:\n{authorization}");
            } else {
                eprintln!(
                    "{}\n{authorization}",
                    crate::client::setup::tr(
                        "Authorize this publisher in your browser:",
                        "请在浏览器中授权此发布端："
                    )
                );
            }
        }
        let callback: Result<Callback> = async {
            let prompt = self.present("", &authorization, 300)?;
            if prompt.is_none()
                && std::env::var_os("SSMCP_TEST_NO_BROWSER").as_deref()
                    != Some(std::ffi::OsStr::new("1"))
            {
                let browser = open_browser(&authorization);
                if !show_url {
                    let mut opener = browser?;
                    if !timeout(Duration::from_secs(10), opener.wait())
                        .await??
                        .success()
                    {
                        return Err("could not open the authorization page in the browser".into());
                    }
                }
            }
            timeout(Duration::from_secs(300), receive)
                .await
                .map_err(|_| "browser authorization timed out")?
                .map_err(Into::into)
        }
        .await;
        let _ = stop.send(());
        let mut server = server;
        if timeout(Duration::from_secs(1), &mut server).await.is_err() {
            server.abort();
        }
        let callback: Callback = callback?;
        validate_callback_issuer(
            &self.issuer,
            metadata
                .authorization_response_iss_parameter_supported
                .unwrap_or(false),
            callback.iss.as_deref(),
        )?;
        if let Some(error) = callback.error {
            return Err(match error.as_str() {
                "account_handle_required" => "Choose a handle in the account settings, then run ssmcp with that handle.",
                "account_handle_mismatch" => "Use your account handle before @ in the ssmcp command.",
                "connection_name_taken" => "This connection name belongs to another account. Run ssmcp again with a different name.",
                "invalid_connection_name" => "Choose a valid, unreserved connection name and run ssmcp again.",
                "connection_name_limit" => {
                    "This account has reached its limit of connection names."
                }
                "server_error" => "The server could not register this connection name.",
                _ => "OAuth authorization was declined.",
            }
            .into());
        }
        let code = callback.code.ok_or("OAuth authorization was declined")?;
        self.exchange(
            metadata.token_endpoint,
            registration.client_id,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &redirect),
                ("code_verifier", &verifier),
                ("resource", self.resource.as_str()),
            ],
        )
        .await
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
        saved(client_id, token)
    }

    pub(crate) async fn ensure_authorized(&self, browser: Browser) -> Result<()> {
        self.header(Some(browser)).await?;
        Ok(())
    }

    /// The relay, not an account name in the config or an unverified token
    /// claim, binds an opaque grant to a stable local consumer profile.
    async fn bind_consumer_identity(&self, saved: &mut Saved) -> Result<()> {
        let Some(profile) = &self.consumer_profile else {
            return Ok(());
        };
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", saved.access_token))?;
        authorization.set_sensitive(true);
        let response = timeout(Duration::from_secs(12), async {
            let stream =
                tunnel::connect_tls(&self.tls, &self.resource, self.tunnel_connect.as_ref())
                    .await?;
            self.verify_tunnel_peer(stream.get_ref().1.peer_certificates(), None)?;
            let request = Request::head(self.resource.path())
                .header(header::HOST, self.relay_authority())
                .header(header::AUTHORIZATION, authorization)
                .header(header::CONNECTION, "close")
                .body(Body::empty())?;
            exchange_request(stream, request).await
        })
        .await??;
        let mut identities = response
            .headers()
            .get_all(tunnel::ACCOUNT_IDENTITY_HEADER)
            .iter();
        let identity = identities.next().and_then(|value| value.to_str().ok());
        let Some(identity) = identity
            .filter(|value| accounts::valid_fingerprint(value))
            .filter(|_| identities.next().is_none())
            .filter(|_| response.status() == StatusCode::NO_CONTENT)
        else {
            return Err("relay cannot verify this consumer identity (named profiles require a compatible relay and valid MCP grant)".into());
        };
        if let Some(previous) = accounts::read(&self.path)? {
            self.check_consumer_record(&previous)?;
            if previous.consumer_identity.as_deref() != Some(identity) {
                return Err("another authenticated account owns this consumer profile; choose a different profile".into());
            }
        }
        saved.consumer_profile = Some(profile.clone());
        saved.consumer_identity = Some(identity.to_owned());
        Ok(())
    }

    fn check_consumer_record(&self, saved: &Saved) -> Result<()> {
        if let Some(profile) = &self.consumer_profile
            && (saved.consumer_profile.as_ref() != Some(profile)
                || !saved
                    .consumer_identity
                    .as_deref()
                    .is_some_and(accounts::valid_fingerprint)
                || !accounts::matches_session(self, saved))
        {
            return Err("saved consumer profile identity or relay does not match; authorize a separate profile".into());
        }
        Ok(())
    }

    pub(crate) fn consumer_origin(&self) -> String {
        self.resource.origin().ascii_serialization()
    }

    pub(crate) fn consumer_pin(&self) -> Result<Option<HeaderValue>> {
        if self.consumer_profile.is_none() {
            return Ok(None);
        }
        let saved = self
            .load(None)?
            .ok_or("consumer profile is not authorized")?;
        Ok(saved
            .consumer_identity
            .as_deref()
            .map(HeaderValue::from_str)
            .transpose()?)
    }

    async fn credentials(&self, browser: Option<Browser>) -> Result<Saved> {
        if let Some(saved) = self.load(browser)?
            && saved.expires > now()? + 30
            && saved
                .account
                .as_ref()
                .is_some_and(|account| account.requests.contains(&self.requested))
        {
            self.bind(&saved)?;
            return Ok(saved);
        }
        let lock_budget = if browser.is_some() { 660 } else { 15 };
        let _lock = accounts::lock(&self.path, Duration::from_secs(lock_budget)).await?;
        if let Some(mut previous) = self.load(browser)? {
            if previous.expires > now()? + 30 {
                self.save(&mut previous, false)?;
                return Ok(previous);
            }
            let endpoint = self
                .metadata()
                .await
                .map_err(|error| format!("could not discover the OAuth token endpoint: {error}"))?
                .token_endpoint;
            let refreshed = self
                .exchange(
                    endpoint,
                    previous.client_id,
                    &[
                        ("grant_type", "refresh_token"),
                        ("refresh_token", &previous.refresh_token),
                        ("resource", self.resource.as_str()),
                    ],
                )
                .await;
            match refreshed {
                Ok(mut saved) => {
                    self.bind_consumer_identity(&mut saved).await?;
                    self.save_consumer_checked(&mut saved, false).await?;
                    return Ok(saved);
                }
                Err(error) if error.is::<CredentialsRejected>() => (),
                Err(error) => {
                    return Err(format!(
                        "could not refresh {} authorization: {error}",
                        if self.scope == "mcp" {
                            "consumer"
                        } else {
                            "publishing"
                        }
                    )
                    .into());
                }
            }
        }
        let browser = browser.ok_or(if self.scope == "mcp" {
            "consumer authorization required; run ssmcp route login with this address or alias"
        } else {
            "publishing authorization required; run ssmcp login with this address or alias"
        })?;
        let mut saved = self.authorize(browser).await?;
        self.bind_consumer_identity(&mut saved).await?;
        self.save_consumer_checked(&mut saved, true).await?;
        Ok(saved)
    }

    pub(crate) async fn header(&self, browser: Option<Browser>) -> Result<HeaderValue> {
        let token = if let Some(path) = &self.lan_token_file {
            let username = self
                .requested
                .path()
                .strip_prefix("/tunnel/")
                .filter(|u| !u.is_empty())
                .ok_or("LAN token authentication requires user@server")?;
            tunnel::read_lan_token(path, username)?
        } else {
            let mut saved = self.credentials(browser).await?;
            // Revalidate the fingerprint on every named-profile operation: a
            // downgraded relay must not silently ignore the authenticated pin.
            self.bind_consumer_identity(&mut saved).await?;
            self.check_active()?;
            saved.access_token
        };
        let mut header = HeaderValue::from_str(&format!("Bearer {token}"))?;
        header.set_sensitive(true);
        Ok(header)
    }

    fn load(&self, browser: Option<Browser>) -> Result<Option<Saved>> {
        let record = accounts::read(&self.path)?;
        if let (Some(profile), Some(saved)) = (&self.terminal_profile, &record)
            && !profile.client_matches(&saved.client_id)
        {
            return Err(
                "cached OAuth grant does not match the enrolled Meter terminal client".into(),
            );
        }
        if let Some(saved) = &record {
            self.check_consumer_record(saved)?;
        }
        self.check_generation(record.as_ref())?;
        if browser.is_none() && record.as_ref().is_some_and(|saved| !saved.active()) {
            return Err(accounts::LoggedOut.into());
        }
        Ok(record.filter(Saved::active))
    }

    fn bind(&self, saved: &Saved) -> Result<()> {
        let generation = &saved
            .account
            .as_ref()
            .ok_or("missing saved login metadata")?
            .generation;
        let mut bound = self
            .generation
            .lock()
            .map_err(|_| "saved login state lock failed")?;
        match bound.as_ref() {
            Some(previous) if previous != generation => Err(accounts::LoggedOut.into()),
            Some(_) => Ok(()),
            None => {
                *bound = Some(generation.clone());
                Ok(())
            }
        }
    }

    fn check_generation(&self, saved: Option<&Saved>) -> Result<()> {
        let bound = self
            .generation
            .lock()
            .map_err(|_| "saved login state lock failed")?;
        if let Some(generation) = bound.as_ref()
            && !saved.is_some_and(|saved| {
                saved.active()
                    && saved
                        .account
                        .as_ref()
                        .is_some_and(|account| &account.generation == generation)
            })
        {
            return Err(accounts::LoggedOut.into());
        }
        Ok(())
    }

    pub(crate) fn check_active(&self) -> Result<()> {
        if self.lan_token_file.is_some() {
            return Ok(());
        }
        // Readers never take the refresh lock. Atomic replacement ensures they
        // see a complete record while a network refresh or logout is in flight.
        self.check_generation(accounts::read(&self.path)?.as_ref())
    }

    async fn save_consumer_checked(&self, saved: &mut Saved, authorized: bool) -> Result<()> {
        // The existing per-slot lock serializes refresh/logout. A second lock
        // serializes creation across local slots so two concurrent logins cannot
        // silently save the same authenticated account under different profiles.
        if self.consumer_profile.is_some() {
            let directory = self
                .path
                .parent()
                .ok_or("missing consumer profile directory")?;
            let identity_lock = directory.join(format!(
                "registry-{}.identity",
                accounts::consumer_key(&self.resource, &self.issuer, "registry")
            ));
            let _guard = accounts::lock(&identity_lock, Duration::from_secs(15)).await?;
            accounts::reject_duplicate_consumer(self, saved)?;
            self.save(saved, authorized)
        } else {
            self.save(saved, authorized)
        }
    }

    fn save(&self, saved: &mut Saved, authorized: bool) -> Result<()> {
        accounts::annotate(self, saved, authorized)?;
        self.check_generation(Some(saved))?;
        accounts::write(&self.path, saved)?;
        self.bind(saved)
    }
}

fn valid_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())
}

/// Enforce RFC 9207 `iss` parameter validation using simple string comparison.
fn validate_callback_issuer(expected: &Url, required: bool, actual: Option<&str>) -> Result<()> {
    match actual {
        Some(value) if value == expected.as_str() => Ok(()),
        Some(_) => Err("OAuth authorization response issuer does not match expected server".into()),
        None if required => {
            Err("OAuth authorization response is missing required issuer parameter".into())
        }
        None => Ok(()),
    }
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

fn open_browser(url: &Url) -> io::Result<tokio::process::Child> {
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
        let mut command = tokio::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        tokio::process::Command::new("xdg-open")
    };
    command
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[cfg(test)]
mod tests {
    #[test]
    fn oauth_tunnel_connect_only_applies_to_requested_origin() {
        let requested =
            super::Url::parse("https://ssmcp.lmm.best:443/tunnel/lightjunction").unwrap();
        let same_origin =
            super::Url::parse("https://ssmcp.lmm.best/.well-known/oauth-authorization-server")
                .unwrap();
        let other_origin =
            super::Url::parse("https://auth.example.com/.well-known/oauth-authorization-server")
                .unwrap();
        let conn = crate::config::TunnelConnect {
            address: "216.126.239.69:443".parse().unwrap(),
            interface: Some("wlan1".into()),
        };

        assert!(
            super::oauth_tunnel_connect_for_url(&requested, &same_origin, Some(&conn))
                == Some(&conn)
        );
        assert!(
            super::oauth_tunnel_connect_for_url(&requested, &other_origin, Some(&conn)).is_none()
        );
        assert!(super::oauth_tunnel_connect_for_url(&requested, &same_origin, None).is_none());
    }

    use super::exchange_request;
    use axum::{body::Body, http::Request};
    use std::{
        io,
        pin::Pin,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Poll, Waker},
        time::Duration,
    };
    use tokio::{
        io::{AsyncRead, AsyncWrite, ReadBuf},
        time::timeout,
    };

    struct FailingShutdown {
        remaining: &'static [u8],
        shutdown: Arc<AtomicBool>,
        request_written: bool,
        reader: Option<Waker>,
    }

    impl AsyncRead for FailingShutdown {
        fn poll_read(
            self: Pin<&mut Self>,
            context: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let stream = self.get_mut();
            if !stream.request_written {
                stream.reader = Some(context.waker().clone());
                return Poll::Pending;
            }
            let count = buffer.remaining().min(stream.remaining.len());
            buffer.put_slice(&stream.remaining[..count]);
            stream.remaining = &stream.remaining[count..];
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for FailingShutdown {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            let stream = self.get_mut();
            if !buffer.is_empty() {
                stream.request_written = true;
                if let Some(reader) = stream.reader.take() {
                    reader.wake();
                }
            }
            Poll::Ready(Ok(buffer.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.shutdown.store(true, Ordering::SeqCst);
            Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()))
        }
    }

    fn request() -> Request<Body> {
        Request::builder()
            .uri("/")
            .header("host", "localhost")
            .header("connection", "close")
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn complete_response_survives_connection_shutdown_error() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let stream = FailingShutdown {
            remaining: b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            shutdown: shutdown.clone(),
            request_written: false,
            reader: None,
        };
        let response = timeout(Duration::from_secs(1), exchange_request(stream, request()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.body().as_ref(), b"{}");
        assert!(shutdown.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn truncated_response_is_rejected() {
        let stream = FailingShutdown {
            remaining: b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{}",
            shutdown: Arc::new(AtomicBool::new(false)),
            request_written: false,
            reader: None,
        };
        let error = timeout(Duration::from_secs(1), exchange_request(stream, request()))
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            error.is::<axum::Error>(),
            "expected a body error: {error:?}"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn android_login_method_discovery_is_role_and_binding_scoped() {
    let metadata: Metadata = serde_json::from_value(serde_json::json!({
        "issuer":"https://relay.example",
        "authorization_endpoint":"https://relay.example/oauth/authorize",
        "token_endpoint":"https://relay.example/oauth/token",
        "registration_endpoint":"https://relay.example/oauth/register",
        "device_authorization_endpoint":"https://relay.example/oauth/device/code",
        "ssmcp_mobile_device_approval":true,
        "grant_types_supported":["authorization_code","urn:ietf:params:oauth:grant-type:device_code"]
    })).unwrap();
    let publisher = AndroidLoginCapabilities::from_discovery(&metadata, "publish", true);
    assert!(publisher.device_code && publisher.mobile && publisher.oauth);
    assert!(!AndroidLoginCapabilities::from_discovery(&metadata, "mcp", true).mobile);
    assert!(!AndroidLoginCapabilities::from_discovery(&metadata, "publish", false).mobile);
    let mut legacy = metadata;
    legacy.device_authorization_endpoint = None;
    assert!(!AndroidLoginCapabilities::from_discovery(&legacy, "publish", true).device_code);
    assert!(!AndroidLoginCapabilities::from_discovery(&legacy, "publish", true).mobile);
    assert!(AndroidLoginCapabilities::from_discovery(&legacy, "publish", true).oauth);
    legacy.grant_types_supported = Some(vec![]);
    assert!(!AndroidLoginCapabilities::from_discovery(&legacy, "publish", true).oauth);
    assert!(!Browser::AndroidMenuChoice(AndroidLoginMode::Mobile).is_terminal());
    assert!(Browser::AndroidMenuChoice(AndroidLoginMode::Mobile).is_mobile());
    assert!(Browser::AndroidMenuChoice(AndroidLoginMode::Oauth).is_browser());
}

#[cfg(test)]
#[test]
fn callback_issuer_validation_follows_rfc9207() {
    let issuer = Url::parse("https://relay.example/oauth").unwrap();
    assert!(validate_callback_issuer(&issuer, false, None).is_ok());
    assert!(validate_callback_issuer(&issuer, true, None).is_err());
    assert!(validate_callback_issuer(&issuer, true, Some("https://relay.example/oauth")).is_ok());
    assert!(validate_callback_issuer(&issuer, false, Some("https://evil.example/oauth")).is_err());
    assert!(validate_callback_issuer(&issuer, true, Some("https://relay.example/oauth/")).is_err());
}
