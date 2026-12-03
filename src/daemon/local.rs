use std::{
    ffi::{OsStr, OsString},
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
};
use tokio::net::TcpListener;

use crate::{Result, config, proxy, tunnel};

pub(super) async fn serve(args: Vec<OsString>) -> Result<()> {
    let mut args = args.into_iter().peekable();
    let config_path = if args.peek().is_some_and(|arg| arg == "-F") {
        args.next();
        PathBuf::from(args.next().ok_or("-F requires a config path")?)
    } else {
        config::default_path()?
    };
    let target = args.next();
    let target = target
        .as_deref()
        .map(|target: &OsStr| target.to_str().ok_or("destination must be UTF-8"))
        .transpose()?;
    if target.is_some_and(|target| target.starts_with('-')) || args.next().is_some() {
        return Err("usage: ssmcp [-F FILE] [user@server | alias]".into());
    }

    let config = config::Config::load(&config_path)?;
    let (remote, port, mounts) = if let Some(target) = target {
        let (destination, host) = config.host(target)?;
        (Some((destination, host)), host.port, &host.mounts)
    } else {
        let local = config.local()?;
        (None, local.port, &local.mounts)
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let local_port = if remote.is_some() { 0 } else { port };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local_port)).await?;
    let local_address = listener.local_addr()?;
    if mounts.values().any(|uri| {
        uri.host() == Some("127.0.0.1") && uri.port_u16().unwrap_or(80) == local_address.port()
    }) {
        return Err("a mount points back at the SSMCP listener".into());
    }

    let serve = proxy::serve(listener, address, mounts.clone());
    if let Some((destination, host)) = remote {
        let tunnel = tunnel::Client::new(destination, host, local_address)?;
        return tokio::select! {
            result = serve => result,
            result = tunnel.run(|| print_mounts(Some(destination), address, mounts)) => result,
        };
    }

    print_mounts(None, address, mounts);
    serve.await
}

fn print_mounts(destination: Option<&str>, address: SocketAddr, mounts: &config::Mounts) {
    for path in mounts.keys() {
        if let Some(destination) = destination {
            eprintln!("{destination} http://{address}{path}");
        } else {
            eprintln!("http://{address}{path}");
        }
    }
}
