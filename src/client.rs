use std::{env, process::ExitCode};

use crate::{
    CLIENT_USAGE, Result,
    local::{self, Publish, Reply},
    shutdown,
};

const HELP: &str = "Connect to an independently running local ssmcpd publish process.
Config: $XDG_CONFIG_HOME/ssmcp/config.toml or ~/.config/ssmcp/config.toml
";

/// Request a publish session from the running local daemon.
pub async fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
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

    let request = Publish::from_args(&args)?;
    let mut stream = local::connect().await.map_err(|error| {
        format!("cannot connect to local ssmcpd: {error}. Start it with ssmcpd publish")
    })?;
    tokio::select! {
        result = async {
            local::send(&mut stream, &request).await?;
            loop {
                match local::receive(&mut stream).await {
                    Ok(Reply::Ready(routes)) => {
                        for route in routes {
                            eprintln!("{route}");
                        }
                    }
                    Ok(Reply::Error(error)) => return Err(error.into()),
                    Err(error) => return Err(format!("local ssmcpd connection ended: {error}").into()),
                }
            }
        } => result,
        result = shutdown() => {
            result?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
