//! Core implementation shared by the SSMCP forwarding commands.

mod config;
mod network;
mod proxy;
mod publisher_oauth;
mod server_trust;
mod shell_program;
mod tunnel;
mod update;
mod virtual_layout;
mod wait_event;

pub mod client;
pub mod daemon;

const CLIENT_USAGE: &str = "Usage: ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... [--device-code | --mobile | --browser] <user@host | alias>\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... --background [user@host | alias]\n       ssmcp [-F FILE] setup [--lang en|zh-CN]\n       ssmcp [-F FILE] login <user@host | alias> [--device-code | --mobile | --browser]\n       ssmcp [-F FILE] logout <user@host | alias> | --id ID | --all\n       ssmcp [-F FILE] auth <login | logout | list | forget>\n       ssmcp [-F FILE] config <path | list | get | add | set | unset | scan | generate | validate | layout-check | layout-migrate>
       ssmcp [-F FILE] plugin <search | list | inspect | init | validate | publish | install | enable | disable | update | remove> [OPTIONS]
       ssmcp [-F FILE] mount <list | show | add | set | remove> [OPTIONS]
       ssmcp [-F FILE] resource <list | show | add | set | remove | ls> [OPTIONS]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... shell [--target ALIAS | --remote URL --token-env NAME] COMMAND\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... mount DIRECTORY [--target ALIAS | --remote URL --token-env NAME [--layout fhs --read-only]]\n       ssmcp [-F FILE] route login USER@RELAY [--browser | --device-code | --mobile]\n       ssmcp [-F FILE] route SOURCE DESTINATION\n       ssmcp [-F FILE] transfer SOURCE DESTINATION [--overwrite]\n       ssmcp trust <list | add | remove>\n       ssmcp update [--check | --rollback] [--version VERSION] [--dir DIRECTORY]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... --check-config";

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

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
