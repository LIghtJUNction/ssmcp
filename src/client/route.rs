//! Select a trusted relay that can see both endpoints. File bytes remain on
//! the relay's existing authenticated transfer data path.
use crate::{
    Result,
    config::{Config, Host},
    proxy::mcp,
    publisher_oauth::{Browser, Session},
    tunnel,
};
use axum::{
    body::{Body, to_bytes},
    http::{Request, header},
};
use futures_util::future::join_all;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    net::{IpAddr, SocketAddr},
    process::ExitCode,
    time::Duration,
};
use tokio::time::{Instant, timeout};

const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE: usize = 128 * 1024;
const MAX_CANDIDATES: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    owner: String,
    device: String,
}

fn parse_path(path: &str) -> Result<Endpoint> {
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() < 6
        || !parts[0].is_empty()
        || parts[1] != "_users"
        || parts[2].is_empty()
        || parts[2].starts_with('_')
        || parts[3].is_empty()
        || parts[4].is_empty()
        || parts[2..]
            .iter()
            .any(|s| *s == "." || *s == ".." || s.is_empty())
        || path.len() > 4096
    {
        return Err(
            "transfer requires an absolute /_users/OWNER/DEVICE/MOUNT/FILE path without traversal"
                .into(),
        );
    }
    Ok(Endpoint {
        owner: parts[2].to_owned(),
        device: parts[3].to_owned(),
    })
}

#[derive(Debug, Clone)]
struct Probe {
    target: String,
    relay: String,
    origin: Option<String>,
    identity: Option<axum::http::HeaderValue>,
    online: bool,
    lan: bool,
    latency: Duration,
    error: Option<String>,
}

impl Probe {
    fn failed(target: &str, detail: &str) -> Self {
        Self {
            target: target.to_owned(),
            relay: target.to_owned(),
            origin: None,
            identity: None,
            online: false,
            lan: false,
            latency: Duration::ZERO,
            error: Some(detail.to_owned()),
        }
    }
    fn json(&self) -> Value {
        json!({
            "target": self.target,
            "relay": self.relay,
            "eligible": self.online,
            "route": if self.lan { "lan-relay" } else { "relay" },
            "latency_ms": self.online.then_some(self.latency.as_millis() as u64),
            "reason": self.error,
        })
    }
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local() || ip.is_loopback(),
    }
}

/// Modern stateless MCP: each request is independently authorized. No
/// publisher session can be borrowed or recreated by this CLI.
async fn shell(
    session: &Session,
    host: &Host,
    command: &str,
) -> Result<(Value, SocketAddr, Duration)> {
    let mut url = session.tunnel_url();
    url.set_scheme("https").map_err(|_| "invalid SSMCP URL")?;
    url.set_path("/mcp");
    url.set_query(None);
    url.set_fragment(None);

    let authorization = session.header(None).await?;
    let start = Instant::now();
    let stream = timeout(
        QUERY_TIMEOUT,
        tunnel::connect_tls(&session.tls(), &url, host.tunnel_connect.as_ref()),
    )
    .await??;
    session.verify_tunnel_peer(stream.get_ref().1.peer_certificates(), None)?;
    let peer = stream.get_ref().0.peer_addr()?;

    let rpc = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "shell",
            "arguments": {"command": command},
            "_meta": mcp::metadata("ssmcp-route"),
        },
    });
    let encoded = rpc.to_string();
    let mut request = Request::post("/mcp")
        .header(header::HOST, session.relay_authority())
        .header(header::AUTHORIZATION, authorization)
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/json")
        .header(mcp::PROTOCOL_HEADER, mcp::MODERN)
        .header(mcp::METHOD, "tools/call")
        .header(mcp::NAME, "shell")
        .header(header::CONNECTION, "close");
    if let Some(pin) = session.consumer_pin()? {
        request = request.header(tunnel::ACCOUNT_IDENTITY_HEADER, pin);
    }
    let request = request.body(Body::from(encoded))?;
    let response = timeout(QUERY_TIMEOUT, async {
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let exchange = async {
            let (parts, body) = sender.send_request(request).await?.into_parts();
            let bytes = to_bytes(Body::new(body), MAX_RESPONSE).await?;
            Ok::<_, crate::Error>((parts, bytes))
        };
        tokio::pin!(exchange);
        tokio::select! {
            biased;
            result = &mut exchange => result,
            result = connection => match result {
                Ok(()) => exchange.await,
                Err(error) if error.is_shutdown() => exchange.await,
                Err(error) => Err(error.into()),
            }
        }
    })
    .await??;
    let (parts, bytes) = response;
    if !parts.status.is_success() {
        return Err(format!("MCP returned HTTP {}", parts.status).into());
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    if value["id"] != 1 || !value["error"].is_null() {
        return Err("MCP request rejected".into());
    }
    let result = &value["result"];
    if result["isError"] == true || result.is_null() {
        return Err("MCP shell did not authorize this operation".into());
    }
    let data = result["structuredContent"].clone();
    if !data.is_object() {
        return Err("MCP response has no structured content".into());
    }
    Ok((data, peer, start.elapsed()))
}

async fn probe(config: &Config, target: &str, src: &Endpoint, dst: &Endpoint) -> Probe {
    let mut observed_origin = None;
    let mut named = false;
    let check = async {
        let (relay, host) = config.host(target)?;
        named = host
            .consumer_profile
            .as_deref()
            .is_some_and(|profile| profile != "default");
        reject_ambiguous_default(config, relay, host)?;
        let session = Session::for_root(relay, host, None).await?;
        observed_origin = Some(session.consumer_origin());
        let list_devices = |data: &Value| -> Result<BTreeSet<String>> {
            Ok(data["entries"]
                .as_array()
                .ok_or("missing device listing")?
                .iter()
                .filter(|entry| entry["kind"] == "directory")
                .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
                .collect())
        };
        let (src_data, address, elapsed) =
            shell(&session, host, &format!("ls /_users/{}", src.owner)).await?;
        let src_names = list_devices(&src_data)?;
        let dst_present = if dst.owner == src.owner {
            src_names.contains(dst.device.as_str())
        } else {
            let (dst_data, _, _) =
                shell(&session, host, &format!("ls /_users/{}", dst.owner)).await?;
            list_devices(&dst_data)?.contains(dst.device.as_str())
        };
        let online = src_names.contains(src.device.as_str()) && dst_present;
        let lan = host.lan_token_file.is_some()
            && crate::config::split_destination(relay)
                .is_some_and(|(_, host)| host.ends_with(".local"))
            && is_private_ip(address.ip());
        Ok::<_, crate::Error>(Probe {
            target: target.to_owned(),
            relay: relay.to_owned(),
            origin: Some(session.consumer_origin()),
            identity: session.consumer_pin()?,
            online,
            lan,
            latency: elapsed,
            error: if !online {
                Some("both devices are not available on this relay".to_owned())
            } else {
                None
            },
        })
    };
    let failure = match timeout(Duration::from_secs(16), check).await {
        Ok(Ok(probe)) => return probe,
        Ok(Err(_)) if named => {
            "named consumer profile unavailable, unauthorized or incompatible; run route login TARGET and verify receiver identity support"
        }
        Ok(Err(_)) => "offline, unauthorized, or incompatible",
        Err(_) => "probe timed out",
    };
    let mut probe = Probe::failed(target, failure);
    probe.origin = observed_origin;
    probe
}

fn ambiguous_accounts(probes: &[Probe]) -> bool {
    let mut origins = BTreeSet::new();
    probes
        .iter()
        .filter_map(|probe| probe.origin.as_deref())
        .any(|origin| !origins.insert(origin))
}

fn configured_origin(target: &str, host: &Host) -> Result<String> {
    let (_, domain) =
        crate::config::split_destination(target).ok_or("expected relay or user@relay")?;
    Ok(
        url::Url::parse(&format!("https://{domain}:{}", host.server_port))?
            .origin()
            .ascii_serialization(),
    )
}

fn configured_account_ambiguity(config: &Config, targets: &[&str]) -> Result<bool> {
    let mut origins = BTreeSet::new();
    let mut profiles = BTreeSet::new();
    for target in targets {
        let (destination, host) = config.host(target)?;
        if host.lan_token_file.is_some() {
            continue;
        }
        let profile = host.consumer_profile.as_deref().unwrap_or("default");
        profiles.insert(profile);
        if !origins.insert(configured_origin(destination, host)?) {
            return Ok(true);
        }
    }
    Ok(profiles.len() > 1)
}

fn select_target<'a>(config: &'a Config, via: &str) -> Result<&'a str> {
    let (destination, _) = config.host(via)?;
    config
        .background_targets()
        .into_iter()
        .find(|target| {
            config
                .host(target)
                .is_ok_and(|(resolved, _)| resolved == destination)
        })
        .ok_or("--via must identify one of [background].targets".into())
}

fn reject_ambiguous_default(config: &Config, target: &str, host: &Host) -> Result<()> {
    if host.lan_token_file.is_some()
        || host
            .consumer_profile
            .as_deref()
            .is_some_and(|name| name != "default")
    {
        return Ok(());
    }
    let origin = configured_origin(target, host)?;
    for candidate in config.background_targets() {
        let (other, other_host) = config.host(candidate)?;
        if other != target
            && other_host.lan_token_file.is_none()
            && other_host
                .consumer_profile
                .as_deref()
                .is_none_or(|profile| profile == "default")
            && configured_origin(other, other_host)? == origin
        {
            return Err("multiple accounts on this relay share the legacy default consumer grant; configure separate consumer_profile values first".into());
        }
    }
    Ok(())
}

fn choose(probes: &[Probe], prefer_lan: bool) -> Option<&Probe> {
    probes.iter().filter(|p| p.online).min_by_key(|p| {
        (
            if prefer_lan { u8::from(!p.lan) } else { 0 },
            p.latency.as_micros(),
            p.target.as_str(),
        )
    })
}

fn owner_terminal_exit(value: &Value) -> Result<ExitCode> {
    let is_error = value
        .get("isError")
        .and_then(Value::as_bool)
        .ok_or("invalid Windows terminal response: expected boolean isError")?;
    let structured = value
        .get("structuredContent")
        .and_then(Value::as_object)
        .ok_or("invalid Windows terminal response: missing structured output")?;
    let code = structured
        .get("exitCode")
        .and_then(Value::as_u64)
        .and_then(|code| u32::try_from(code).ok())
        .ok_or("invalid Windows terminal response: expected unsigned 32-bit exit code")?;
    if structured.get("stdout").and_then(Value::as_str).is_none()
        || structured.get("stderr").and_then(Value::as_str).is_none()
    {
        return Err("invalid Windows terminal response: missing stdout or stderr".into());
    }
    if is_error != (code != 0) {
        return Err("invalid Windows terminal response: inconsistent exit status".into());
    }
    // Preserve the actual Windows u32 exit code in the JSON response. CLI
    // status is portable across controller hosts and indicates success/failure.
    Ok(if is_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

// HTTP/1's connection driver can deliver the final framed response and then
// report a transport close in the same poll. Polling the exchange before the
// driver is necessary but not sufficient to observe that completed response.
// Drain the already-dispatched exchange once the driver finishes. Never send
// a second request; an incomplete or invalid response remains an error.
async fn finish_terminal_exchange<T, E: std::fmt::Display>(
    exchange: impl std::future::Future<Output = Result<T>>,
    connection: impl std::future::Future<Output = std::result::Result<(), E>>,
) -> Result<T> {
    tokio::pin!(exchange);
    tokio::select! {
        biased;
        result = &mut exchange => result,
        result = connection => match exchange.await {
            Ok(response) => Ok(response),
            Err(response_error) => match result {
                Ok(()) => Err(response_error),
                Err(error) => Err(format!(
                    "Windows terminal [http-connection]: {error}; {response_error}"
                ).into()),
            },
        },
    }
}

async fn owner_terminal(
    config: &Config,
    target: &str,
    device: &str,
    shell: &str,
    command: &str,
    meter_owner_profile: Option<&std::path::Path>,
) -> Result<ExitCode> {
    use tunnel::owner_terminal as protocol;
    let terminal = match shell {
        "cmd" => protocol::Terminal::Cmd,
        "powershell" => protocol::Terminal::Powershell,
        _ => return Err("expected cmd or powershell".into()),
    };
    if device != "default" && !crate::config::valid_publisher(device) {
        return Err("expected an exact device name".into());
    }
    if command.is_empty() || command.len() > protocol::LIMIT {
        return Err("terminal command is empty or too long".into());
    }
    let (relay, host) = config.host(target)?;
    if relay != target
        || host.lan_token_file.is_some()
        || !target.contains('@')
        || target
            .to_ascii_lowercase()
            .trim_end_matches('.')
            .ends_with(".local")
    {
        return Err("Windows terminal requires an exact OAuth USER@RELAY".into());
    }
    if host
        .consumer_profile
        .as_deref()
        .is_some_and(|name| name != "default")
    {
        return Err("named consumer profiles currently support route and transfer, not the separate owner-terminal enrollment".into());
    }
    let session = Session::for_root(relay, host, None)
        .await
        .map_err(|e| format!("Windows terminal [session]: {e}"))?;
    let session = match meter_owner_profile {
        Some(profile) => session
            .with_meter_owner_profile(profile, relay)
            .map_err(|e| format!("Windows terminal [profile]: {e}"))?,
        None => session,
    };
    let authorization = session
        .header(None)
        .await
        .map_err(|e| format!("Windows terminal [authorization]: {e}"))?;
    let mut url = session.tunnel_url();
    url.set_scheme("https").map_err(|_| "invalid SSMCP URL")?;
    url.set_path(protocol::PUBLIC);
    url.set_query(None);
    url.set_fragment(None);
    let stream = timeout(
        QUERY_TIMEOUT,
        tunnel::connect_tls(&session.tls(), &url, host.tunnel_connect.as_ref()),
    )
    .await
    .map_err(|e| format!("Windows terminal [tls-timeout]: {e}"))?
    .map_err(|e| format!("Windows terminal [tls-connect]: {e}"))?;
    session
        .verify_tunnel_peer(stream.get_ref().1.peer_certificates(), None)
        .map_err(|e| format!("Windows terminal [tls-peer]: {e}"))?;
    let argv = match terminal {
        protocol::Terminal::Cmd => ["/c", command],
        protocol::Terminal::Powershell => ["-Command", command],
    };
    let encoded = serde_json::to_vec(&json!({"device":device,"terminal":terminal,"args":argv}))?;
    if encoded.len() > protocol::LIMIT {
        return Err("terminal request is too long".into());
    }
    let request = Request::post(protocol::PUBLIC)
        .header(header::HOST, session.relay_authority())
        .header(header::AUTHORIZATION, authorization)
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONNECTION, "close")
        .body(Body::from(encoded))?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| format!("Windows terminal [http-handshake]: {e}"))?;
    // One shot only. Never retry an uncertain command against any relay.
    let exchange = async {
        let (parts, body) = sender
            .send_request(request)
            .await
            .map_err(|e| format!("Windows terminal [http-request]: {e}"))?
            .into_parts();
        if !parts.status.is_success() {
            return Err(format!("Windows terminal request returned HTTP {}", parts.status).into());
        }
        let bytes = to_bytes(Body::new(body), 4 * 1024 * 1024)
            .await
            .map_err(|e| format!("Windows terminal [http-body]: {e}"))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Windows terminal [response-json]: {e}"))?;
        let code = owner_terminal_exit(&value)
            .map_err(|e| format!("Windows terminal [response-schema]: {e}"))?;
        Ok::<_, crate::Error>((value, code))
    };
    let (value, code) = timeout(
        Duration::from_secs(75),
        finish_terminal_exchange(exchange, connection),
    )
    .await
    .map_err(|e| format!("Windows terminal [exchange-timeout]: {e}"))??;
    println!("{value}");
    Ok(code)
}

pub(super) async fn run(
    config: &Config,
    args: &[OsString],
    transfer: bool,
    meter_owner_profile: Option<&std::path::Path>,
) -> Result<ExitCode> {
    let argv = args
        .iter()
        .map(|value| value.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or("transfer paths must be valid UTF-8")?;
    if argv == ["--help"] || argv == ["-h"] {
        println!(
            "Usage: ssmcp [-F FILE] route SOURCE DESTINATION [--via USER@RELAY]\n       ssmcp [-F FILE] transfer SOURCE DESTINATION [--overwrite] [--via USER@RELAY]\n       ssmcp [-F FILE] route login USER@RELAY [--browser | --device-code | --mobile]\n       ssmcp [-F FILE] route logout USER@RELAY\n       ssmcp [-F FILE] route list [--json]\n       ssmcp [-F FILE] route terminal USER@RELAY DEVICE cmd|powershell COMMAND\n\nCandidates come from [background].targets. Each needs separate MCP access; publishing credentials are never reused. A preconfigured .local LAN relay is preferred when verified. Compatible publishers try an authenticated LAN transfer first and fall back to the selected relay."
        );
        return Ok(ExitCode::SUCCESS);
    }
    if !transfer && let ["terminal", target, device, shell, command] = argv.as_slice() {
        return owner_terminal(config, target, device, shell, command, meter_owner_profile).await;
    }
    if !transfer && argv.first() == Some(&"terminal") {
        return Err("usage: ssmcp route terminal USER@RELAY DEVICE cmd|powershell COMMAND".into());
    }
    if !transfer && matches!(argv.as_slice(), ["list"] | ["list", "--json"]) {
        return crate::publisher_oauth::accounts::list_consumers(argv.len() == 2);
    }
    if !transfer && let ["logout", target] = argv.as_slice() {
        let (relay, host) = config.host(target)?;
        reject_ambiguous_default(config, relay, host)?;
        return crate::publisher_oauth::accounts::logout_consumer(relay, host).await;
    }
    if let ["login", target, options @ ..] = argv.as_slice() {
        let browser = match options {
            [] => Browser::Terminal,
            ["--browser"] => Browser::Local,
            ["--device-code"] => Browser::DeviceCode,
            ["--mobile"] => Browser::Mobile,
            _ => {
                return Err(
                    "usage: ssmcp route login USER@RELAY [--browser | --device-code | --mobile]"
                        .into(),
                );
            }
        };
        let (relay, host) = config.host(target)?;
        reject_ambiguous_default(config, relay, host)?;
        if meter_owner_profile.is_some() && (relay != *target || !matches!(browser, Browser::Local))
        {
            return Err(
                "Meter owner-terminal access requires exact USER@RELAY and --browser".into(),
            );
        }
        let session = Session::for_root(relay, host, Some(browser)).await?;
        let session = match meter_owner_profile {
            Some(profile) => session.with_meter_owner_profile(profile, relay)?,
            None => session,
        };
        let _ = session.header(Some(browser)).await?;
        if let Some(pin) = session.consumer_pin()? {
            println!(
                "Authorized MCP consumer profile {} for {relay} (verified account {})",
                host.consumer_profile.as_deref().unwrap_or("default"),
                pin.to_str()?
            );
        } else {
            println!("Authorized MCP routing for {relay} (legacy default grant)");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let [source, destination, options @ ..] = argv.as_slice() else {
        return Err("expected SOURCE DESTINATION [--overwrite] [--via USER@RELAY]".into());
    };
    let (source, destination) = (*source, *destination);
    let (mut overwrite, mut via) = (false, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match *option {
            "--overwrite" if transfer && !overwrite => overwrite = true,
            "--via" if via.is_none() => {
                via = Some(*options.next().filter(|value| !value.starts_with('-')).ok_or("--via requires a target")?);
            }
            _ => return Err("invalid route/transfer option; use --via TARGET and optionally --overwrite for transfer".into()),
        }
    }
    let src = parse_path(source)?;
    let dst = parse_path(destination)?;
    if source == destination {
        return Err("source and destination must differ".into());
    }
    let targets = if let Some(via) = via {
        vec![select_target(config, via)?]
    } else {
        config.background_targets()
    };
    if targets.is_empty() {
        return Err(
            "configure [background].targets with authorized relays before automatic routing".into(),
        );
    }
    if targets.len() > MAX_CANDIDATES {
        return Err("automatic routing supports at most 12 configured relays".into());
    }

    let configured_ambiguity = via.is_none() && configured_account_ambiguity(config, &targets)?;
    let mut probes = join_all(
        targets
            .into_iter()
            .map(|target| probe(config, target, &src, &dst)),
    )
    .await;
    probes.sort_by(|a, b| a.target.cmp(&b.target));
    let ambiguous = configured_ambiguity || via.is_none() && ambiguous_accounts(&probes);
    let selected = if ambiguous {
        None
    } else {
        choose(&probes, config.prefer_lan_route())
    };
    let view = json!({
        "reason": ambiguous.then_some("multiple configured or discovered account routes are ambiguous; specify --via TARGET"),
        "selected": selected.map(|p| p.target.as_str()),
        "route": selected.map(|p| if p.lan {"lan-relay"} else {"relay"}),
        "candidates": probes.iter().map(Probe::json).collect::<Vec<_>>(),
    });
    if !transfer {
        println!("{}", serde_json::to_string_pretty(&view)?);
        return Ok(if selected.is_some() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let Some(best) = selected else {
        println!("{}", serde_json::to_string_pretty(&view)?);
        return Err(if ambiguous {
            "multiple account routes are ambiguous; specify --via TARGET; no transfer started"
        } else {
            "no authorized relay currently sees both devices; no transfer started"
        }
        .into());
    };
    let (relay, host) = config.host(&best.target)?;
    let session = Session::for_root(relay, host, None).await?;
    let _ = session.header(None).await?;
    if session.consumer_pin()? != best.identity || Some(session.consumer_origin()) != best.origin {
        return Err(
            "selected consumer identity or relay changed; retry routing before sending a transfer"
                .into(),
        );
    }
    // Do not replay an uncertain transfer request against a second relay: it
    // may have started before the connection closed. Use transfer list/status.
    let command = format!(
        "transfer {}",
        json!({
            "source": source, "destination": destination, "overwrite": overwrite
        })
    );
    let (receipt, _, _) = shell(&session, host, &command).await?;
    let id = receipt["id"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("no trustworthy transfer job id returned")?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "relay": best.relay,
            "route": if best.lan {"lan-relay"} else {"relay"},
            "job_id": id,
            "status": receipt["status"],
            "source": source,
            "destination": destination,
            "next": format!("run transfer status {id} on the selected relay"),
        }))?
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn terminal_result(code: u32) -> Value {
        json!({
            "isError": code != 0,
            "structuredContent": {"exitCode": code, "stdout": "output", "stderr": "error"}
        })
    }

    #[test]
    fn owner_terminal_result_requires_complete_consistent_output() {
        assert_eq!(
            owner_terminal_exit(&terminal_result(0)).unwrap(),
            ExitCode::SUCCESS
        );
        for code in [1, 7, u32::MAX] {
            assert_eq!(
                owner_terminal_exit(&terminal_result(code)).unwrap(),
                ExitCode::FAILURE
            );
        }
        for value in [
            json!(null),
            json!([]),
            json!({}),
            json!({"isError": null}),
            json!({"isError": "false"}),
            json!({"isError": 0}),
            json!({"isError": false}),
            json!({"isError": false, "structuredContent": {"exitCode": 0}}),
            json!({"isError": false, "structuredContent": {"exitCode": 7, "stdout": "", "stderr": ""}}),
            json!({"isError": true, "structuredContent": {"exitCode": 0, "stdout": "", "stderr": ""}}),
            json!({"isError": true, "structuredContent": {"exitCode": -1, "stdout": "", "stderr": ""}}),
            json!({"isError": true, "structuredContent": {"exitCode": 4_294_967_296u64, "stdout": "", "stderr": ""}}),
            json!({"isError": false, "structuredContent": {"exitCode": 0, "stdout": 42, "stderr": ""}}),
        ] {
            assert!(owner_terminal_exit(&value).is_err());
        }
    }

    #[tokio::test]
    async fn terminal_exchange_retains_complete_response_delivered_before_transport_close() {
        let (deliver, receive) = tokio::sync::oneshot::channel();
        let exchange = async {
            let value: Value = receive.await?;
            let code = owner_terminal_exit(&value)?;
            Ok((value, code))
        };
        let connection = async {
            deliver.send(terminal_result(0)).unwrap();
            Err::<(), _>(std::io::Error::other("fixture transport close"))
        };
        let (value, code) = finish_terminal_exchange(exchange, connection)
            .await
            .unwrap();
        assert_eq!(value["structuredContent"]["exitCode"], 0);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[tokio::test]
    async fn terminal_exchange_fails_closed_on_missing_or_invalid_response_after_close() {
        for response in [None, Some(json!({"isError": "false"}))] {
            let (deliver, receive) = tokio::sync::oneshot::channel();
            let exchange = async {
                let value: Value = receive.await?;
                owner_terminal_exit(&value)
            };
            let connection = async {
                if let Some(response) = response {
                    deliver.send(response).unwrap();
                }
                Err::<(), _>(std::io::Error::other("fixture transport close"))
            };
            let result = finish_terminal_exchange(exchange, connection).await;
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("[http-connection]")
            );
        }
    }

    #[test]
    fn validate_paths_and_modes() {
        assert_eq!(
            parse_path("/_users/me/phone/files/video.mp4")
                .unwrap()
                .device,
            "phone"
        );
        for p in [
            "/",
            "/_users/me/x",
            "/_users/me/x/file",
            "/_users/me/x/../file",
            "/_users/me//file/a",
            "/_users/me/x/files/",
            "/_hosts/phone/files/video.mp4",
            "foo",
        ] {
            assert!(parse_path(p).is_err(), "{p}");
        }
        assert!(is_private_ip("10.1.2.3".parse().unwrap()));
        assert!(is_private_ip("127.0.0.1".parse().unwrap()));
        assert!(!is_private_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_private_ip("2001:4860:4860::8888".parse().unwrap()));
    }
    #[test]
    fn same_origin_eligible_accounts_require_explicit_target() {
        let mut a = Probe::failed("alice", "offline");
        a.online = true;
        a.origin = Some("https://one.example".into());
        let mut b = a.clone();
        b.target = "bob".into();
        assert!(ambiguous_accounts(&[a.clone(), b.clone()]));
        b.online = false;
        assert!(ambiguous_accounts(&[a.clone(), b.clone()]));
        b.online = true;
        b.origin = Some("https://two.example".into());
        assert!(!ambiguous_accounts(&[a, b]));
    }

    #[test]
    fn configured_account_ambiguity_is_independent_of_online_status() {
        for (text, expected) in [
            (
                "[background]\ntargets=['alice@one.example','bob@one.example']",
                true,
            ),
            (
                "[background]\ntargets=['alice@one.example','alice@two.example']",
                false,
            ),
            (
                "[background]\ntargets=['alice@one.example','bob@two.example']\n[hosts.'alice@one.example']\nconsumer_profile='personal'\n[hosts.'bob@two.example']\nconsumer_profile='work'",
                true,
            ),
            (
                "[background]\ntargets=['alice@one.example','alice@two.example']\n[hosts.'alice@one.example']\nconsumer_profile='personal'\n[hosts.'alice@two.example']\nconsumer_profile='personal'",
                false,
            ),
        ] {
            let config = Config::parse(std::path::Path::new("config.toml"), text).unwrap();
            assert_eq!(
                configured_account_ambiguity(&config, &config.background_targets()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn prioritize_authenticated_lan_then_latency() {
        let mut a = Probe::failed("public-1", "offline");
        a.online = true;
        a.latency = Duration::from_millis(7);
        let mut b = Probe::failed("lan", "offline");
        b.online = true;
        b.lan = true;
        b.latency = Duration::from_millis(25);
        let mut c = Probe::failed("public-2", "offline");
        c.online = true;
        c.latency = Duration::from_millis(4);
        assert_eq!(
            choose(&[a.clone(), b.clone(), c.clone()], true)
                .unwrap()
                .target,
            "lan"
        );
        assert_eq!(
            choose(&[a.clone(), b.clone(), c.clone()], false)
                .unwrap()
                .target,
            "public-2"
        );
        b.online = false;
        assert_eq!(choose(&[a.clone(), b, c], true).unwrap().target, "public-2");
        assert!(choose(&[Probe::failed("x", "offline")], true).is_none());
    }
}
