use std::{env, path::PathBuf, process::ExitCode};

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) mod android;
#[cfg(target_os = "linux")]
mod systemd;

use crate::{
    CLIENT_USAGE, Result,
    config::{self, Mount},
    proxy::Proxy,
    shutdown, tunnel,
};

const HELP: &str = "Publish local MCP mounts directly to the selected ssmcpd over HTTPS.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
Environment: ssmcp.env beside config.toml, or /etc/ssmcp/ssmcp.env for the system service.
--background publishes the target from [background] for the systemd service.
ssmcp@.service instances publish the alias or user@host specified by the instance name.
";

/// Publish MCP resources from this machine to the requested daemon.
pub async fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(target_os = "android")]
    if let [command, path] = args.as_slice()
        && command == "--android-log"
    {
        android::rotate_log(
            std::path::Path::new(path),
            std::io::stdin().lock(),
            256 * 1024,
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "android")]
    if let [command, config, defaults] = args.as_slice()
        && command == "--android-upgrade-config"
    {
        android::upgrade_config(&PathBuf::from(config), &PathBuf::from(defaults))?;
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "android")]
    if let [command, module, state, rest @ ..] = args.as_slice() {
        if command == "--android-menu" && rest.is_empty() {
            android::menu(PathBuf::from(module), PathBuf::from(state)).await?;
            return Ok(ExitCode::SUCCESS);
        }
        if command == "--android-state"
            && let [status] = rest
        {
            android::Status::new(PathBuf::from(module), PathBuf::from(state))
                .update(status.to_str().ok_or("invalid Android status")?, None)?;
            return Ok(ExitCode::SUCCESS);
        }
    }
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
    if let [flag, instance @ ..] = args.as_slice()
        && flag == "--system-background"
    {
        let target = match instance {
            [] => None,
            [target] => Some(target.to_str().ok_or(CLIENT_USAGE)?),
            _ => return Err(CLIENT_USAGE.into()),
        };
        let credentials =
            env::var_os("CREDENTIALS_DIRECTORY").ok_or("missing systemd credentials directory")?;
        let contents = std::fs::read_to_string(PathBuf::from(credentials).join("config.toml"))?;
        let config = config::Config::load_contents(
            std::path::Path::new(config::SYSTEM_PATH),
            &contents,
            config::environment::Environment::default(),
        )?;
        let target = match target {
            Some(target) => target,
            None => config.background_target()?,
        };
        return publish(&config, target).await;
    }

    if let Some((path, target)) = match args.as_slice() {
        [verb, target] if verb == "login" => Some((None, target)),
        [flag, file, verb, target] if flag == "-F" && verb == "login" => {
            Some((Some(PathBuf::from(file)), target))
        }
        _ => None,
    } {
        let (destination, host) =
            config::Config::login_host(path.as_deref(), target.to_str().ok_or(CLIENT_USAGE)?)?;
        crate::publisher_oauth::Session::new(&destination, &host)?
            .login()
            .await?;
        eprintln!("Publisher authorization saved for {destination}.");
        return Ok(ExitCode::SUCCESS);
    }

    let (path, target) = match args.as_slice() {
        [flag, file, target] if flag == "-F" => (Some(PathBuf::from(file)), target),
        [target] => (None, target),
        _ => return Err(CLIENT_USAGE.into()),
    };
    let target = target
        .to_str()
        .filter(|target| {
            *target == "--background" || (!target.is_empty() && !target.starts_with('-'))
        })
        .ok_or(CLIENT_USAGE)?;
    let config = config::Config::load(path.as_deref())?;
    let target = if target == "--background" {
        config.background_target()?
    } else {
        target
    };
    publish(&config, target).await
}

async fn publish(config: &config::Config, target: &str) -> Result<ExitCode> {
    let (destination, host) = config.host(target)?;
    let plan = config.mounts_for(destination, host)?;
    for notice in plan.notices {
        eprintln!("ssmcp: {notice}");
    }
    for conflict in plan.conflicts {
        eprintln!("ssmcp: {conflict}");
    }
    let mounts = plan.routes;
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
    let (mut mcp, mut meta, mut skill, mut skills, mut cli) = (0, 0, 0, 0, 0);
    let (mut files, mut directories) = (0, 0);
    for mount in mounts.values() {
        match mount {
            Mount::Http { .. } | Mount::Stdio(_) | Mount::Imported(_) => mcp += 1,
            Mount::Meta => meta += 1,
            Mount::Skill(_) => skill += 1,
            Mount::Skills => skills += 1,
            Mount::Cli { .. } => cli += 1,
            Mount::Native(mount) if mount.is_directory() => directories += 1,
            Mount::Native(_) => files += 1,
        }
    }
    let endpoint = host.publisher.as_deref().map_or_else(
        || tunnel::endpoint("/"),
        |publisher| tunnel::endpoint(&format!("{}/{publisher}", tunnel::PUBLISHERS_DIR)),
    );
    let tunnel = tunnel::Client::new(
        destination,
        host,
        Proxy::new(mounts, host.publisher.as_deref()),
    )?;
    #[cfg(target_os = "android")]
    let tunnel = tunnel.with_android_status(android::PublisherStatus::from_env(authority.clone()));
    let result = tokio::select! {
        result = tunnel.run(|| {
            eprintln!(
                "{source} -> https://{authority}{endpoint} ({username}) | \
                 MCP {mcp} · Meta MCP {meta} · Skill {skill} · Skills {skills} · CLI2MCP {cli} · File {files} · Directory {directories}"
            );
        }) => result,
        result = shutdown() => result,
    };
    #[cfg(target_os = "linux")]
    if let Err(error) = &result
        && error.is::<tunnel::PublisherConflict>()
    {
        return Err(systemd::explain_conflict(destination, error.as_ref()).await);
    }
    result?;
    Ok(ExitCode::SUCCESS)
}
