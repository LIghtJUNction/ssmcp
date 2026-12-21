use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::{
    Result,
    config::{Host, MountPlan, TunnelConnect, commands::Overrides, sources::Snapshot},
    proxy::PublisherProxy,
};

use super::{MISSING_BACKGROUND_TARGET, report_mount_diagnostics};

// Require two successive samples to match before applying an in-place save.
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub(super) struct ConfigFile {
    pub(super) path: PathBuf,
    pub(super) snapshot: Snapshot,
    pub(super) overrides: Overrides,
    pub(super) follow_background: bool,
}

struct ReloadTarget {
    overrides: Overrides,
    explicit_target: Option<String>,
    destination: String,
    port: u16,
    ca_file: Option<PathBuf>,
    lan_token_file: Option<PathBuf>,
    publisher_name: Option<String>,
    tunnel_connect: Option<TunnelConnect>,
    transfer: crate::config::Transfer,
}

impl ReloadTarget {
    fn load_mounts(
        &self,
        path: &Path,
        snapshot: &Snapshot,
    ) -> Result<(MountPlan, Option<PathBuf>)> {
        let config = self.overrides.load_file(path, snapshot)?;
        let target = self
            .explicit_target
            .as_deref()
            .or_else(|| config.background_target())
            .ok_or(MISSING_BACKGROUND_TARGET)?;
        let (destination, host) = config.host(target)?;
        if destination != self.destination
            || host.server_port != self.port
            || host.ca_file != self.ca_file
            || host.lan_token_file != self.lan_token_file
            || host.publisher_name != self.publisher_name
            || host.tunnel_connect != self.tunnel_connect
            || host.transfer != self.transfer
        {
            return Err("publisher connection settings changed; restart to apply them".into());
        }
        Ok((
            config.mounts_for(destination, host)?,
            config.mcpfs_directory(destination)?,
        ))
    }
}

impl ConfigFile {
    pub(super) async fn watch(
        self,
        target: &str,
        destination: &str,
        host: &Host,
        proxy: &PublisherProxy,
    ) -> Result<()> {
        let target = Arc::new(ReloadTarget {
            overrides: self.overrides,
            explicit_target: (!self.follow_background).then(|| target.to_owned()),
            destination: destination.to_owned(),
            port: host.server_port,
            ca_file: host.ca_file.clone(),
            lan_token_file: host.lan_token_file.clone(),
            publisher_name: host.publisher_name.clone(),
            tunnel_connect: host.tunnel_connect.clone(),
            transfer: host.transfer,
        });
        let path = Arc::new(self.path);
        let mut applied = self.snapshot;
        let mut rejected = None;
        let mut pending = None;
        let mut read_error = None;
        let mut next_prune = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(CONFIG_POLL_INTERVAL).await;
            let source = path.clone();
            if tokio::time::Instant::now() >= next_prune {
                let prune_path = path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    crate::config::editor::temporary::prune(&prune_path)
                })
                .await?;
                next_prune = tokio::time::Instant::now() + Duration::from_secs(60);
            }
            let contents =
                match tokio::task::spawn_blocking(move || Snapshot::read(&source)).await? {
                    Ok(contents) => {
                        read_error = None;
                        contents
                    }
                    Err(error) => {
                        pending = None;
                        let message = error.to_string();
                        if read_error.as_ref() != Some(&message) {
                            eprintln!(
                                "ssmcp: cannot read {} for reload: {message}",
                                path.display()
                            );
                        }
                        read_error = Some(message);
                        continue;
                    }
                };
            if contents == applied || rejected.as_ref() == Some(&contents) {
                pending = None;
                continue;
            }
            if pending.as_ref() != Some(&contents) {
                pending = Some(contents);
                continue;
            }
            pending = None;
            let source = path.clone();
            let target = target.clone();
            let (contents, plan) = tokio::task::spawn_blocking(move || {
                let plan = target.load_mounts(&source, &contents);
                (contents, plan)
            })
            .await?;
            match plan {
                Ok((plan, _directory)) => {
                    report_mount_diagnostics(&plan);
                    proxy.replace_mounts(plan.routes);
                    #[cfg(target_os = "linux")]
                    proxy.set_mcpfs_directory(_directory);
                    applied = contents;
                    rejected = None;
                    eprintln!("ssmcp: reloaded mounts from {}", path.display());
                }
                Err(error) => {
                    rejected = Some(contents);
                    eprintln!("ssmcp: reload rejected for {}: {error}", path.display());
                }
            }
        }
    }
}
