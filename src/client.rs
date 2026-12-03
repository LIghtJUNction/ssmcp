use std::{env, path::PathBuf, process::ExitCode};

use crate::{CLIENT_USAGE, Result, config, proxy::Proxy, shutdown, tunnel};

const HELP: &str = "Publish local MCP mounts directly to the selected ssmcpd over HTTPS.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
";

/// Publish MCP resources from this machine to the requested daemon.
pub async fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "-h" || flag == "--help" => {
            println!("{CLIENT_USAGE}\n\n{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("ssmcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        [] => {
            eprintln!("{CLIENT_USAGE}");
            return Ok(ExitCode::from(2));
        }
        _ => {}
    }

    let (path, target) = match args.as_slice() {
        [flag, file, target] if flag == "-F" => (PathBuf::from(file), target),
        [target] => (config::default_path()?, target),
        _ => return Err(CLIENT_USAGE.into()),
    };
    let target = target
        .to_str()
        .filter(|target| !target.is_empty() && !target.starts_with('-'))
        .ok_or(CLIENT_USAGE)?;
    let config = config::Config::load(&path)?;
    let (destination, host) = config.host(target)?;
    let mounts = config.mounts_for(host)?;
    let (username, hostname) = destination.split_once('@').ok_or("expected user@server")?;
    let source = hostname::get()
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "local".into());
    let authority = if host.server_port == 443 {
        hostname.to_owned()
    } else {
        format!("{hostname}:{}", host.server_port)
    };
    let source = source.to_string_lossy();
    let routes: Vec<_> = mounts
        .iter()
        .map(|(path, mount)| {
            format!(
                "{source} resource {} -> https://{authority}{} ({username})",
                mount.resource,
                tunnel::endpoint(path)
            )
        })
        .collect();
    let tunnel = tunnel::Client::new(destination, host, Proxy::new(mounts))?;
    tokio::select! {
        result = tunnel.run(|| {
            for route in routes {
                eprintln!("{route}");
            }
        }) => result?,
        result = shutdown() => result?,
    }
    Ok(ExitCode::SUCCESS)
}
