use std::{
    env, fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use serde::Deserialize;

use crate::{
    Result,
    tunnel::{Accounts, Credentials, MeterConfig, Server, ToolsConfig},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
    meter: Option<MeterConfig>,
    #[serde(default)]
    transfer: TransferPolicy,
    #[serde(default)]
    tools: ToolsConfig,
    lan: Option<Lan>,
}

const DEFAULT_SHUTDOWN_DRAIN_SECS: u64 = 10;

const fn default_shutdown_drain_secs() -> u64 {
    DEFAULT_SHUTDOWN_DRAIN_SECS
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    token_key_env: Option<String>,
    public_url: Option<String>,
    #[serde(default)]
    owner_terminal_enabled: bool,
    #[serde(default = "default_shutdown_drain_secs")]
    shutdown_drain_secs: u64,
}

impl Listener {
    fn validate(&self) -> Result<()> {
        if !(1..=300).contains(&self.shutdown_drain_secs) {
            return Err("server.shutdown_drain_secs must be between 1 and 300".into());
        }
        Ok(())
    }

    fn drain_timeout(&self) -> Duration {
        Duration::from_secs(self.shutdown_drain_secs)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lan {
    accounts_dir: PathBuf,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TransferPolicy {
    pub(crate) lan_direct: bool,
    pub(crate) streaming_sha256: bool,
    pub(crate) auto_resume: bool,
    pub(crate) adaptive_segments: bool,
    pub(crate) segment_mib: u8,
}

impl Default for TransferPolicy {
    fn default() -> Self {
        Self {
            lan_direct: true,
            streaming_sha256: true,
            auto_resume: true,
            adaptive_segments: true,
            segment_mib: 8,
        }
    }
}

impl TransferPolicy {
    fn validate(self) -> Result<()> {
        if !(1..=32).contains(&self.segment_mib) {
            return Err("transfer.segment_mib must be between 1 and 32".into());
        }
        Ok(())
    }

    pub(crate) fn segment_bytes(self) -> u64 {
        u64::from(self.segment_mib) << 20
    }
}

fn lan_public_url(listen: SocketAddr, configured: Option<String>) -> Result<String> {
    let local = match listen.ip() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local() || ip.is_loopback(),
    };
    if !local || listen.port() == 0 {
        return Err("LAN mode requires an explicit private, link-local or loopback listen address with a nonzero port".into());
    }
    if let Some(origin) = configured {
        let url = url::Url::parse(&origin)?;
        if !url.host_str().is_some_and(|host| host.ends_with(".local")) {
            return Err("LAN mode requires a .local server.public_url".into());
        }
        return Ok(origin);
    }
    let host = hostname::get()?
        .into_string()
        .map_err(|_| "hostname is not UTF-8")?;
    let label = host
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if label.is_empty()
        || label.len() > 63
        || label.starts_with('-')
        || label.ends_with('-')
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("hostname is not a DNS label; set server.public_url explicitly".into());
    }
    let mut origin = format!("https://{label}.local");
    if listen.port() != 443 {
        origin.push_str(&format!(":{}", listen.port()));
    }
    Ok(origin)
}

/// Run the HTTPS receiver or manage locally provisioned LAN accounts.
pub async fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [command, rest @ ..] = args.as_slice()
        && command == "update"
    {
        return crate::update::run("ssmcpd", rest);
    }
    let (path, command) = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "-F" => (PathBuf::from(path), rest),
        args => (PathBuf::from(DEFAULT_CONFIG), args),
    };
    match command {
        [] => {}
        [flag] if flag == "--check-config" => {}
        [flag, wasm_path] if flag == "--inspect-wasm" => {
            let info = crate::tunnel::inspect_component(std::path::Path::new(wasm_path))?;
            println!(
                "Component: {}\nSize:      {} bytes\nSHA-256:   {}\nInterface: {}\nTools ({}):",
                info.path,
                info.size_bytes,
                info.sha256,
                info.wit_interface,
                info.tools.len()
            );
            for tool in &info.tools {
                let name = tool["name"].as_str().unwrap_or("<unnamed>");
                let desc = tool["description"].as_str().unwrap_or("");
                println!("  - {name}: {desc}");
            }
            println!(
                "\nSuggested receiver.toml snippet:\n{}",
                info.config_snippet
            );
            return Ok(());
        }
        [flag, wasm_path, mode] if flag == "--inspect-wasm" && mode == "--json" => {
            let info = crate::tunnel::inspect_component(std::path::Path::new(wasm_path))?;
            println!("{}", serde_json::to_string_pretty(&info)?);
            return Ok(());
        }
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE] [--check-config]\n       ssmcpd --inspect-wasm FILE [--json]\n       ssmcpd update [--check | --rollback] [--version VERSION] [--dir DIRECTORY]\n       ssmcpd [-F FILE] accounts add USERNAME\n       ssmcpd [-F FILE] accounts list\n       ssmcpd [-F FILE] accounts revoke USERNAME\n\nReceive MCP mounts over HTTPS using OAuth or local LAN accounts. Default config: {DEFAULT_CONFIG}"
            );
            return Ok(());
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("ssmcpd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        [verb, ..] if verb == "token" || verb == "token-publisher" => {
            return Err(
                "remove manual publisher tokens and connect with ssmcp user@host to authorize publishing".into(),
            );
        }
        [verb, ..] if verb == "accounts" => {}
        _ => {
            return Err(
                "usage: ssmcpd [-F FILE] [--check-config | accounts add|list|revoke]".into(),
            );
        }
    }
    let data = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut config: Config =
        toml::from_str(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let base = path
        .parent()
        .ok_or("config file needs a parent directory")?;
    config.tools.resolve_relative(base);
    if config.lan.is_some() && (config.meter.is_some() || config.server.token_key_env.is_some()) {
        return Err("LAN accounts and OAuth settings require separate ssmcpd instances".into());
    }
    if config.server.owner_terminal_enabled && (config.lan.is_some() || config.meter.is_some()) {
        return Err("server.owner_terminal_enabled requires native OAuth and no Meter; metered deployments use meter.owner_terminal_enabled".into());
    }
    config.server.validate()?;
    let drain_timeout = config.server.drain_timeout();
    config.transfer.validate()?;
    let enabled_tools = config.tools.validate()?;
    if matches!(command, [flag] if flag == "--check-config") {
        if config.lan.is_some() {
            lan_public_url(config.server.listen, config.server.public_url)?;
        } else if config.server.token_key_env.is_none() {
            return Err("set server.token_key_env for OAuth or configure [lan]".into());
        }
        let p = config.transfer;
        println!(
            "Configuration parsed: {} (lan_direct={}, streaming_sha256={}, auto_resume={}, adaptive_segments={}, segment_mib={}, tools={})",
            path.display(),
            p.lan_direct,
            p.streaming_sha256,
            p.auto_resume,
            p.adaptive_segments,
            p.segment_mib,
            enabled_tools.join(",")
        );
        return Ok(());
    }
    if let [verb, args @ ..] = command
        && verb == "accounts"
    {
        let lan = config
            .lan
            .ok_or("configure [lan] before managing LAN accounts")?;
        let directory = base.join(lan.accounts_dir);
        match args {
            [action, username] if action == "add" => {
                let username = username.to_str().ok_or("invalid LAN account name")?;
                println!("{}", Accounts::create(directory)?.add(username)?);
            }
            [action] if action == "list" => {
                for username in Accounts::open(directory)?.list()? {
                    println!("{username}");
                }
            }
            [action, username] if action == "revoke" => {
                Accounts::open(directory)?
                    .revoke(username.to_str().ok_or("invalid LAN account name")?)?;
            }
            _ => {
                return Err(
                    "usage: ssmcpd [-F FILE] accounts add USERNAME | list | revoke USERNAME".into(),
                );
            }
        }
        return Ok(());
    }
    let (credentials, public_url) = if let Some(lan) = config.lan {
        let origin = lan_public_url(config.server.listen, config.server.public_url)?;
        (
            Credentials::Lan(Accounts::open(base.join(lan.accounts_dir))?),
            Some(origin),
        )
    } else {
        (
            Credentials::load(
                config
                    .server
                    .token_key_env
                    .as_deref()
                    .ok_or("set server.token_key_env for OAuth or configure [lan]")?,
            )?,
            config.server.public_url,
        )
    };
    let server = Server::new(
        config.server.listen,
        &base.join(config.server.cert),
        &base.join(config.server.key),
        credentials,
        config.meter,
        public_url,
        config.transfer,
    )?
    .with_native_owner_terminal(config.server.owner_terminal_enabled)?
    .with_tools(config.tools)?;
    server
        .run_until_shutdown(daemon_shutdown(), drain_timeout)
        .await
}

async fn daemon_shutdown() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

#[cfg(test)]
mod transfer_policy_tests {
    use super::*;
    #[test]
    fn defaults_overrides_and_bounds() {
        let p: TransferPolicy = toml::from_str("").unwrap();
        assert!(p.lan_direct && p.auto_resume && p.adaptive_segments && p.streaming_sha256);
        assert_eq!(p.segment_bytes(), 8 << 20);
        let p: TransferPolicy = toml::from_str(
            "lan_direct=false\nauto_resume=false\nadaptive_segments=false\nstreaming_sha256=false\nsegment_mib=2",
        )
        .unwrap();
        assert!(!p.lan_direct && !p.auto_resume && !p.adaptive_segments && !p.streaming_sha256);
        assert_eq!(p.segment_bytes(), 2 << 20);
        for value in [0, 33] {
            let p: TransferPolicy = toml::from_str(&format!("segment_mib={value}")).unwrap();
            assert!(p.validate().is_err());
        }
        assert!(toml::from_str::<TransferPolicy>("auto_resme=true").is_err());
    }

    #[test]
    fn listener_shutdown_drain_defaults_and_bounds() {
        let base = r#"
listen = "127.0.0.1:8443"
cert = "cert.pem"
key = "key.pem"
"#;
        let listener: Listener = toml::from_str(base).unwrap();
        assert_eq!(listener.shutdown_drain_secs, DEFAULT_SHUTDOWN_DRAIN_SECS);
        assert_eq!(listener.drain_timeout(), Duration::from_secs(10));
        assert!(listener.validate().is_ok());

        for invalid in [0u64, 301] {
            let listener: Listener = toml::from_str(&format!(
                "{base}shutdown_drain_secs = {invalid}
"
            ))
            .unwrap();
            assert!(listener.validate().is_err());
        }
        let custom: Listener = toml::from_str(&format!(
            "{base}shutdown_drain_secs = 25
"
        ))
        .unwrap();
        assert!(custom.validate().is_ok());
        assert_eq!(custom.drain_timeout(), Duration::from_secs(25));
    }
}
