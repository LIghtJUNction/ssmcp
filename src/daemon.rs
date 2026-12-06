use std::{
    env, fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use serde::Deserialize;

use crate::{
    Result, shutdown,
    tunnel::{Accounts, Credentials, MeterConfig, Server},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
    meter: Option<MeterConfig>,
    lan: Option<Lan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    token_key_env: Option<String>,
    public_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lan {
    accounts_dir: PathBuf,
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
    let (path, command) = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "-F" => (PathBuf::from(path), rest),
        args => (PathBuf::from(DEFAULT_CONFIG), args),
    };
    match command {
        [] => {}
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE]\n       ssmcpd [-F FILE] accounts add USERNAME\n       ssmcpd [-F FILE] accounts list\n       ssmcpd [-F FILE] accounts revoke USERNAME\n\nReceive MCP mounts over HTTPS using OAuth or local LAN accounts. Default config: {DEFAULT_CONFIG}"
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
        _ => return Err("usage: ssmcpd [-F FILE] [accounts add|list|revoke]".into()),
    }
    let data = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let config: Config =
        toml::from_str(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let base = path
        .parent()
        .ok_or("config file needs a parent directory")?;
    if config.lan.is_some() && (config.meter.is_some() || config.server.token_key_env.is_some()) {
        return Err("LAN accounts and OAuth settings require separate ssmcpd instances".into());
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
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}
