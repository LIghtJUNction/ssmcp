use std::{env, path::PathBuf, process::ExitCode};

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) mod android;
mod reload;
#[cfg(target_os = "linux")]
mod systemd;

use crate::{
    CLIENT_USAGE, Result,
    config::{self, Mount, MountPlan},
    proxy::PublisherProxy,
    publisher_oauth::Browser,
    shutdown, tunnel,
};

const HELP: &str = "Publish local MCP mounts directly to the selected ssmcpd over HTTPS.
On first connection, verify and accept the displayed TLS public-key fingerprint.
OAuth hosts authorize publishing in your browser. A .local host can use a private lan_token_file and ca_file instead.
Unknown or changed server identities are blocked before HTTP or credentials.
Use ssmcp trust list/add/remove to manage exact host:port identities.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
Mounts reload automatically when the publisher's TOML file changes.
Environment: ssmcp.env beside config.toml, or /etc/ssmcp/ssmcp.env for the system service.
--background requires an already trusted server and saved authorization; it never asks for trust.
It defaults to the target from [background].
ssmcp@.service instances publish the alias or user@host specified by the instance name.
";
const MISSING_BACKGROUND_TARGET: &str = "set target in the [background] table to run the service";

fn usage() -> ExitCode {
    eprintln!("{CLIENT_USAGE}");
    ExitCode::from(2)
}

/// Publish MCP resources from this machine to the requested daemon.
pub async fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [command, rest @ ..] = args.as_slice()
        && command == "trust"
    {
        return crate::server_trust::command(rest);
    }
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
        if command == "--android-start" && rest.is_empty() {
            android::start(
                &PathBuf::from(module),
                &PathBuf::from(state),
                Browser::Terminal,
            )
            .await?;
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
    if let [command, rest @ ..] = args.as_slice()
        && command == "config"
    {
        return match rest {
            [action, scope @ ..] => config::editor::run(action, scope),
            [] => Ok(config::editor::usage()),
        };
    }
    let (path, args) = match args.as_slice() {
        [flag, file, rest @ ..] if flag == "-F" => (Some(PathBuf::from(file)), rest),
        args => (None, args),
    };
    match args {
        [flag] if flag == "-h" || flag == "--help" => {
            println!("{CLIENT_USAGE}\n\n{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("ssmcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        [] => return Ok(usage()),
        _ => {}
    }

    #[cfg(target_os = "linux")]
    if let [flag, instance @ ..] = args
        && flag == "--system-background"
    {
        if path.is_some() {
            return Ok(usage());
        }
        let target = match instance {
            [] => None,
            [target] => match target
                .to_str()
                .filter(|target| !target.is_empty() && !target.starts_with('-'))
            {
                Some(target) => Some(target),
                None => return Ok(usage()),
            },
            _ => return Ok(usage()),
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
            None => config
                .background_target()
                .ok_or(MISSING_BACKGROUND_TARGET)?,
        };
        return publish(&config, target, None, None).await;
    }

    let (target, browser) = match args {
        [flag] if flag == "--background" => (None, None),
        [flag, target] if flag == "--background" => (Some(target), None),
        [target] => (Some(target), Some(Browser::Terminal)),
        _ => return Ok(usage()),
    };
    let target = match target {
        Some(target) => match target
            .to_str()
            .filter(|target| !target.is_empty() && !target.starts_with('-'))
        {
            Some(target) => Some(target),
            None => return Ok(usage()),
        },
        None => None,
    };
    let (path, contents) = config::read_config(path.as_deref())?;
    let config = config::Config::load_file_contents(&path, &contents)?;
    let follow_background = target.is_none();
    let target = match target {
        Some(target) => target,
        None => match config.background_target() {
            Some(target) => target,
            #[cfg(target_os = "android")]
            None if env::var_os("SSMCP_ANDROID_MODULE").is_some() => {
                println!("ssmcp: {MISSING_BACKGROUND_TARGET}");
                return Ok(ExitCode::SUCCESS);
            }
            None => return Err(MISSING_BACKGROUND_TARGET.into()),
        },
    };
    publish(
        &config,
        target,
        browser,
        Some(reload::ConfigFile {
            path,
            contents,
            follow_background,
        }),
    )
    .await
}

async fn publish(
    config: &config::Config,
    target: &str,
    browser: Option<Browser>,
    file: Option<reload::ConfigFile>,
) -> Result<ExitCode> {
    let (destination, host) = config.host(target)?;
    let plan = config.mounts_for(destination, host)?;
    report_mount_diagnostics(&plan);
    let mounts = plan.routes;
    let (username, _) = destination.split_once('@').ok_or("expected user@server")?;
    let source = hostname::get()
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "local".into());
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
    let proxy = PublisherProxy::new(mounts);
    let tunnel = tunnel::Client::new(destination, host, proxy.clone(), browser).await?;
    let authority = tunnel.relay_authority().to_owned();
    #[cfg(target_os = "android")]
    let tunnel = tunnel.with_android_status(android::PublisherStatus::from_env(authority.clone()));
    let result = tokio::select! {
        result = tunnel.run(browser, |publisher_name| {
            let endpoint = match publisher_name {
                Some(name) => tunnel::endpoint(&format!("{}/{name}", tunnel::PUBLISHERS_DIR)),
                None => tunnel::endpoint("/"),
            };
            eprintln!(
                "{source} -> https://{authority}{endpoint} ({username}) | \
                 MCP {mcp} · Meta MCP {meta} · Skill {skill} · Skills {skills} · CLI2MCP {cli} · File {files} · Directory {directories}"
            );
        }) => result,
        result = async {
            if let Some(file) = file {
                file.watch(target, destination, host, &proxy).await?;
            }
            std::future::pending().await
        } => result,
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

fn report_mount_diagnostics(plan: &MountPlan) {
    for message in plan.notices.iter().chain(&plan.conflicts) {
        eprintln!("ssmcp: {message}");
    }
}
