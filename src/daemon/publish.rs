use std::{
    ffi::OsString,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
};
use tokio::net::TcpListener;

use crate::{CLIENT_USAGE, Result, config, proxy, tunnel};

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
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, host.port));
    let mounts = config.mounts_for(host)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let local_address = listener.local_addr()?;
    if mounts.values().any(|mount| {
        matches!(mount, config::Mount::Http { uri, .. }
            if uri.host() == Some("127.0.0.1") && uri.port_u16().unwrap_or(80) == local_address.port())
    }) {
        return Err("a mount points back at the SSMCP listener".into());
    }

    let paths: Vec<_> = mounts.keys().cloned().collect();
    let serve = proxy::serve(listener, address, mounts);
    let tunnel = tunnel::Client::new(destination, host, local_address)?;
    let ready = || {
        for path in &paths {
            eprintln!("{destination} http://{address}{path}");
        }
    };
    tokio::select! {
        result = serve => result,
        result = tunnel.run(ready) => result,
    }
}
