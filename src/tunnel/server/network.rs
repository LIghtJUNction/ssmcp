//! Root-shell control plane and native stream routing over the existing TLS listener.
use super::{
    Publisher, Relay, Scope,
    hosts::{output, tool_error},
    send_to_publisher,
};
use crate::sync::MutexExt;
use crate::{
    Result,
    network::{
        self, Grant, Policy,
        io::{Metered, Usage},
    },
};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::timeout;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{handshake::server::create_response_with_body, protocol::Role},
};

#[derive(Default)]
pub(super) struct Networks {
    leases: Mutex<HashMap<String, Arc<Lease>>>,
}
struct Lease {
    owner: String,
    bearer: HeaderValue,
    audience: String,
    client: String,
    session: String,
    via: String,
    source: String,
    exit: Arc<Publisher>,
    ingress: Arc<Publisher>,
    exit_session: HeaderValue,
    ingress_session: HeaderValue,
    grant: Grant,
    usage: Arc<Usage>,
    finalized: std::sync::atomic::AtomicBool,
}
struct PendingLease {
    lease: Arc<Lease>,
    retain: bool,
}
impl Drop for PendingLease {
    fn drop(&mut self) {
        if !self.retain {
            self.lease.usage.cancel.cancel();
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Input {
    host: Option<String>,
    via: Option<String>,
    id: Option<String>,
    session: Option<String>,
    target: Option<String>,
    port: Option<u16>,
    listen: Option<String>,
    listen_port: Option<u16>,
    url: Option<String>,
    output: Option<String>,
    hosts: Option<Vec<String>>,
    ports: Option<Vec<u16>>,
    ttl: Option<u64>,
    max_bytes: Option<u64>,
    connections: Option<usize>,
    idle: Option<u64>,
    mode: Option<String>,
    command: Option<Vec<String>>,
    cwd: Option<String>,
    proxy_aware: bool,
    overwrite: bool,
}
pub(super) fn command(command: &str) -> Option<std::borrow::Cow<'_, str>> {
    let trimmed = command.trim();
    let (verb, tail) = trimmed
        .split_once(char::is_whitespace)
        .unwrap_or((trimmed, ""));
    if verb == "net" {
        return Some(std::borrow::Cow::Borrowed(tail.trim()));
    }
    if verb == "ssh"
        && let Ok(crate::shell_program::SshAction::Net(net_cmd)) =
            crate::shell_program::parse_ssh(tail)
    {
        return Some(std::borrow::Cow::Owned(net_cmd));
    }
    None
}
fn parse(input: &str) -> Result<(String, Input)> {
    if input.len() > network::CONTROL_LIMIT {
        return Err("network control input exceeds 64 KiB".into());
    }
    let (verb, tail) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    if tail.trim_start().starts_with('{') {
        return Ok((verb.to_owned(), serde_json::from_str(tail)?));
    }
    let mut value = json!({});
    let words = words(tail)?;
    let mut i = 0;
    while i < words.len() {
        let flag = &words[i];
        if flag == "--" {
            value["command"] = json!(&words[i + 1..]);
            break;
        }
        if flag == "--proxy-aware" || flag == "--overwrite" {
            value[if flag == "--proxy-aware" {
                "proxy_aware"
            } else {
                "overwrite"
            }] = json!(true);
            i += 1;
            continue;
        }
        if !flag.starts_with("--")
            && i == 0
            && matches!(verb, "close" | "revoke" | "status" | "info")
        {
            value[if verb == "info" { "via" } else { "id" }] = json!(flag);
            i += 1;
            continue;
        }
        let name = flag
            .strip_prefix("--")
            .ok_or("use net VERB JSON or --named options")?
            .replace('-', "_");
        i += 1;
        let arg = words.get(i).ok_or("missing network option value")?;
        value[&name] = match name.as_str() {
            "ttl" | "max_bytes" | "connections" | "idle" | "port" | "listen_port" => {
                json!(arg.parse::<u64>()?)
            }
            "hosts" => json!(arg.split(',').collect::<Vec<_>>()),
            "ports" => json!(
                arg.split(',')
                    .map(str::parse::<u16>)
                    .collect::<std::result::Result<Vec<_>, _>>()?
            ),
            _ => json!(arg),
        };
        i += 1;
    }
    Ok((verb.to_owned(), serde_json::from_value(value)?))
}
fn words(text: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escape = false;
    let mut active = false;
    for c in text.chars() {
        if escape {
            word.push(c);
            escape = false;
            active = true;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
            active = true;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            active = true;
        } else if c.is_whitespace() {
            if active {
                words.push(std::mem::take(&mut word));
                active = false;
            }
        } else {
            word.push(c);
            active = true;
        }
    }
    if quote.is_some() || escape {
        return Err("unterminated network command quote".into());
    }
    if active {
        words.push(word);
    }
    Ok(words)
}
fn target(input: &Input) -> Result<(String, u16)> {
    let target = input
        .target
        .as_deref()
        .ok_or("provide target hostname or hostname:port")?;
    if let Ok(address) = target.parse::<std::net::SocketAddr>() {
        return Ok((address.ip().to_string(), address.port()));
    }
    if let Some((host, port)) = target.rsplit_once(':')
        && !host.contains(':')
    {
        return Ok((network::normalize_host(host)?, port.parse()?));
    }
    Ok((network::normalize_host(target)?, input.port.unwrap_or(443)))
}
fn listen_port(input: &Input) -> Result<u16> {
    match (&input.listen, input.listen_port) {
        (Some(_), Some(_)) => Err("provide either listen or listen_port, not both".into()),
        (None, Some(port)) => Ok(port),
        (None, None) => Ok(0),
        (Some(listen), None) => {
            if let Ok(port) = listen.parse::<u16>() {
                return Ok(port);
            }
            let addr: std::net::SocketAddr = listen
                .parse()
                .map_err(|_| "listen must be 127.0.0.1:PORT or a port number")?;
            if addr.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) {
                return Err("port mapping listen address must be 127.0.0.1:PORT".into());
            }
            Ok(addr.port())
        }
    }
}
async fn control(peer: &Publisher, op: &str, body: Option<Value>) -> Result<Value> {
    let request = if let Some(body) = body {
        let encoded = body.to_string();
        if encoded.len() > network::CONTROL_LIMIT {
            return Err("network control payload exceeds 64 KiB".into());
        }
        Request::post(format!("{}{op}", network::INTERNAL))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(encoded))?
    } else {
        Request::get(format!("{}{op}", network::INTERNAL)).body(Body::empty())?
    };
    let response = timeout(
        Duration::from_secs(if op == "/run" || op == "/fetch" {
            3605
        } else {
            20
        }),
        send_to_publisher(peer, request),
    )
    .await?
    .map_err(|_| "network device unavailable")?;
    let status = response.status();
    let bytes = timeout(
        Duration::from_secs(20),
        to_bytes(response.into_body(), 1024 * 1024),
    )
    .await??;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "device does not support Network Fabric; upgrade its publisher")?;
    if !status.is_success() {
        return Err(value["error"]
            .as_str()
            .unwrap_or("network device rejected the operation")
            .to_owned()
            .into());
    }
    Ok(value)
}
impl Relay {
    async fn network_access(&self, lease: &Lease) -> Result<()> {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, lease.bearer.clone());
        if self
            .credentials
            .bearer(&headers, Scope::Mcp, &lease.audience)
            .is_none_or(|i| i.key() != lease.owner)
        {
            return Err("network authorization expired".into());
        }
        if !lease.usage.live()
            || !lease.exit.connected()
            || !lease.ingress.connected()
            || lease.exit.tunnel().as_ref() != Some(&lease.exit_session)
            || lease.ingress.tunnel().as_ref() != Some(&lease.ingress_session)
        {
            return Err("network device disconnected or lease ended; open a new channel".into());
        }
        if let Some(meter) = &self.meter {
            meter
                .authenticate(&lease.bearer)
                .await
                .map_err(|_| "network authorization unavailable or revoked")?;
            for device in [&lease.via, &lease.source] {
                self.network_access_check(
                    &lease.owner,
                    &lease.bearer,
                    &lease.client,
                    device,
                    "exec",
                )
                .await
                .map_err(|_| "network ACL denied or unavailable")?;
            }
        }
        Ok(())
    }
    async fn network_finish(&self, lease: &Lease) {
        lease.usage.cancel.cancel();
        if lease
            .finalized
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let body = json!({"id":lease.grant.id});
        let _ = tokio::join!(
            control(&lease.ingress, "/close", Some(body.clone())),
            control(&lease.exit, "/close", Some(body))
        );
        eprintln!(
            "{}",
            json!({"event":"network.lease.closed","id":lease.grant.id,"source":lease.source,"via":lease.via,"usage":lease.usage.snapshot()})
        );
    }
    async fn network_lease(
        self: &Arc<Self>,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        client: &str,
        input: &Input,
    ) -> Result<(String, Arc<Lease>)> {
        if input
            .session
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err(
                "session labels must contain 1-128 characters without control characters".into(),
            );
        }
        let via = input.via.as_deref().ok_or("provide --via EXIT")?;
        let source = input.host.as_deref().unwrap_or(via);
        for device in [via, source] {
            if device != "default" && !crate::config::valid_publisher(device) {
                return Err("invalid network device".into());
            }
            if self.meter.is_some() {
                self.network_access_check(key, bearer, client, device, "exec")
                    .await
                    .map_err(|_| "network resource access denied")?;
            }
        }
        let exit = self
            .wait_for_named_publisher(key, via)
            .await
            .ok_or("exit device unavailable")?;
        let ingress = self
            .wait_for_named_publisher(key, source)
            .await
            .ok_or("source device unavailable")?;
        let info = control(&exit, "/info", None).await?;
        if info["protocol"] != network::PROTOCOL {
            return Err("incompatible network protocol".into());
        }
        let policy = Policy::parse(info["policy"].clone())?;
        if !policy.enabled {
            return Err("network sharing is disabled on the exit device".into());
        }
        let grant = policy.bounds(&Grant {
            id: network::random_id()?,
            source: source.to_owned(),
            hosts: input.hosts.clone().unwrap_or(policy.hosts.clone()),
            ports: input.ports.clone().unwrap_or(policy.ports.clone()),
            ttl_secs: input.ttl.unwrap_or(policy.ttl_secs),
            idle_secs: input.idle.unwrap_or(policy.idle_secs),
            max_bytes: input.max_bytes.unwrap_or(policy.max_bytes),
            max_connections: input.connections.unwrap_or(policy.max_connections),
        })?;
        if !policy.devices.iter().any(|d| d == "*" || d == source) {
            return Err("source device is outside the exit authorization".into());
        }
        let lease = Arc::new(Lease {
            owner: key.to_owned(),
            bearer: bearer.clone(),
            audience: audience.to_owned(),
            client: client.to_owned(),
            session: input.session.clone().unwrap_or_default(),
            via: via.to_owned(),
            source: source.to_owned(),
            exit_session: exit.tunnel().ok_or("exit disconnected")?,
            ingress_session: ingress.tunnel().ok_or("source disconnected")?,
            exit,
            ingress,
            usage: Usage::new(&grant),
            grant,
            finalized: std::sync::atomic::AtomicBool::new(false),
        });
        self.network_access(&lease).await?;
        let token = network::random_id()?;
        {
            let mut leases = self.networks.leases.lock_unpoisoned();
            leases.retain(|_, l| l.usage.expires > tokio::time::Instant::now());
            if leases.len() >= 4096 || leases.values().filter(|l| l.owner == key).count() >= 64 {
                return Err("network lease limit reached".into());
            }
            leases.insert(token.clone(), lease.clone());
        }
        let weak = Arc::downgrade(self);
        let watched = lease.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {_=watched.usage.ended()=>break,_=tokio::time::sleep(Duration::from_secs(5))=>{}}
                let Some(relay) = weak.upgrade() else {
                    return;
                };
                if relay.network_access(&watched).await.is_err() {
                    watched.usage.cancel.cancel();
                    break;
                }
            }
            if let Some(relay) = weak.upgrade() {
                relay.network_finish(&watched).await;
            }
        });
        eprintln!(
            "{}",
            json!({"event":"network.lease.opened","id":lease.grant.id,"source":source,"via":via,
            "session":lease.session,"hosts":lease.grant.hosts,"ports":lease.grant.ports,"ttl":lease.grant.ttl_secs,"max_bytes":lease.grant.max_bytes})
        );
        Ok((token, lease))
    }
    pub(super) async fn network_command(
        self: &Arc<Self>,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        client: &str,
        command: &str,
    ) -> Value {
        let result = self
            .network_control(key, bearer, audience, client, command)
            .await;
        eprintln!(
            "{}",
            json!({"event":"network.operation","owner":key,"client":client,
            "operation":command.split_whitespace().next().unwrap_or("help"),"ok":result.is_ok(),
            "unix_ms":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()})
        );
        match result {
            Ok(v) => output(v),
            Err(e) => {
                let message = e.to_string();
                let mut value = tool_error(&message);
                value["structuredContent"] = json!({"ok":false,"code":"network_operation_failed","message":message,
                    "automatic_fallback":false,"automatic_replay":false});
                value
            }
        }
    }
    async fn network_control(
        self: &Arc<Self>,
        key: &str,
        bearer: &HeaderValue,
        audience: &str,
        client: &str,
        command: &str,
    ) -> Result<Value> {
        let (verb, mut input) = parse(command)?;
        if matches!(verb.as_str(), "help" | "-h" | "--help" | "") {
            return Ok(
                json!({"protocol":network::PROTOCOL,"commands":["list","info","test","dns","open","forward","map","run","fetch","status","close","revoke"],
                "syntax":"net VERB JSON | net VERB --host SOURCE --via EXIT [--listen 127.0.0.1:LOCAL_PORT] [--target HOST:PORT] [-- COMMAND...]",
                "examples":["net list","net open {\"host\":\"light\",\"via\":\"arch-dmit\",\"hosts\":[\"example.com\"],\"ports\":[443],\"ttl\":300}",
                    "net forward --host light --via arch-dmit --listen 127.0.0.1:18080 --target 127.0.0.1:8080 --ttl 600",
                    "net run --host light --via arch-dmit -- git pull","net fetch --via arch-dmit --url https://example.com/ --output /transfers/example.html"],
                "defaults":{"sharing":false,"listen":"127.0.0.1","mode":"socks5","fallback":false,"replay":false},
                "run":"Proxy-aware child-process environment; no OS network isolation. curl and HTTPS Git are supported; other applications require proxy_aware=true."}),
            );
        }
        if verb == "list" || verb == "info" {
            let devices: Vec<_> = self
                .connected_devices(key)
                .filter(|(name, _)| input.via.as_ref().is_none_or(|v| v == name))
                .collect();
            let mut results=stream::iter(devices).map(|(name,peer)|async move{
                if self.meter.is_some() && self.network_access_check(key,bearer,client,&name,"read").await.is_err(){return None;}
                let value=match control(&peer,"/info",None).await{
                    Ok(info)=>json!({"device":name,"available":true,"enabled":info["policy"]["enabled"],"info":info}),
                    Err(error)=>json!({"device":name,"available":false,"reason":error.to_string()}),
                };Some(value)
            }).buffer_unordered(8).filter_map(|v|async move{v}).collect::<Vec<_>>().await;
            results.sort_by(|a, b| a["device"].as_str().cmp(&b["device"].as_str()));
            return Ok(json!({"exits":results,"protocol":network::PROTOCOL}));
        }
        if matches!(verb.as_str(), "close" | "revoke" | "status") {
            let leases: Vec<_> = self
                .networks
                .leases
                .lock_unpoisoned()
                .values()
                .filter(|l| {
                    l.owner == key
                        && l.bearer == *bearer
                        && l.client == client
                        && input.id.as_ref().is_none_or(|id| id == &l.grant.id)
                        && input.session.as_ref().is_none_or(|s| s == &l.session)
                        && input.via.as_ref().is_none_or(|s| s == &l.via)
                })
                .cloned()
                .collect();
            if verb != "status"
                && input.id.is_none()
                && input.session.is_none()
                && input.via.is_none()
            {
                return Err("close/revoke requires id, session or via".into());
            }
            let mut values = Vec::new();
            for lease in leases {
                if verb != "status" {
                    self.network_finish(&lease).await;
                }
                let mut value = json!({"id":lease.grant.id,"source":lease.source,"via":lease.via,"session":lease.session,
                    "status":if lease.usage.live(){"active"}else{"closed"},"relay":lease.usage.snapshot(),"accounting":"TCP payload bytes; excludes tunnel framing and TLS to relay"});
                if verb == "status" && lease.usage.live() {
                    let (ingress, exit) = tokio::join!(
                        control(
                            &lease.ingress,
                            "/status",
                            Some(json!({"id":lease.grant.id,"side":"ingress"}))
                        ),
                        control(
                            &lease.exit,
                            "/status",
                            Some(json!({"id":lease.grant.id,"side":"exit"}))
                        )
                    );
                    value["ingress"] = ingress.unwrap_or(json!({"available":false}));
                    value["exit"] = exit.unwrap_or(json!({"available":false}));
                }
                values.push(value);
            }
            return Ok(json!({"leases":values}));
        }
        if !matches!(
            verb.as_str(),
            "open" | "forward" | "map" | "run" | "test" | "dns" | "fetch"
        ) {
            return Err("unknown network command; use net help".into());
        }
        let is_forward = matches!(verb.as_str(), "forward" | "map");
        let is_open_like = verb == "open" || is_forward;
        let requested_mode = if is_forward {
            match input.mode.as_deref() {
                None | Some("tcp") => "tcp".to_owned(),
                Some(_) => return Err("forward/map only supports mode=tcp".into()),
            }
        } else {
            input.mode.as_deref().unwrap_or("socks5").to_owned()
        };
        let bound_port = if is_open_like || verb == "run" {
            listen_port(&input)?
        } else {
            0
        };
        let fixed_target = if (is_open_like || verb == "run") && requested_mode == "tcp" {
            Some(target(&input)?)
        } else {
            None
        };
        if let Some((ref host, port)) = fixed_target {
            if input.hosts.is_none() {
                input.hosts = Some(vec![host.clone()]);
            }
            if input.ports.is_none() {
                input.ports = Some(vec![port]);
            }
        }
        let (token, lease) = self
            .network_lease(key, bearer, audience, client, &input)
            .await?;
        let mut pending = PendingLease {
            lease: lease.clone(),
            retain: false,
        };
        let result=async{
            if is_open_like || verb=="run" {
                let body=json!({"grant":lease.grant,"token":token,"mode":requested_mode,"host":fixed_target.as_ref().map(|t|&t.0),"port":fixed_target.as_ref().map(|t|t.1),"listen_port":bound_port});
                let mut receipt=control(&lease.ingress,"/adapter",Some(body)).await?;
                if !lease.usage.live() {
                    let _=control(&lease.ingress,"/close",Some(json!({"id":lease.grant.id}))).await;
                    return Err("network lease expired while preparing the adapter".into());
                }
                receipt["source"]=json!(lease.source);receipt["via"]=json!(lease.via);receipt["grant"]=json!(lease.grant);
                if is_open_like{return Ok(receipt);}
                let command=input.command.as_ref().ok_or("net run requires a command argument array or -- COMMAND")?;
                return control(&lease.ingress,"/run",Some(json!({"id":lease.grant.id,"command":command,"cwd":input.cwd,"proxy_aware":input.proxy_aware}))).await;
            }
            let mut body=json!({"grant":lease.grant,"url":input.url,"output":input.output,"overwrite":input.overwrite});
            if verb!="fetch"{let (host,port)=target(&input)?;body["host"]=json!(host);body["port"]=json!(port);}
            if let Some(path)=&input.output{
                if verb!="fetch" || !path.starts_with('/') || path.starts_with("/_"){return Err("fetch output must be an ordinary native mount path on the exit".into());}
                if self.meter.is_some(){
                    self.transfer_access_check(
                        key,
                        bearer,
                        client,
                        super::access::TransferTarget {
                            owner: None,
                            device: &lease.via,
                            path,
                        },
                        if input.overwrite { "write" } else { "create" },
                    )
                    .await
                        .map_err(|_|"download destination permission denied")?;
                }
            }
            let mut value=control(&lease.exit,&format!("/{verb}"),Some(body)).await?;
            value["id"]=json!(lease.grant.id);value["via"]=json!(lease.via);
            Ok(value)
        }.await;
        if is_open_like && result.is_ok() {
            pending.retain = true;
        } else {
            self.network_finish(&lease).await;
        }
        result
    }

    pub(super) async fn network_stream(self: &Arc<Self>, mut request: Request) -> Response {
        if request.method() != Method::GET
            || request.uri().query().is_some()
            || request.headers().contains_key(header::ORIGIN)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        if request.uri().path() != network::PUBLIC {
            return StatusCode::NOT_FOUND.into_response();
        }
        let Some(token) =
            single(request.headers(), "x-ssmcp-network-token").filter(|id| network::valid_id(id))
        else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let lease = self.networks.leases.lock_unpoisoned().get(&token).cloned();
        let Some(lease) = lease else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if self.network_access(&lease).await.is_err() {
            lease.usage.cancel.cancel();
            return StatusCode::FORBIDDEN.into_response();
        }
        fn single(headers: &HeaderMap, name: &str) -> Option<String> {
            let mut all = headers.get_all(name).iter();
            let v = all.next()?.to_str().ok()?.to_owned();
            if all.next().is_some() { None } else { Some(v) }
        }
        let Some(host) = single(request.headers(), "x-ssmcp-network-host")
            .and_then(|h| network::normalize_host(&h).ok())
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let Some(port) =
            single(request.headers(), "x-ssmcp-network-port").and_then(|p| p.parse::<u16>().ok())
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if !network::matches_host(&lease.grant.hosts, &host) || !lease.grant.ports.contains(&port) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(permit) = lease.usage.permits.clone().try_acquire_owned() else {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        };
        let response = match create_response_with_body(&request, Body::empty) {
            Ok(r) => r,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        };
        let stream = match timeout(
            Duration::from_secs(20),
            native_stream(&lease.exit, &lease.grant, &host, port),
        )
        .await
        {
            Ok(Ok(s)) => s,
            _ => return StatusCode::BAD_GATEWAY.into_response(),
        };
        let upgraded = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _permit = permit;
            let run = async {
                let socket = timeout(Duration::from_secs(10), upgraded).await??;
                let socket = WebSocketStream::from_raw_socket(
                    TokioIo::new(socket),
                    Role::Server,
                    Some(crate::tunnel::websocket_config()),
                )
                .await;
                crate::tunnel::bridge(
                    socket,
                    Metered {
                        inner: stream,
                        usage: lease.usage.clone(),
                    },
                )
                .await
            };
            let outcome =
                tokio::select! {r=run=>r,_=lease.usage.ended()=>Err("network lease ended".into())};
            eprintln!(
                "{}",
                json!({"event":"network.relay.closed","id":lease.grant.id,"host":host,"port":port,"ok":outcome.is_ok(),"usage":lease.usage.snapshot()})
            );
        });
        response
    }
}
async fn native_stream(
    peer: &Publisher,
    grant: &Grant,
    host: &str,
    port: u16,
) -> Result<TokioIo<hyper::upgrade::Upgraded>> {
    let Some(local) = peer.give(super::Codec::Raw, None).await else {
        return Err("exit tunnel unavailable".into());
    };
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(local)).await?;
    struct Driver(tokio::task::JoinHandle<()>);
    impl Drop for Driver {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _driver = Driver(tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    }));
    let request = Request::post(format!("{}/connect", network::INTERNAL))
        .header(header::HOST, crate::tunnel::RELAY_HOST)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, network::PROTOCOL)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"grant":grant,"host":host,"port":port}).to_string(),
        ))?;
    let mut response = sender.send_request(request).await?;
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err("exit denied the TCP connection".into());
    }
    Ok(TokioIo::new(hyper::upgrade::on(&mut response).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_forward_and_listen_port() {
        let (verb, input) = parse(
            "forward --host light --via arch-dmit --listen 127.0.0.1:18080 --target 127.0.0.1:8080 --ttl 600",
        )
        .unwrap();
        assert_eq!(verb, "forward");
        assert_eq!(input.host.as_deref(), Some("light"));
        assert_eq!(input.via.as_deref(), Some("arch-dmit"));
        assert_eq!(listen_port(&input).unwrap(), 18080);
        assert_eq!(target(&input).unwrap(), ("127.0.0.1".into(), 8080));

        let (verb, input) = parse(
            "map {\"host\":\"a\",\"via\":\"b\",\"listen_port\":9090,\"target\":\"127.0.0.1:8080\"}",
        )
        .unwrap();
        assert_eq!(verb, "map");
        assert_eq!(listen_port(&input).unwrap(), 9090);

        let (_, input) = parse("forward --listen 0.0.0.0:18080 --target 127.0.0.1:8080").unwrap();
        assert!(listen_port(&input).is_err());

        let (_, input) =
            parse("forward --listen 127.0.0.1:18080 --listen-port 18081 --target 127.0.0.1:8080")
                .unwrap();
        assert!(listen_port(&input).is_err());
    }
}
