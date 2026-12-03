use std::{
    env,
    process::{ExitCode, Stdio},
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

use crate::{CLIENT_USAGE, LOCAL_PROTOCOL, PUBLISH_COMMAND, Result, shutdown};

const HELP: &str = "Forward local MCP endpoints over HTTPS to the selected host.
Place ssmcp and ssmcpd in the same directory.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
";

/// Start and connect to the local daemon for the lifetime of the CLI invocation.
pub async fn run() -> Result<ExitCode> {
    let mut args = env::args_os().skip(1).peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            println!("{CLIENT_USAGE}\n\n{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        Some("-V" | "--version") => {
            println!("ssmcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        None => {
            eprintln!("{CLIENT_USAGE}");
            return Ok(ExitCode::from(2));
        }
        _ => {}
    }

    let executable =
        env::current_exe()?.with_file_name(format!("ssmcpd{}", env::consts::EXE_SUFFIX));
    let mut daemon = Command::new(&executable)
        .arg(PUBLISH_COMMAND)
        .args(args)
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            format!(
                "cannot start local ssmcpd at {}: {error}",
                executable.display()
            )
        })?;
    let mut control = daemon
        .stdin
        .take()
        .ok_or("local daemon control pipe unavailable")?;
    control.write_all(LOCAL_PROTOCOL).await?;

    tokio::select! {
        status = daemon.wait() => {
            let status = status?;
            let code = status.code().and_then(|code| u8::try_from(code).ok());
            Ok(code.map_or(ExitCode::FAILURE, ExitCode::from))
        }
        result = shutdown() => {
            drop(control);
            match timeout(Duration::from_secs(5), daemon.wait()).await {
                Ok(status) => { status?; }
                Err(_) => daemon.kill().await?,
            }
            result?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
