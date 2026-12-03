use std::{env, path::PathBuf, process::ExitCode};

use crate::{CLIENT_USAGE, Result, config, proxy::Proxy, shutdown, tunnel};

const HELP: &str = "Publish local MCP mounts directly to the selected ssmcpd over HTTPS.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
--background publishes the target from [background] for the systemd service.
";

/// Publish MCP resources from this machine to the requested daemon.
pub async fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(target_os = "linux")]
    if let [command, action, scope @ ..] = args.as_slice()
        && command == "config"
    {
        config::editor::run(action, scope)?;
        return Ok(ExitCode::SUCCESS);
    }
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

    #[cfg(target_os = "linux")]
    if args == ["--system-background"] {
        let credentials =
            env::var_os("CREDENTIALS_DIRECTORY").ok_or("missing systemd credentials directory")?;
        let contents = std::fs::read_to_string(PathBuf::from(credentials).join("config.toml"))?;
        let config =
            config::Config::load_contents(std::path::Path::new(config::SYSTEM_PATH), &contents)?;
        return publish(&config, config.background_target()?).await;
    }

    if let Some((path, target)) = match args.as_slice() {
        [verb, target] if verb == "login" => Some((config::default_path()?, target)),
        [flag, file, verb, target] if flag == "-F" && verb == "login" => {
            Some((PathBuf::from(file), target))
        }
        _ => None,
    } {
        let config = config::Config::load(&path)?;
        let (destination, host) = config.host(target.to_str().ok_or(CLIENT_USAGE)?)?;
        if host.token_env.is_some() {
            return Err("remove token_env from this host profile to use OAuth".into());
        }
        crate::publisher_oauth::Session::new(destination, host)?
            .login()
            .await?;
        eprintln!("Publisher authorization saved for {destination}.");
        return Ok(ExitCode::SUCCESS);
    }

    let (path, target) = match args.as_slice() {
        [flag, file, target] if flag == "-F" => (PathBuf::from(file), target),
        [target] => (config::default_path()?, target),
        _ => return Err(CLIENT_USAGE.into()),
    };
    let target = target
        .to_str()
        .filter(|target| {
            *target == "--background" || (!target.is_empty() && !target.starts_with('-'))
        })
        .ok_or(CLIENT_USAGE)?;
    let config = config::Config::load(&path)?;
    let target = if target == "--background" {
        config.background_target()?
    } else {
        target
    };
    publish(&config, target).await
}

async fn publish(config: &config::Config, target: &str) -> Result<ExitCode> {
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
