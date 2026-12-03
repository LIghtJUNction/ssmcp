mod publish;

use std::{env, fs, net::SocketAddr, path::PathBuf};

use serde::Deserialize;
use tokio::{io::AsyncReadExt, task::JoinSet, time::timeout};

use crate::{
    Result,
    local::{self, Listener as LocalListener, Reply},
    shutdown,
    tunnel::{Credentials, OAuthConfig, Server},
};

const DEFAULT_CONFIG: &str = "/etc/ssmcpd/tunnel.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Listener,
    oauth: Option<OAuthConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listener {
    listen: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    token_key_env: String,
}

/// Run the local publisher or the receiving HTTPS daemon.
pub async fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [command] if command == "publish") {
        return serve_publisher().await;
    }
    let (path, command) = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "-F" => (PathBuf::from(path), rest),
        args => (PathBuf::from(DEFAULT_CONFIG), args),
    };
    let issue = match command {
        [] => None,
        [verb, username] if verb == "token" => Some(username),
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "Usage: ssmcpd [-F FILE] [token USER]\n       ssmcpd publish\n\nServe MCP over HTTPS or issue an account token. Default receiving config: {DEFAULT_CONFIG}\nUse publish to run the local publishing daemon."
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
        config.oauth,
    )?;
    tokio::select! {
        result = server.run() => result,
        result = shutdown() => result,
    }
}

async fn serve_publisher() -> Result<()> {
    let mut listener = LocalListener::bind()?;
    let mut sessions = JoinSet::new();
    let shutdown = shutdown();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            result = &mut shutdown => return result,
            stream = listener.accept() => {
                let stream = stream?;
                sessions.spawn(async move {
                    let (mut reader, mut writer) = tokio::io::split(stream);
                    let request = match timeout(local::TIMEOUT, local::receive(&mut reader)).await {
                        Ok(Ok(request)) => request,
                        Ok(Err(error)) => {
                            let _ = local::send(&mut writer, &Reply::Error(error.to_string())).await;
                            return;
                        }
                        Err(_) => return,
                    };
                    let result = tokio::select! {
                        result = publish::serve(request, &mut writer) => result,
                        _ = reader.read_u8() => Ok(()),
                    };
                    if let Err(error) = result {
                        let _ = local::send(&mut writer, &Reply::Error(error.to_string())).await;
                    }
                });
            }
            Some(result) = sessions.join_next() => result?,
        }
    }
}
