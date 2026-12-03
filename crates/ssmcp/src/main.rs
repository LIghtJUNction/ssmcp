mod config;
mod proxy;

use std::{
    env,
    ffi::OsStr,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::{ExitCode, Stdio},
};
use tokio::{net::TcpListener, process::Command};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HELP: &str = "Usage: ssmcp [-F FILE] [user@server | alias]

Mount local MCP endpoints on loopback, or forward them to an SSH server.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ssmcp: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("ssmcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    let config_path = if args.peek().is_some_and(|arg| arg == "-F") {
        args.next();
        PathBuf::from(args.next().ok_or("-F requires a config path")?)
    } else {
        config::default_path()?
    };
    let target = args.next();
    let target = target
        .as_deref()
        .map(|target: &OsStr| target.to_str().ok_or("SSH destination must be UTF-8"))
        .transpose()?;
    if target.is_some_and(|target| target.starts_with('-')) || args.next().is_some() {
        return Err("usage: ssmcp [-F FILE] [user@server | alias]".into());
    }

    let config = config::Config::load(&config_path)?;
    let (destination, port, mounts) = if let Some(target) = target {
        let (destination, host) = config.host(target)?;
        (Some(destination), host.port, &host.mounts)
    } else {
        let local = config.local()?;
        (None, local.port, &local.mounts)
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let local_port = if destination.is_some() { 0 } else { port };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local_port)).await?;
    let local_address = listener.local_addr()?;
    if mounts.values().any(|uri| {
        uri.host() == Some("127.0.0.1") && uri.port_u16().unwrap_or(80) == local_address.port()
    }) {
        return Err("a mount points back at the SSMCP listener".into());
    }

    let serve = proxy::serve(listener, address, mounts.clone());
    let Some(destination) = destination else {
        print_mounts(None, address, mounts);
        return tokio::select! {
            result = serve => result,
            result = shutdown() => result,
        };
    };

    // OpenSSH takes a bare IPv6 address in user@host form.
    let ssh_destination = destination.replace(['[', ']'], "");
    let mut ssh = Command::new("ssh")
        .args([
            "-nNT",
            "-S",
            "none",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ForkAfterAuthentication=no",
            "-o",
            "PermitLocalCommand=no",
            "-R",
            &format!("{address}:{local_address}"),
            "--",
            &ssh_destination,
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot start OpenSSH: {error}"))?;
    print_mounts(Some(destination), address, mounts);

    tokio::select! {
        result = serve => result,
        status = ssh.wait() => {
            let status = status?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("ssh exited with {status}").into())
            }
        }
        result = shutdown() => {
            ssh.kill().await?;
            result
        }
    }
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

async fn shutdown() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {},
            _ = hangup.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
