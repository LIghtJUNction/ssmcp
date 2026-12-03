mod publish;

use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read},
    net::SocketAddr,
    path::PathBuf,
};

use serde::Deserialize;

use crate::{
    LOCAL_PROTOCOL, PUBLISH_COMMAND, Result, shutdown,
    tunnel::{Credentials, Server},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    token_key_env: String,
}

/// Serve the account homepage, MCP endpoints, and tunnels from one HTTPS listener.
pub async fn run() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == PUBLISH_COMMAND) {
        args.next();
        return serve_publisher(args.collect()).await;
    }
    let args: Vec<_> = args.collect();
    let (path, command) = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "-F" => (PathBuf::from(path), rest),
        args => (PathBuf::from(DEFAULT_CONFIG), args),
    };
    let issue = match command {
        [] => None,
        [verb, username] if verb == "token" => Some(username),
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE] [token USER]\n\nServe MCP over HTTPS or issue an account token. Default config: {DEFAULT_CONFIG}"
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
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}

async fn serve_publisher(args: Vec<OsString>) -> Result<()> {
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
        result = publish::serve(args) => result,
        result = shutdown() => result,
        _ = disconnected => Ok(()),
    }
}
