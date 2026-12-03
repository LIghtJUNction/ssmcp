mod local;

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read},
    net::SocketAddr,
    path::PathBuf,
};

use serde::Deserialize;

use crate::{
    LOCAL_PROTOCOL, Result, shutdown,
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
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "__local") {
        args.next();
        return serve_local(args.collect()).await;
    }
    let args: Vec<_> = args.collect();
    let path = match args.as_slice() {
        [] => PathBuf::from(DEFAULT_CONFIG),
        [flag, path] if flag == "-F" => PathBuf::from(path),
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE]\n\nAccept HTTPS reverse tunnels. Default config: {DEFAULT_CONFIG}\nLocal mounts are started by the ssmcp command."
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

async fn serve_local(args: Vec<OsString>) -> Result<()> {
    let mut input = io::stdin();
    if input.is_terminal() {
        return Err("start a local daemon with the ssmcp command".into());
    }
    let mut protocol = [0; LOCAL_PROTOCOL.len()];
    input.read_exact(&mut protocol)?;
    if protocol != *LOCAL_PROTOCOL {
        return Err("incompatible local ssmcp client".into());
    }

    let (closed, disconnected) = tokio::sync::oneshot::channel();
    // Blocking stdin is owned by this pipe and only observes parent lifetime.
    std::thread::Builder::new()
        .name("ssmcp-control".into())
        .spawn(move || {
            let _ = input.read(&mut [0; 1]);
            let _ = closed.send(());
        })?;

    tokio::select! {
        result = local::serve(args) => result,
        result = shutdown() => result,
        _ = disconnected => Ok(()),
    }
}
