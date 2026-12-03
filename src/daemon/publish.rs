use std::{ffi::OsString, path::PathBuf};

use crate::{CLIENT_USAGE, Result, config, proxy::Proxy, tunnel};

pub(super) async fn serve(args: Vec<OsString>) -> Result<()> {
    let mut args = args.into_iter().peekable();
    let config_path = if args.peek().is_some_and(|arg| arg == "-F") {
        args.next();
        Some(PathBuf::from(
            args.next().ok_or("-F requires a config path")?,
        ))
    } else {
        None
    };
    let target = args.next().ok_or(CLIENT_USAGE)?;
    let target = target.to_str().ok_or("destination must be UTF-8")?;
    if target.starts_with('-') || args.next().is_some() {
        return Err(CLIENT_USAGE.into());
    }
    let config_path = match config_path {
        Some(path) => path,
        None => config::default_path()?,
    };
    let config = config::Config::load(&config_path)?;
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
    tunnel
        .run(|| {
            for route in routes {
                eprintln!("{route}");
            }
        })
        .await
}
