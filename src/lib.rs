//! Core implementation shared by the SSMCP forwarding commands.

mod config;
mod proxy;
mod tunnel;

pub mod client;
pub mod daemon;

const CLIENT_USAGE: &str = "Usage: ssmcp [-F FILE] <user@host | alias>";
const PUBLISH_COMMAND: &str = "__publish";
const LOCAL_PROTOCOL: &[u8] = b"ssmcp-local-v1\n";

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
