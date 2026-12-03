use std::{collections::BTreeMap, env, fs, net::SocketAddr, path::PathBuf};

use serde::Deserialize;

use crate::{
    Result, shutdown,
    tunnel::{AccountConfig, Server},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
    users: BTreeMap<String, AccountConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
}

/// Start the HTTPS tunnel listener and the account-specific loopback mounts.
pub async fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let path = match args.as_slice() {
        [] => PathBuf::from(DEFAULT_CONFIG),
        [flag, path] if flag == "-F" => PathBuf::from(path),
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE]\n\nAccept HTTPS reverse tunnels. Default config: {DEFAULT_CONFIG}"
            );
            return Ok(());
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("ssmcpd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => return Err("usage: ssmcpd [-F FILE]".into()),
    };
    let data = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let config: Config =
        toml::from_str(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let base = path
        .parent()
        .ok_or("config file needs a parent directory")?;
    let server = Server::new(
        config.server.listen,
        &base.join(config.server.cert),
        &base.join(config.server.key),
        config.users,
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}
