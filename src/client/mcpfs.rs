//! Native OpenAI mcpfs projection of the publisher's existing routes.

mod fuse;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    response::IntoResponse,
};
use fuser::{BackgroundSession, MountOption};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use mcpfs_vfs::{Server, Sessions, Vfs};
use tokio::{
    net::TcpListener,
    sync::{Mutex, MutexGuard},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{Result, config::Mount, proxy::PublisherProxy};

static MOUNT_OWNER: Mutex<()> = Mutex::const_new(());

pub(super) struct Service {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl Service {
    pub(super) fn start(proxy: Arc<PublisherProxy>) -> Self {
        // reqwest's no-provider backend needs a process default. Use the same
        // implementation as the tunnel, or retain a provider installed earlier.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let stop = CancellationToken::new();
        let task = tokio::spawn(watch(proxy, stop.clone()));
        Self {
            stop,
            task: Some(task),
        }
    }

    pub(super) async fn shutdown(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn watch(proxy: Arc<PublisherProxy>, stop: CancellationToken) {
    let mut changes = proxy.mcpfs_changes();
    let mut mounted: Option<Mounted> = None;
    'configuration: loop {
        if let Some(previous) = mounted.take() {
            previous.shutdown().await;
        }
        let directory = changes.borrow_and_update().clone();
        if let Some(directory) = directory {
            let prepared = tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                result = changes.changed() => {
                    if result.is_err() { return; }
                    continue 'configuration;
                }
                result = Prepared::new(&directory, proxy.clone()) => result,
            };
            // Mounting is a blocking operation and cannot be cancelled once it
            // starts. Finish it before observing a newer configuration or stop.
            let result = match prepared {
                Ok(prepared) => prepared.mount().await,
                Err(error) => Err(error),
            };
            match result {
                Ok(next) => {
                    eprintln!("ssmcp: mcpfs mounted at {}", next.directory.display());
                    mounted = Some(next);
                }
                Err(error) => eprintln!("ssmcp: mcpfs {}: {error}", directory.display()),
            }
        }
        let mut health = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    if let Some(previous) = mounted.take() {
                        previous.shutdown().await;
                    }
                    return;
                }
                result = changes.changed() => {
                    if result.is_err() { return; }
                    break;
                }
                _ = health.tick(), if mounted.is_some() => {
                    if mounted.as_ref().is_some_and(Mounted::finished) {
                        let previous = mounted.take().expect("mounted filesystem");
                        eprintln!("ssmcp: mcpfs unmounted from {}; reload configuration to mount again", previous.directory.display());
                        previous.shutdown().await;
                    }
                }
            }
        }
    }
}

struct Bridge(JoinHandle<()>);

impl Drop for Bridge {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Prepared {
    directory: PathBuf,
    mount: fuse::Mount,
    sessions: Sessions,
    bridge: Bridge,
    owner: MutexGuard<'static, ()>,
}

struct MountedFilesystem {
    // Fields drop in order: unmount before another publisher can take ownership.
    session: BackgroundSession,
    owner: MutexGuard<'static, ()>,
}

struct Mounted {
    directory: PathBuf,
    filesystem: Option<MountedFilesystem>,
    sessions: Option<Sessions>,
    _bridge: Bridge,
}

impl Prepared {
    async fn new(directory: &Path, proxy: Arc<PublisherProxy>) -> Result<Self> {
        // A background target switch waits for the previous owner's unmount.
        // The caller can cancel this wait and discovery when configuration changes.
        let owner = MOUNT_OWNER.lock().await;
        let directory = prepare_directory(directory)?;
        let paths = server_paths(&proxy.mounts());
        if paths.is_empty() {
            return Err("no MCP, CLI or skill mounts are configured for mcpfs".into());
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let token = crate::proxy::mcp::new_id()?;
        let servers = paths
            .iter()
            .map(|path| {
                let name = if path == "/" {
                    "root:".into()
                } else {
                    path[1..].replace('/', ":")
                };
                Server::http(name, format!("http://{address}{path}"), token.clone())
            })
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid local MCP server: {error:#}"))?;
        let bridge = start_bridge(listener, proxy, paths, token);
        let helper = std::env::current_exe()?;
        let (vfs, sessions) = Vfs::connect(servers, &helper, None)
            .await
            .map_err(|error| format!("MCP discovery failed: {error:#}"))?;
        let mount = fuse::Mount::new(vfs, tokio::runtime::Handle::current());
        Ok(Self {
            directory,
            mount,
            sessions,
            bridge,
            owner,
        })
    }

    async fn mount(self) -> Result<Mounted> {
        let Self {
            directory,
            mount,
            sessions,
            bridge,
            owner,
        } = self;
        let mountpoint = directory.clone();
        let filesystem = tokio::task::spawn_blocking(move || {
            fuser::spawn_mount2(
                mount,
                mountpoint,
                &[
                    MountOption::FSName("ssmcp-mcpfs".into()),
                    MountOption::RO,
                    MountOption::DefaultPermissions,
                    MountOption::NoDev,
                    MountOption::NoSuid,
                    MountOption::Exec,
                ],
            )
            .map(|session| MountedFilesystem { session, owner })
        })
        .await?;
        match filesystem {
            Ok(filesystem) => Ok(Mounted {
                directory,
                filesystem: Some(filesystem),
                sessions: Some(sessions),
                _bridge: bridge,
            }),
            Err(error) => {
                let _ = sessions.shutdown().await;
                Err(
                    format!("FUSE mount failed (requires /dev/fuse and fusermount3): {error}")
                        .into(),
                )
            }
        }
    }
}

impl Mounted {
    fn finished(&self) -> bool {
        self.filesystem
            .as_ref()
            .is_some_and(|filesystem| filesystem.session.guard.is_finished())
    }

    async fn shutdown(mut self) {
        if let Some(filesystem) = self.filesystem.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let MountedFilesystem { session, owner } = filesystem;
                session.join();
                drop(owner);
            })
            .await;
        }
        if let Some(sessions) = self.sessions.take() {
            match tokio::time::timeout(Duration::from_secs(5), sessions.shutdown()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("ssmcp: mcpfs session cleanup: {error:#}"),
                Err(_) => eprintln!("ssmcp: mcpfs session cleanup timed out"),
            }
        }
    }
}

fn server_paths(mounts: &crate::config::Mounts) -> BTreeSet<String> {
    mounts
        .iter()
        .filter(|(_, mount)| {
            matches!(
                mount.unrestricted(),
                Mount::Http { .. }
                    | Mount::Stdio(_)
                    | Mount::Imported(_)
                    | Mount::Cli { .. }
                    | Mount::Skill(_)
            )
        })
        .map(|(path, _)| path.clone())
        .collect()
}

fn prepare_directory(directory: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::symlink_metadata(directory) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err("mount directory must be a directory, not a file or symlink".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        Err(error) => return Err(error.into()),
    }
    let directory = directory.canonicalize()?;
    let escaped = directory
        .to_string_lossy()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012");
    if std::fs::read_to_string("/proc/self/mountinfo")?
        .lines()
        .any(|line| line.split_whitespace().nth(4) == Some(escaped.as_str()))
    {
        return Err("mount directory is already mounted".into());
    }
    if std::fs::read_dir(&directory)?.next().transpose()?.is_some() {
        return Err("mount directory must be empty; existing files are preserved".into());
    }
    Ok(directory)
}

fn start_bridge(
    listener: TcpListener,
    proxy: Arc<PublisherProxy>,
    paths: BTreeSet<String>,
    token: String,
) -> Bridge {
    let authorization = Arc::new(format!("Bearer {token}"));
    let paths = Arc::new(paths);
    Bridge(tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                result = listener.accept() => {
                    let Ok((stream, _)) = result else { break; };
                    let proxy = proxy.clone();
                    let authorization = authorization.clone();
                    let paths = paths.clone();
                    connections.spawn(async move {
                        let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                            let proxy = proxy.clone();
                            let authorization = authorization.clone();
                            let paths = paths.clone();
                            async move {
                                let response = local_request(proxy, request.map(Body::new), &authorization, &paths).await;
                                Ok::<_, std::convert::Infallible>(response)
                            }
                        });
                        let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {},
            }
        }
    }))
}

async fn local_request(
    proxy: Arc<PublisherProxy>,
    mut request: Request,
    authorization: &str,
    paths: &BTreeSet<String>,
) -> axum::response::Response {
    if request
        .headers()
        .get(header::AUTHORIZATION)
        .is_none_or(|value| value != authorization)
        || request.headers().contains_key(header::ORIGIN)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !paths.contains(request.uri().path()) || request.uri().query().is_some() {
        return StatusCode::NOT_FOUND.into_response();
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    proxy.local_request(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Mounts;

    #[tokio::test]
    async fn bridge_requires_private_token_and_preserves_read_only() {
        let proxy = PublisherProxy::new(Mounts::from([(
            "/bash".into(),
            Mount::ReadOnly(Arc::new(Mount::Cli {
                program: "/bin/sh".into(),
                cwd: "/".into(),
            })),
        )]));
        let paths = BTreeSet::from(["/bash".into()]);
        let message = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"sh","arguments":{"args":["-c","exit 99"]}}}"#;
        let request = || {
            Request::builder()
                .method("POST")
                .uri("/bash")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(message))
                .unwrap()
        };
        assert_eq!(
            local_request(proxy.clone(), request(), "Bearer private", &paths)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut authorized = request();
        authorized
            .headers_mut()
            .insert(header::AUTHORIZATION, "Bearer private".parse().unwrap());
        let response = local_request(proxy.clone(), authorized, "Bearer private", &paths).await;
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["error"]["code"], -32003);
        let hidden = Request::builder()
            .uri("/_/meta")
            .header(header::AUTHORIZATION, "Bearer private")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            local_request(proxy, hidden, "Bearer private", &paths)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn native_directories_are_not_mcp_servers() {
        let mounts = Mounts::from([
            ("/".into(), Mount::Meta),
            (
                "/tools/bash".into(),
                Mount::Cli {
                    program: "/bin/bash".into(),
                    cwd: "/".into(),
                },
            ),
        ]);
        assert_eq!(
            server_paths(&mounts),
            BTreeSet::from(["/tools/bash".into()])
        );
    }
}
