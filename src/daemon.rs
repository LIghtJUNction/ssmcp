use std::{env, fs, net::SocketAddr, path::PathBuf};

use serde::Deserialize;

use crate::{
    Result, shutdown,
    tunnel::{Credentials, MeterConfig, Server},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
    meter: Option<MeterConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    token_key_env: String,
    public_url: Option<String>,
}

/// Run the receiving HTTPS daemon or issue a self-hosted bearer token.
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
                "Usage: ssmcpd [-F FILE]\n\nReceive OAuth-authorized MCP mounts over HTTPS. Default config: {DEFAULT_CONFIG}"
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
        _ => return Err("usage: ssmcpd [-F FILE]".into()),
    }
    let data = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let config: Config =
        toml::from_str(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let credentials = Credentials::load(&config.server.token_key_env)?;
    let base = path
        .parent()
        .ok_or("config file needs a parent directory")?;
    let server = Server::new(
        config.server.listen,
        &base.join(config.server.cert),
        &base.join(config.server.key),
        credentials,
        config.meter,
        config.server.public_url,
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}
