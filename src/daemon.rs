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
}

/// Run the receiving HTTPS daemon or issue a self-hosted bearer token.
pub async fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (path, command) = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "-F" => (PathBuf::from(path), rest),
        args => (PathBuf::from(DEFAULT_CONFIG), args),
    };
    let issue = match command {
        [] => None,
        [verb, username] if verb == "token" => Some(username),
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE] [token USER]\n\nReceive MCP mounts over HTTPS or issue an account token. Default config: {DEFAULT_CONFIG}"
            );
            return Ok(());
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("ssmcpd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => return Err("usage: ssmcpd [-F FILE] [token USER]".into()),
    };
    let data = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let config: Config =
        toml::from_str(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let credentials = Credentials::load(&config.server.token_key_env)?;
    if let Some(username) = issue {
        println!(
            "{}",
            credentials.issue(username.to_str().ok_or("account name must be UTF-8")?)?
        );
        return Ok(());
    }
    let base = path
        .parent()
        .ok_or("config file needs a parent directory")?;
    let server = Server::new(
        config.server.listen,
        &base.join(config.server.cert),
        &base.join(config.server.key),
        credentials,
        config.meter,
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}
