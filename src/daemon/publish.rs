use std::path::Path;

use tokio::io::AsyncWrite;

use crate::{
    Result, config,
    local::{self, Publish, Reply},
    proxy::Proxy,
    tunnel,
};

pub(super) async fn serve(request: Publish, reply: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
    let config = config::Config::load(Path::new(&request.config))?;
    let (destination, host) = config.host(&request.destination)?;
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
    tunnel.run(local::send(reply, &Reply::Ready(routes))).await
}
