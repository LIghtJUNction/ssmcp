use std::{env, path::PathBuf, process::ExitCode};

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) mod android;
pub(crate) mod desktop;
pub(crate) mod direct_route;
mod launch;
pub(crate) mod local;
#[cfg(target_os = "linux")]
mod mcpfs;
mod reload;
pub(crate) mod rescue;
mod route;
pub(crate) mod setup;
#[cfg(target_os = "linux")]
mod systemd;
pub(crate) mod windows_shells;

use crate::{
    CLIENT_USAGE, Result,
    config::{self, Mount, MountPlan},
    proxy::PublisherProxy,
    publisher_oauth::Browser,
    shutdown, tunnel,
};

const HELP: &str = "Publish local MCP mounts directly to the selected ssmcpd over HTTPS.
Run ssmcp rescue <relay> for zero-config foreground rescue mode (link, code, QR code, auto-mounted shells; add --init to save config).
Username is optional (ssmcp <relay>); use user@relay only when logging into multiple accounts on the same server.
Run ssmcp setup (or --interactive) for guided login, shell mounting and MCP client instructions.
Use login to save authorization without publishing; auth list shows saved identities and history.
Use logout to clear one identity, or logout --all for every local OAuth record.
Use config --help for atomic configuration edits, local discovery and generation.
Use mount list/add/set/remove and resource list/add/set/remove for persistent declarations.
Use plugin search/list/inspect/install/enable/disable/update/remove for managed .d fragments.
Use --check-config to validate the effective configuration without connecting.
Use doctor [--json] to inspect version, active config, mount count and local environment health.
--windows-shell cmd|powershell enables owner-only terminal on compatible native OAuth relays.
--windows-config-shell cmd|powershell selects a reviewed shell still enabled in persistent config.
--windows-shells-capabilities prints available Windows shell capabilities without connecting.
Put launch options before the target, --background, --check-config, local shell or mount.
-F FILE reads FILE and its sorted .d fragments. -F - reads UTF-8 TOML from stdin to EOF.
--config-toml TOML takes a complete TOML string. Prefer stdin for private settings.
Both in-memory sources resolve relative paths from the current directory, skip .d and
ssmcp.env files, and disable file watching. Maximum input size is 1 MiB.
--set KEY=VALUE overrides a top-level key or JSON pointer for this process, even on reload.
Repeat in order, e.g. --set prefix=/light --set /hosts/alice@server/server_port=8443.
Use TOML literals or plain text. Quote strings that look like numbers or booleans.
Network Fabric: publish an explicit network resource; use net help in the root MCP shell.
Network sharing defaults off. net run sets a child-process proxy; it does not isolate arbitrary applications.
On first connection, verify and accept the displayed TLS public-key fingerprint.
Device-code login uses a signed-in phone or computer; no callback port is required.
Use --device-code to require it, --mobile to ask the SSMCP Android app for confirmation, or --browser for a local browser callback.
Older OAuth servers use browser authorization. A .local host can use a private lan_token_file and ca_file instead.
Unknown or changed server identities are blocked before HTTP or credentials.
Use ssmcp trust list/add/remove to manage exact host:port identities.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
Mounts reload automatically when the main TOML file or its .d fragments change.
Use shell COMMAND to operate the local file tree without logging in or publishing.
Use serve [--listen ADDR] [--unix PATH] [--unix-mode MODE] [--token-env NAME] [--target ALIAS] to serve local MCP mounts directly without a relay (or configure [local] in config.toml).
On Linux, mount DIRECTORY exposes the same file tree through mcpfs/FUSE.
Use --remote URL --token-env NAME for a remote consumer connection.
[mcpfs] directory mounts the publishing file tree automatically.
With multiple background destinations, set [mcpfs] target to select their route set.
Environment: ssmcp.env beside config.toml, or /etc/ssmcp/ssmcp.env for the system service.
--background requires an already trusted server and saved authorization; it never asks for trust.
It connects to target or every entry in targets from [background] in one process.
ssmcp@.service instances publish the alias or user@host specified by the instance name.
";
const MISSING_BACKGROUND_TARGET: &str =
    "set target or targets in the [background] table to run the service";

fn usage() -> ExitCode {
    eprintln!("{CLIENT_USAGE}");
    ExitCode::from(2)
}

/// Publish MCP resources from this machine to the requested daemon.
pub async fn run() -> Result<ExitCode> {
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    if let Some(name) = env::args_os().next().and_then(|name| {
        std::path::Path::new(&name)
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
    }) {
        if name == "sudo" {
            return android::shell::sudo(env::args().skip(1).collect());
        }
        if name == "su" {
            return android::shell::su(env::args().skip(1).collect());
        }
    }
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [command, rest @ ..] = args.as_slice()
        && command == "update"
    {
        crate::update::run("ssmcp", rest)?;
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(args.as_slice(), [flag] if flag == "--windows-shells-capabilities") {
        println!("{}", windows_shells::capabilities());
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "linux")]
    if matches!(
        args.first().and_then(|arg| arg.to_str()),
        Some("invoke" | "search")
    ) {
        return ::mcpfs::run_helper(&args)
            .map(|success| {
                if success {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            })
            .map_err(|error| format!("{error:#}").into());
    }
    if let [command, rest @ ..] = args.as_slice()
        && command == "trust"
    {
        return crate::server_trust::command(rest);
    }
    #[cfg(target_os = "android")]
    if let [command, path, rest @ ..] = args.as_slice()
        && command == "--android-media-scan"
    {
        use std::path::Path;
        let old = match rest {
            [] => None,
            [flag, previous] if flag == "--moved-from" => Some(Path::new(previous)),
            _ => return Err("usage: ssmcp --android-media-scan FILE [--moved-from OLD]".into()),
        };
        config::native::media::scan(Path::new(path), old)?;
        return Ok(ExitCode::SUCCESS);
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
        if command == "--android-app" && rest.is_empty() {
            return Ok(if android::app_action(&PathBuf::from(state)).await {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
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
        if command == "--android-status" && rest.is_empty() {
            println!(
                "{}",
                android::Status::new(PathBuf::from(module), PathBuf::from(state)).read()
            );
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
    let (launch, args) = match launch::Launch::parse(&args) {
        Ok(value) => value,
        Err(error) => {
            let code = usage();
            eprintln!("ssmcp: {error}");
            return Ok(code);
        }
    };
    if !launch.windows_shells.is_empty() {
        let (target, browser) = windows_shells::foreground(args)?;
        windows_shells::check_local(&launch.windows_shells)?;
        let selected = launch.windows_shells.clone();
        let configured = launch.config_windows_shells;
        if configured {
            launch.persistent()?;
        }
        let meter_owner_profile = launch.meter_owner_profile.clone();
        if meter_owner_profile.is_some() && !matches!(browser, Browser::DeviceCode) {
            return Err("Meter owner-terminal publishing requires --device-code".into());
        }
        let (config, _) = launch.load(true)?;
        if configured {
            windows_shells::check_config(config.windows_terminal, &selected)?;
        }
        return Box::pin(publish_plan(
            &config,
            target,
            Some(browser),
            None,
            &selected,
            meter_owner_profile.as_deref(),
            None,
        ))
        .await;
    }
    if launch.meter_owner_profile.is_some()
        && !matches!(args, [route, operation, ..] if route == "route" && (operation == "login" || operation == "terminal"))
    {
        return Err("--meter-owner-profile is only valid for foreground Windows terminal publishing or explicit route login/terminal".into());
    }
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

    if let [command, rest @ ..] = args {
        if command == "doctor" {
            return run_doctor(rest, launch);
        }
        if command == "plugin" {
            return config::plugin::command(rest, launch.persistent()?);
        }
        if command == "mount" && config::commands::is_mount_command(rest) {
            let file = if matches!(rest, [flag] if flag == "--help" || flag == "-h") {
                None
            } else {
                launch.persistent()?
            };
            return config::commands::manage("mount", rest, file);
        }
        if command == "resource" {
            if let Some(args) = config::commands::live_ls_args(rest) {
                return filesystem_command("shell", &args?, launch).await;
            }
            let file =
                if rest.is_empty() || matches!(rest, [flag] if flag == "--help" || flag == "-h") {
                    None
                } else {
                    launch.persistent()?
                };
            return config::commands::manage("resource", rest, file);
        }
        if command == "serve" {
            return local::command(rest, launch).await;
        }
        if command == "shell" || command == "mount" {
            return filesystem_command(command.to_str().expect("known command"), rest, launch)
                .await;
        }
        if command == "route" || command == "transfer" {
            let meter_owner_profile = launch.meter_owner_profile.clone();
            let (config, _) = launch.load(false)?;
            return Box::pin(route::run(
                &config,
                rest,
                command == "transfer",
                meter_owner_profile.as_deref(),
            ))
            .await;
        }
        if command == "rescue" {
            return Box::pin(rescue::run(rest, launch.persistent()?)).await;
        }
        if command == "setup" || command == "--interactive" {
            return Box::pin(setup::run(rest, launch.persistent()?)).await;
        }
        if command == "config" {
            return config::commands::command(rest, launch.persistent()?);
        }
        if command == "auth" {
            return crate::publisher_oauth::accounts::command(rest, launch.persistent()?).await;
        }
        if command == "login" || command == "logout" {
            return crate::publisher_oauth::accounts::command(args, launch.persistent()?).await;
        }
    }

    #[cfg(target_os = "linux")]
    if args == [std::ffi::OsString::from("--system-config-snapshot")]
        && launch.persistent()?.is_none()
    {
        config::system::prepare()?;
        return Ok(ExitCode::SUCCESS);
    }

    #[cfg(target_os = "linux")]
    if let [flag, instance @ ..] = args
        && flag == "--system-background"
    {
        if launch.persistent()?.is_some() {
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
        let snapshot = config::system::read()?;
        let config = config::Config::load_snapshot(
            std::path::Path::new(config::SYSTEM_PATH),
            &snapshot,
            config::environment::Environment::default(),
        )?;
        return match target {
            Some(target) => publish(&config, target, None, None).await,
            None => background(config, None).await,
        };
    }

    if args == [std::ffi::OsString::from("--check-config")] {
        launch.check()?;
        return Ok(ExitCode::SUCCESS);
    }

    let (target, browser) = match args {
        [flag] if flag == "--background" => (None, None),
        [flag, target] if flag == "--background" => (Some(target), None),
        [flag, target] if flag == "--device-code" => (Some(target), Some(Browser::DeviceCode)),
        [flag, target] if flag == "--mobile" => (Some(target), Some(Browser::Mobile)),
        [flag, target] if flag == "--browser" => (Some(target), Some(Browser::Local)),
        [target, flag] if flag == "--device-code" => (Some(target), Some(Browser::DeviceCode)),
        [target, flag] if flag == "--mobile" => (Some(target), Some(Browser::Mobile)),
        [target, flag] if flag == "--browser" => (Some(target), Some(Browser::Local)),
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
    let (config, file) = launch.load(true)?;
    match target {
        Some(target) => {
            let result = Box::pin(publish(&config, target, browser, file)).await;
            #[cfg(target_os = "android")]
            android::flush_traffic().await;
            result
        }
        None => Box::pin(background(config, file)).await,
    }
}

async fn background(config: config::Config, file: Option<reload::ConfigFile>) -> Result<ExitCode> {
    let targets: Vec<String> = config
        .background_targets()
        .into_iter()
        .map(str::to_owned)
        .collect();
    if targets.is_empty() && config.local().is_none() {
        #[cfg(target_os = "android")]
        if env::var_os("SSMCP_ANDROID_MODULE").is_some() {
            println!("ssmcp: {MISSING_BACKGROUND_TARGET}");
            return Ok(ExitCode::SUCCESS);
        }
        return Err(MISSING_BACKGROUND_TARGET.into());
    }
    #[cfg(target_os = "android")]
    for target in &targets {
        let (destination, _) = config.host(target)?;
        let _ = android::PublisherStatus::from_env(destination.to_owned());
    }
    let config = std::sync::Arc::new(config);
    let mut publishers = tokio::task::JoinSet::new();
    if config.local().is_some() {
        let local_config = config.clone();
        let local_file = file.clone();
        publishers.spawn(async move {
            if let Err(error) = local::serve_from_config(&local_config, local_file).await {
                eprintln!("ssmcp local: {error}");
            }
        });
    }
    for target in targets {
        let config = config.clone();
        let file = file.clone();
        publishers.spawn(async move {
            let mut failures = 0u32;
            loop {
                let started = tokio::time::Instant::now();
                let result = async {
                    let (current, file) = match &file {
                        Some(file) => {
                            let path = file.path.clone();
                            let snapshot = tokio::task::spawn_blocking(move || {
                                config::sources::Snapshot::read(&path)
                            })
                            .await??;
                            let current = file.overrides.load_file(&file.path, &snapshot)?;
                            let file = reload::ConfigFile {
                                snapshot,
                                path: file.path.clone(),
                                overrides: file.overrides.clone(),
                                follow_background: file.follow_background,
                            };
                            (std::sync::Arc::new(current), Some(file))
                        }
                        None => (config.clone(), None),
                    };
                    publish_background(&current, &target, file).await
                }
                .await;
                match result {
                    Ok(_) => return,
                    Err(error) => {
                        if started.elapsed() >= std::time::Duration::from_secs(30) {
                            failures = 0;
                        }
                        let seconds = (2u64 << failures.min(4)).min(30);
                        failures = failures.saturating_add(1);
                        eprintln!("ssmcp {target}: {error}; retrying in {seconds} seconds");
                        tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                    }
                }
            }
        });
    }
    loop {
        tokio::select! {
            result = shutdown() => {
                publishers.abort_all();
                while publishers.join_next().await.is_some() {}
                #[cfg(target_os="android")]
                android::flush_traffic().await;
                result?;
                return Ok(ExitCode::SUCCESS);
            }
            result = publishers.join_next() => {
                match result {
                    Some(Ok(())) => {},
                    Some(Err(error)) => return Err(error.into()),
                    None => {
                        #[cfg(target_os="android")]
                        android::flush_traffic().await;
                        return Ok(ExitCode::SUCCESS);
                    },
                }
            }
        }
    }
}

async fn publish(
    config: &config::Config,
    target: &str,
    browser: Option<Browser>,
    file: Option<reload::ConfigFile>,
) -> Result<ExitCode> {
    publish_plan(config, target, browser, file, &[], None, None).await
}

async fn publish_background(
    config: &config::Config,
    target: &str,
    file: Option<reload::ConfigFile>,
) -> Result<ExitCode> {
    let mut shells = windows_shells::configured_shells(config.windows_terminal);
    if !shells.is_empty() {
        let (destination, host) = config.host(target)?;
        if !windows_shells::supports_target(target, destination, host) {
            shells.clear();
        } else if let Err(error) = windows_shells::check_local(&shells) {
            eprintln!(
                "ssmcp {target}: background Windows terminal unavailable ({error}); continuing without shell execution"
            );
            shells.clear();
        }
    }
    publish_plan(config, target, None, file, &shells, None, None).await
}

async fn publish_plan(
    config: &config::Config,
    target: &str,
    browser: Option<Browser>,
    file: Option<reload::ConfigFile>,
    windows_shells: &[windows_shells::Shell],
    meter_owner_profile: Option<&std::path::Path>,
    authorized: Option<crate::publisher_oauth::Session>,
) -> Result<ExitCode> {
    let (destination, host) = config.host(target)?;
    windows_shells::check_target(windows_shells, target, destination, host)?;
    let plan = config.mounts_for(destination, host)?;
    report_mount_diagnostics(&plan);
    let mounts = plan.routes;
    let (username, _) =
        config::split_destination(destination).ok_or("expected server or user@server")?;
    let user_label = username.map(|u| format!(" ({u})")).unwrap_or_default();
    let source = hostname::get()
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "local".into());
    let source = source.to_string_lossy();
    let (mut files, mut directories) = (0, 0);
    for mount in mounts.values() {
        match mount.unrestricted() {
            Mount::Native(mount) if !mount.is_directory() => files += 1,
            _ => directories += 1,
        }
    }
    let proxy = PublisherProxy::new(mounts);
    #[cfg(target_os = "android")]
    let status = android::PublisherStatus::from_env(destination.to_owned());
    let guided = authorized.is_some();
    let tunnel = tunnel::Client::new(
        destination,
        host,
        proxy.clone(),
        browser,
        meter_owner_profile,
        authorized,
    )
    .await?
    .with_owner_terminal(windows_shells)?;
    #[cfg(target_os = "linux")]
    proxy.set_mcpfs_directory(config.mcpfs_directory(destination)?);
    #[cfg(target_os = "linux")]
    let filesystem = mcpfs::Service::start(proxy.clone());
    let authority = tunnel.relay_authority().to_owned();
    #[cfg(target_os = "android")]
    let tunnel = tunnel.with_android_status(status);
    let result = tokio::select! {
        result = tunnel.run(browser, |publisher_name| {
            if guided {
                // /_users/<owner>/<device> is a shell path, never a second MCP server URL.
                let name = publisher_name.unwrap_or("default");
                eprintln!("{} https://{authority}{}   {} /_users/<owner>/{name}",
                    setup::tr("Online at", "已上线"),tunnel::MCP_ROOT,setup::tr("Device", "设备"));
                return;
            }
            let endpoint = match publisher_name {
                Some(name) => tunnel::endpoint(&format!("{}/{name}", tunnel::PUBLISHERS_DIR)),
                None => tunnel::endpoint("/"),
            };
            eprintln!(
                "{source} -> https://{authority}{endpoint}{user_label} | \
                 Files {files} · Directories {directories}"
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
    filesystem.shutdown().await;
    #[cfg(target_os = "linux")]
    if let Err(error) = &result
        && error.is::<tunnel::PublisherConflict>()
    {
        return Err(systemd::explain_conflict(destination, error.as_ref()).await);
    }
    if let Err(error) = &result
        && error.is::<crate::publisher_oauth::accounts::LoggedOut>()
    {
        eprintln!("ssmcp {destination}: {error}");
        return Ok(ExitCode::SUCCESS);
    }
    result?;
    Ok(ExitCode::SUCCESS)
}

fn report_mount_diagnostics(plan: &MountPlan) {
    for message in plan.notices.iter().chain(&plan.conflicts) {
        eprintln!("ssmcp: {message}");
    }
}

/// Offline and online access use the same file operations as the MCP shell.
async fn filesystem_command(
    command: &str,
    args: &[std::ffi::OsString],
    launch: launch::Launch,
) -> Result<ExitCode> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        if command == "mount" {
            println!(
                "Usage: ssmcp mount DIRECTORY [--target ALIAS | --remote URL --token-env NAME]\n\nExpose a local or remote filesystem tree through FUSE on Linux."
            );
        } else {
            println!(
                "Usage: ssmcp shell [--target ALIAS | --remote URL --token-env NAME] COMMAND\n\nOperate a local or remote filesystem tree. Use shell help for filesystem commands."
            );
        }
        println!("Put launch options such as -F FILE before {command}.");
        return Ok(ExitCode::SUCCESS);
    }
    let values: Vec<&str> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("arguments must be UTF-8"))
        .collect::<std::result::Result<_, _>>()?;
    let mut index = 0;
    let directory = if command == "mount" {
        let value = *values.first().ok_or(
            "usage: ssmcp mount DIRECTORY [--target ALIAS | --remote URL --token-env NAME]",
        )?;
        index = 1;
        Some(PathBuf::from(value))
    } else {
        None
    };
    let mut target = None;
    let mut remote = None;
    let mut token_env = None;
    while let Some(option) = values.get(index) {
        let slot = match *option {
            "--target" => &mut target,
            "--remote" => &mut remote,
            "--token-env" => &mut token_env,
            "--" => {
                index += 1;
                break;
            }
            _ => break,
        };
        if slot.is_some() {
            return Err(format!("duplicate option {option}").into());
        }
        *slot = Some(*values.get(index + 1).ok_or("option needs a value")?);
        index += 2;
    }
    if remote.is_some() && target.is_some() {
        return Err("--target and --remote are mutually exclusive".into());
    }
    if remote.is_none() && token_env.is_some() {
        return Err("--token-env requires --remote".into());
    }
    let operation = values[index..].join(" ");
    if directory.is_some() && !operation.is_empty() {
        return Err("unexpected mount arguments".into());
    }
    if directory.is_none() && operation.is_empty() {
        return Err(
            "usage: ssmcp shell [--target ALIAS | --remote URL --token-env NAME] COMMAND".into(),
        );
    }
    if let Some(endpoint) = remote {
        if launch.temporary() {
            return Err("temporary configuration is local and cannot be used with --remote".into());
        }
        let token_env =
            token_env.ok_or("--remote requires --token-env NAME for a consumer credential")?;
        #[cfg(target_os = "linux")]
        {
            if let Some(directory) = directory {
                let mounted = mcpfs::mount_remote(&directory, endpoint, token_env).await?;
                eprintln!(
                    "ssmcp: mounted {endpoint} at {}",
                    mounted.directory().display()
                );
                shutdown().await?;
                mounted.shutdown().await;
                return Ok(ExitCode::SUCCESS);
            }
            return print_filesystem_result(
                mcpfs::remote_command(endpoint, token_env, &operation).await?,
            );
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (endpoint, token_env);
            return Err("remote shell and FUSE mounting currently require Linux".into());
        }
    }
    let (config, _file) = launch.load(false)?;
    let plan = config.local_mounts(target)?;
    report_mount_diagnostics(&plan);
    if !plan.conflicts.is_empty() {
        return Err("mount conflicts must be corrected before opening the filesystem".into());
    }
    let proxy = PublisherProxy::new(plan.routes);
    if let Some(directory) = directory {
        #[cfg(target_os = "linux")]
        {
            let mounted = mcpfs::mount_local(&directory, proxy.clone()).await?;
            eprintln!(
                "ssmcp: mounted local files at {}",
                mounted.directory().display()
            );
            let result = tokio::select! {
                result=shutdown()=>result,
                result=watch_local_files(_file,target.map(str::to_owned),proxy)=>result,
            };
            mounted.shutdown().await;
            result?;
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = directory;
            return Err("FUSE mounting currently requires Linux".into());
        }
    }
    print_filesystem_result(proxy.filesystem(&operation).await?)
}

fn print_filesystem_result(result: serde_json::Value) -> Result<ExitCode> {
    let failed = result["isError"] == true;
    println!("{}", result.get("structuredContent").unwrap_or(&result));
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn watch_local_files(
    file: Option<reload::ConfigFile>,
    target: Option<String>,
    proxy: std::sync::Arc<PublisherProxy>,
) -> Result<()> {
    let Some(mut file) = file else {
        return std::future::pending().await;
    };
    let mut poll = tokio::time::interval(std::time::Duration::from_secs(2));
    loop {
        poll.tick().await;
        let path_for_read = file.path.clone();
        let candidate =
            tokio::task::spawn_blocking(move || config::sources::Snapshot::read(&path_for_read))
                .await?;
        let candidate = match candidate {
            Ok(value) => value,
            Err(error) => {
                eprintln!("ssmcp: configuration reload: {error}");
                continue;
            }
        };
        if candidate == file.snapshot {
            continue;
        }
        let updated = file
            .overrides
            .load_file(&file.path, &candidate)
            .and_then(|config| config.local_mounts(target.as_deref()));
        match updated {
            Ok(plan) if plan.conflicts.is_empty() => {
                proxy.replace_mounts(plan.routes);
                file.snapshot = candidate;
            }
            Ok(plan) => report_mount_diagnostics(&plan),
            Err(error) => eprintln!("ssmcp: configuration reload: {error}"),
        }
    }
}

fn run_doctor(rest: &[std::ffi::OsString], launch: launch::Launch) -> Result<ExitCode> {
    let mut json_output = false;
    for arg in rest {
        if arg == "--json" {
            json_output = true;
        } else if arg == "-h" || arg == "--help" {
            println!(
                "Usage: ssmcp [-F FILE] doctor [--json]\n\nCheck local SSMCP version, platform, configuration validity and mount summary."
            );
            return Ok(ExitCode::SUCCESS);
        } else {
            return Err("usage: ssmcp [-F FILE] doctor [--json]".into());
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let config_path = match launch.persistent().ok().flatten() {
        Some(path) => path.to_path_buf(),
        None => config::default_path()?,
    };
    let config_exists = config_path.exists();
    let (config_ok, mounts_count, conflicts_count, background_targets, config_error) =
        match launch.load(true) {
            Ok((cfg, _)) => {
                let targets: Vec<String> = cfg
                    .background_targets()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                let (mounts_count, conflicts_count) = cfg
                    .local_mounts(None)
                    .map(|plan| (plan.routes.len(), plan.conflicts.len()))
                    .unwrap_or((0, 0));
                (true, mounts_count, conflicts_count, targets, None)
            }
            Err(err) => (false, 0, 0, Vec::new(), Some(err.to_string())),
        };
    if json_output {
        let report = serde_json::json!({
            "version": version,
            "platform": platform,
            "config_path": config_path.display().to_string(),
            "config_exists": config_exists,
            "config_valid": config_ok,
            "mounts_count": mounts_count,
            "conflicts_count": conflicts_count,
            "background_targets": background_targets,
            "config_error": config_error,
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("ssmcp doctor");
        println!("  version:      {version}");
        println!("  platform:     {platform}");
        println!(
            "  config:       {} ({})",
            config_path.display(),
            if config_exists { "found" } else { "not found" }
        );
        if config_ok {
            println!("  config_check: OK ({mounts_count} mount(s), {conflicts_count} conflict(s))");
            if conflicts_count > 0 {
                println!("  hint:         resolve mount conflicts via `ssmcp config validate`");
            }
            if !background_targets.is_empty() {
                println!("  targets:      {}", background_targets.join(", "));
            }
        } else {
            println!(
                "  config_check: ERROR ({})",
                config_error.as_deref().unwrap_or("unknown error")
            );
            println!("  hint:         run `ssmcp setup` or `ssmcp config validate`");
        }
    }
    Ok(if config_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
