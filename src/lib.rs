//! Core implementation shared by the SSMCP forwarding commands.

mod compat;
mod config;
mod network;
mod pairing;
mod proxy;
mod publisher_oauth;
mod qr;
mod server_trust;
mod shell_program;
mod sync;
mod tunnel;
mod update;
mod wait_event;

pub mod client;
pub mod daemon;

const CLIENT_USAGE: &str = "Usage: ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... [--device-code | --mobile | --browser] <host | user@host | alias>\n       ssmcp [-F FILE] rescue <relay> [--init | --save] [--device-name NAME] [--lang en|zh-CN]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... --background [host | user@host | alias]\n       ssmcp [-F FILE] setup [--lang en|zh-CN]\n       ssmcp [-F FILE] login <host | user@host | alias> [--device-code | --mobile | --browser]\n       ssmcp [-F FILE] logout <host | user@host | alias> | --id ID | --all\n       ssmcp [-F FILE] auth <login | logout | list | forget>\n       ssmcp [-F FILE] config <path | list | get | add | set | unset | scan | generate | validate>
       ssmcp [-F FILE] plugin <search | list | inspect | init | validate | publish | install | enable | disable | update | remove> [OPTIONS]
       ssmcp [-F FILE] mount <list | show | add | set | remove> [OPTIONS]
       ssmcp [-F FILE] resource <list | show | add | set | remove | ls> [OPTIONS]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... serve [--listen ADDR] [--unix PATH] [--unix-mode MODE] [--token-env NAME] [--target ALIAS]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... shell [--target ALIAS | --remote URL --token-env NAME] COMMAND\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... mount DIRECTORY [--target ALIAS | --remote URL --token-env NAME]\n       ssmcp [-F FILE] route login USER@RELAY [--browser | --device-code | --mobile]\n       ssmcp [-F FILE] route SOURCE DESTINATION\n       ssmcp [-F FILE] transfer SOURCE DESTINATION [--overwrite]\n       ssmcp trust <list | add | remove>\n       ssmcp update [--check | --rollback] [--version VERSION] [--dir DIRECTORY]\n       ssmcp [-F FILE] doctor [--json]\n       ssmcp [-F FILE | --config-toml TOML] [--set KEY=VALUE]... --check-config";

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

/// Shared `ring` crypto provider for rustls.
///
/// Retained intentionally over `aws-lc-rs` for consistent cross-platform and
/// Android builds without C/CMake toolchain dependencies.
#[allow(deprecated)]
pub(crate) fn tls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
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

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn constant_time_eq_handles_matching_mismatching_and_lengths() {
        assert!(constant_time_eq(b"", b""));
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret", b"secret-token"));
    }
}
