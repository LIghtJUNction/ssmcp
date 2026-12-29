//! Local direct Streamable HTTP MCP listener (TCP loopback and Unix Domain Socket).
//!
//! Lets a co-located sandboxed agent talk directly to the host publisher without
//! hairpinning traffic through a remote relay.

use std::{
    ffi::OsString,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

use tokio::net::TcpListener;

use crate::{
    Result,
    config::{self, Local, environment::Environment},
    proxy::{LocalAuth, PublisherProxy},
    shutdown,
};

use super::{launch, reload, report_mount_diagnostics, watch_local_files};

const DEFAULT_UNIX_MODE: u32 = 0o600;
const MAX_LOCAL_CONNECTIONS: usize = 128;
const ACCEPT_ERROR_BACKOFF: std::time::Duration = std::time::Duration::from_millis(100);
const DEFAULT_LOCAL_DRAIN: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Options {
    pub(super) listen: Option<SocketAddr>,
    pub(super) unix: Option<PathBuf>,
    pub(super) unix_mode: Option<u32>,
    pub(super) token_env: Option<String>,
    pub(super) target: Option<String>,
}

pub(crate) fn parse_unix_mode(raw: &str) -> Result<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4
        || !trimmed.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        return Err(format!("invalid unix socket mode {raw:?}; expected octal 0000..=0777").into());
    }
    let value = u32::from_str_radix(trimmed, 8)?;
    if value > 0o777 {
        return Err(format!("invalid unix socket mode {raw:?}; expected octal 0000..=0777").into());
    }
    Ok(value)
}

impl Options {
    pub(super) fn from_config(local: &Local) -> Result<Self> {
        let unix_mode = match &local.unix_mode {
            Some(raw) => Some(parse_unix_mode(raw)?),
            None => None,
        };
        Ok(Self {
            listen: local.listen,
            unix: local.unix.clone(),
            unix_mode,
            token_env: local.token_env.clone(),
            target: local.target.clone(),
        })
    }

    fn merge_cli(mut self, cli: Self) -> Self {
        if cli.listen.is_some() {
            self.listen = cli.listen;
        }
        if cli.unix.is_some() {
            self.unix = cli.unix;
        }
        if cli.unix_mode.is_some() {
            self.unix_mode = cli.unix_mode;
        }
        if cli.token_env.is_some() {
            self.token_env = cli.token_env;
        }
        if cli.target.is_some() {
            self.target = cli.target;
        }
        self
    }

    fn validate(&self) -> Result<()> {
        if self.listen.is_none() && self.unix.is_none() {
            return Err(
                "specify --listen ADDR, --unix PATH, or configure [local] in config.toml".into(),
            );
        }
        if self.unix.is_some() && !cfg!(unix) {
            return Err("local Unix sockets require a Unix operating system".into());
        }
        if self.unix_mode.is_some() && self.unix.is_none() {
            return Err("--unix-mode requires --unix PATH (or [local].unix)".into());
        }
        if let Some(addr) = self.listen
            && !addr.ip().is_loopback()
            && self.token_env.is_none()
        {
            return Err(
                "--token-env NAME is required when --listen is not a loopback address".into(),
            );
        }
        Ok(())
    }
}

pub(super) async fn command(args: &[OsString], launch: launch::Launch) -> Result<ExitCode> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!(
            "Usage: ssmcp serve [--listen ADDR] [--unix PATH] [--unix-mode MODE] [--token-env NAME] [--target ALIAS]\n\n\
             Serve local MCP mounts directly over loopback TCP and/or a Unix domain socket without a remote relay.\n\
             Falls back to [local] settings from config.toml when flags are omitted.\n\
             Put launch options such as -F FILE before serve."
        );
        return Ok(ExitCode::SUCCESS);
    }

    let values: Vec<&str> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("arguments must be UTF-8"))
        .collect::<std::result::Result<_, _>>()?;

    let mut cli = Options::default();
    let mut index = 0;
    while let Some(option) = values.get(index) {
        let value = *values
            .get(index + 1)
            .ok_or_else(|| format!("option {option} needs a value"))?;
        match *option {
            "--listen" => {
                if cli.listen.is_some() {
                    return Err("duplicate option --listen".into());
                }
                cli.listen = Some(
                    value
                        .parse::<SocketAddr>()
                        .map_err(|e| format!("invalid --listen address {value:?}: {e}"))?,
                );
            }
            "--unix" => {
                if cli.unix.is_some() {
                    return Err("duplicate option --unix".into());
                }
                if value.is_empty() || value.contains('\0') {
                    return Err("--unix path must be nonempty".into());
                }
                cli.unix = Some(PathBuf::from(value));
            }
            "--unix-mode" => {
                if cli.unix_mode.is_some() {
                    return Err("duplicate option --unix-mode".into());
                }
                cli.unix_mode = Some(parse_unix_mode(value)?);
            }
            "--token-env" => {
                if cli.token_env.is_some() {
                    return Err("duplicate option --token-env".into());
                }
                if value.is_empty() {
                    return Err("--token-env requires a variable name".into());
                }
                cli.token_env = Some(value.to_owned());
            }
            "--target" => {
                if cli.target.is_some() {
                    return Err("duplicate option --target".into());
                }
                cli.target = Some(value.to_owned());
            }
            other => return Err(format!("unknown serve option {other:?}").into()),
        }
        index += 2;
    }

    let (config, file) = launch.load(false)?;
    let base = match config.local() {
        Some(local) => Options::from_config(local)?,
        None => Options::default(),
    };
    let options = base.merge_cli(cli);
    options.validate()?;

    let plan = config.local_mounts(options.target.as_deref())?;
    report_mount_diagnostics(&plan);
    if !plan.conflicts.is_empty() {
        return Err("mount conflicts must be corrected before serving local MCP".into());
    }
    let proxy = PublisherProxy::new(plan.routes);
    let target = options.target.clone();
    let watcher_proxy = proxy.clone();
    let watcher_stop = tokio_util::sync::CancellationToken::new();
    let watcher_token = watcher_stop.child_token();
    let watcher = tokio::spawn(async move {
        tokio::select! {
            () = watcher_token.cancelled() => Ok(()),
            result = watch_local_files(file, target, watcher_proxy) => result,
        }
    });
    let result = serve_until_shutdown(
        proxy,
        config.environment.as_ref(),
        options,
        shutdown(),
        DEFAULT_LOCAL_DRAIN,
    )
    .await;
    watcher_stop.cancel();
    let _ = watcher.await;
    result?;
    Ok(ExitCode::SUCCESS)
}

pub(super) async fn serve_from_config(
    config: &config::Config,
    file: Option<reload::ConfigFile>,
) -> Result<()> {
    let Some(local) = config.local() else {
        return Ok(());
    };
    let options = Options::from_config(local)?;
    options.validate()?;
    let plan = config.local_mounts(options.target.as_deref())?;
    report_mount_diagnostics(&plan);
    if !plan.conflicts.is_empty() {
        return Err("mount conflicts must be corrected before serving local MCP".into());
    }
    let proxy = PublisherProxy::new(plan.routes);
    let target = options.target.clone();
    tokio::select! {
        result = serve(proxy.clone(), config.environment.as_ref(), options) => result,
        result = watch_local_files(file, target, proxy) => result,
    }
}

fn resolve_token(env: &Environment, token_env: Option<&str>) -> Result<Option<String>> {
    let Some(name) = token_env else {
        return Ok(None);
    };
    let value = env.read(name, None)?;
    if value.trim().is_empty() {
        return Err(format!("environment variable {name} must not be empty").into());
    }
    Ok(Some(value))
}

#[cfg(unix)]
struct UnixSocketGuard(PathBuf);

#[cfg(unix)]
impl Drop for UnixSocketGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(unix)]
fn bind_unix_socket(path: &Path, mode: u32) -> Result<(tokio::net::UnixListener, UnixSocketGuard)> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                return Err(
                    format!("refusing to overwrite non-socket path {}", path.display()).into(),
                );
            }
            std::fs::remove_file(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok((listener, UnixSocketGuard(path.to_owned())))
}

pub(super) async fn serve(
    proxy: Arc<PublisherProxy>,
    env: &Environment,
    options: Options,
) -> Result<()> {
    serve_until_shutdown(
        proxy,
        env,
        options,
        std::future::pending(),
        DEFAULT_LOCAL_DRAIN,
    )
    .await
}

async fn serve_until_shutdown<F>(
    proxy: Arc<PublisherProxy>,
    env: &Environment,
    options: Options,
    shutdown_signal: F,
    drain_timeout: std::time::Duration,
) -> Result<()>
where
    F: std::future::Future<Output = Result<()>>,
{
    options.validate()?;
    let token = resolve_token(env, options.token_env.as_deref())?;

    let tcp = match options.listen {
        Some(addr) => {
            if !addr.ip().is_loopback() && token.is_none() {
                return Err(
                    "--token-env NAME is required when --listen is not a loopback address".into(),
                );
            }
            let listener = TcpListener::bind(addr).await?;
            let bound = listener.local_addr()?;
            eprintln!("ssmcp: local MCP listening on http://{bound}/mcp");
            Some(listener)
        }
        None => None,
    };

    #[cfg(unix)]
    let unix = match &options.unix {
        Some(path) => {
            let mode = options.unix_mode.unwrap_or(DEFAULT_UNIX_MODE);
            let (listener, guard) = bind_unix_socket(path, mode)?;
            eprintln!(
                "ssmcp: local MCP listening on unix:{} (mode {:04o})",
                path.display(),
                mode
            );
            Some((listener, guard))
        }
        None => None,
    };

    let tcp_auth = Arc::new(LocalAuth {
        token: token.clone(),
        check_origin: token.is_none(),
    });
    let unix_auth = Arc::new(LocalAuth {
        token,
        check_origin: false,
    });

    let connections = Arc::new(tokio::sync::Semaphore::new(MAX_LOCAL_CONNECTIONS));
    let shutdown_token = tokio_util::sync::CancellationToken::new();
    let mut active = tokio::task::JoinSet::new();
    tokio::pin!(shutdown_signal);

    async fn accept_tcp(listener: Option<&TcpListener>) -> std::io::Result<tokio::net::TcpStream> {
        match listener {
            Some(listener) => listener.accept().await.map(|(stream, _)| stream),
            None => std::future::pending().await,
        }
    }

    #[cfg(unix)]
    async fn accept_unix(
        listener: Option<&(tokio::net::UnixListener, UnixSocketGuard)>,
    ) -> std::io::Result<tokio::net::UnixStream> {
        match listener {
            Some((listener, _)) => listener.accept().await.map(|(stream, _)| stream),
            None => std::future::pending().await,
        }
    }

    let shutdown_result = loop {
        #[cfg(unix)]
        {
            tokio::select! {
                result = &mut shutdown_signal => break result,
                accepted = accept_tcp(tcp.as_ref()) => {
                    let stream = match accepted {
                        Ok(stream) => stream,
                        Err(error) => {
                            eprintln!("ssmcp: local TCP accept error: {error}");
                            tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                            continue;
                        }
                    };
                    let Ok(permit) = connections.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let _ = stream.set_nodelay(true);
                    let proxy = proxy.clone();
                    let auth = tcp_auth.clone();
                    let conn_stop = shutdown_token.child_token();
                    active.spawn(async move {
                        let _permit = permit;
                        let _ = proxy.serve_local_until(stream, auth, conn_stop).await;
                    });
                }
                accepted = accept_unix(unix.as_ref()) => {
                    let stream = match accepted {
                        Ok(stream) => stream,
                        Err(error) => {
                            eprintln!("ssmcp: local Unix accept error: {error}");
                            tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                            continue;
                        }
                    };
                    let Ok(permit) = connections.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let proxy = proxy.clone();
                    let auth = unix_auth.clone();
                    let conn_stop = shutdown_token.child_token();
                    active.spawn(async move {
                        let _permit = permit;
                        let _ = proxy.serve_local_until(stream, auth, conn_stop).await;
                    });
                }
                Some(joined) = active.join_next() => {
                    if let Err(error) = joined
                        && error.is_panic()
                    {
                        eprintln!("ssmcp: local connection task panicked: {error}");
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = &unix_auth;
            tokio::select! {
                result = &mut shutdown_signal => break result,
                accepted = accept_tcp(tcp.as_ref()) => {
                    let stream = match accepted {
                        Ok(stream) => stream,
                        Err(error) => {
                            eprintln!("ssmcp: local TCP accept error: {error}");
                            tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                            continue;
                        }
                    };
                    let Ok(permit) = connections.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let _ = stream.set_nodelay(true);
                    let proxy = proxy.clone();
                    let auth = tcp_auth.clone();
                    let conn_stop = shutdown_token.child_token();
                    active.spawn(async move {
                        let _permit = permit;
                        let _ = proxy.serve_local_until(stream, auth, conn_stop).await;
                    });
                }
                Some(joined) = active.join_next() => {
                    if let Err(error) = joined
                        && error.is_panic()
                    {
                        eprintln!("ssmcp: local connection task panicked: {error}");
                    }
                }
            }
        }
    };

    drop(tcp);
    #[cfg(unix)]
    drop(unix);
    shutdown_token.cancel();

    if !active.is_empty() {
        let drain = async {
            while let Some(joined) = active.join_next().await {
                if let Err(error) = joined
                    && error.is_panic()
                {
                    eprintln!("ssmcp: local connection task panicked: {error}");
                }
            }
        };
        if tokio::time::timeout(drain_timeout, drain).await.is_err() {
            active.abort_all();
            while active.join_next().await.is_some() {}
        }
    }
    shutdown_result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Mount, Mounts, native::NativeMount};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    async fn raw_http<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        stream: &mut S,
        request: &str,
    ) -> String {
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.shutdown().await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[test]
    fn parse_unix_mode_accepts_octal_and_rejects_invalid() {
        assert_eq!(parse_unix_mode("0600").unwrap(), 0o600);
        assert_eq!(parse_unix_mode("660").unwrap(), 0o660);
        assert_eq!(parse_unix_mode("0777").unwrap(), 0o777);
        for bad in ["", "888", "0800", "rwx", "01777", "-1"] {
            assert!(parse_unix_mode(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn local_tcp_serves_mcp_and_enforces_token_and_origin() {
        let scratch = crate::config::native::tests::Scratch::new();
        std::fs::write(scratch.0.join("hello.txt"), "local-direct-ok").unwrap();
        let proxy = PublisherProxy::new(Mounts::from([(
            "/docs".into(),
            Mount::Native(Arc::new(
                NativeMount::open(&scratch.0, true, false).unwrap(),
            )),
        )]));

        // 1. Unauthenticated loopback: rejects foreign Origin and internal /_/fs, accepts /mcp.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_proxy = proxy.clone();
        let first_conns = Arc::new(tokio::sync::Mutex::new(tokio::task::JoinSet::new()));
        let first_server_conns = first_conns.clone();
        let server = tokio::spawn(async move {
            let auth = Arc::new(LocalAuth {
                token: None,
                check_origin: true,
            });
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let p = server_proxy.clone();
                let a = auth.clone();
                first_server_conns.lock().await.spawn(async move {
                    let _ = p.serve_local(stream, a).await;
                });
            }
        });

        let init_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {"_meta": crate::proxy::mcp::metadata("local-test")}
        })
        .to_string();
        let proto = crate::proxy::mcp::MODERN;

        let mut bad_origin = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut bad_origin,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
                addr.port(),
                init_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 403"), "{res}");

        let mut bad_path = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut bad_path,
            &format!(
                "POST /_/fs HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
                addr.port(),
                init_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 404"), "{res}");

        let mut discover_conn = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut discover_conn,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
                addr.port(),
                init_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 200"), "{res}");

        let read_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"_meta": crate::proxy::mcp::metadata("local-test"), "name": "shell", "arguments": {"command": "read /docs/hello.txt"}}
        })
        .to_string();
        let mut call_conn = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut call_conn,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: tools/call\r\nMcp-Name: shell\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{read_body}",
                addr.port(),
                read_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 200"), "{res}");
        assert!(res.contains("local-direct-ok"), "{res}");
        drop(bad_origin);
        drop(bad_path);
        drop(discover_conn);
        drop(call_conn);
        server.abort();
        let _ = server.await;
        {
            let mut set = first_conns.lock().await;
            set.abort_all();
            while set.join_next().await.is_some() {}
        }

        // 2. Bearer token enforcement.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_proxy = proxy.clone();
        let conns = Arc::new(tokio::sync::Mutex::new(tokio::task::JoinSet::new()));
        let server_conns = conns.clone();
        let server = tokio::spawn(async move {
            let auth = Arc::new(LocalAuth {
                token: Some("secret-local-token".into()),
                check_origin: false,
            });
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let p = server_proxy.clone();
                let a = auth.clone();
                server_conns.lock().await.spawn(async move {
                    let _ = p.serve_local(stream, a).await;
                });
            }
        });

        let mut unauth = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut unauth,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
                addr.port(),
                init_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 401"), "{res}");

        let mut authed = TcpStream::connect(addr).await.unwrap();
        let res = raw_http(
            &mut authed,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer secret-local-token\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
                addr.port(),
                init_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 200"), "{res}");
        drop(unauth);
        drop(authed);
        server.abort();
        let _ = server.await;
        {
            let mut set = conns.lock().await;
            set.abort_all();
            while set.join_next().await.is_some() {}
        }
        drop(proxy);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_unix_socket_serves_mcp_sets_mode_and_cleans_up() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = crate::config::native::tests::Scratch::new();
        std::fs::write(scratch.0.join("note.txt"), "uds-direct-ok").unwrap();
        let mut nonce = [0u8; 6];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).unwrap();
        let sock_path = PathBuf::from(format!(
            "/tmp/ssmcp-{}-{}.sock",
            std::process::id(),
            data_encoding::HEXLOWER.encode(&nonce)
        ));
        let proxy = PublisherProxy::new(Mounts::from([(
            "/docs".into(),
            Mount::Native(Arc::new(
                NativeMount::open(&scratch.0, true, false).unwrap(),
            )),
        )]));

        let (listener, guard) = bind_unix_socket(&sock_path, 0o600).unwrap();
        let mode = std::fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let server_proxy = proxy.clone();
        let server = tokio::spawn(async move {
            let _guard = guard;
            let auth = Arc::new(LocalAuth {
                token: None,
                check_origin: false,
            });
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let p = server_proxy.clone();
                let a = auth.clone();
                tokio::spawn(async move {
                    let _ = p.serve_local(stream, a).await;
                });
            }
        });

        let proto = crate::proxy::mcp::MODERN;
        let discover_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {"_meta": crate::proxy::mcp::metadata("uds-test")}
        })
        .to_string();
        let mut conn = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
        let res = raw_http(
            &mut conn,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{discover_body}",
                discover_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 200"), "{res}");

        let read_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"_meta": crate::proxy::mcp::metadata("uds-test"), "name": "shell", "arguments": {"command": "read /docs/note.txt"}}
        })
        .to_string();
        let mut conn = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
        let res = raw_http(
            &mut conn,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: {proto}\r\nMcp-Method: tools/call\r\nMcp-Name: shell\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{read_body}",
                read_body.len()
            ),
        )
        .await;
        assert!(res.starts_with("HTTP/1.1 200"), "{res}");
        assert!(res.contains("uds-direct-ok"), "{res}");

        server.abort();
        let _ = server.await;
        assert!(!sock_path.exists());
    }

    #[tokio::test]
    async fn local_serve_until_shutdown_drains_cleanly() {
        let proxy = PublisherProxy::new(Mounts::new());
        let env = Environment::default();
        let options = Options {
            listen: Some("127.0.0.1:0".parse().unwrap()),
            unix: None,
            unix_mode: None,
            token_env: None,
            target: None,
        };
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            serve_until_shutdown(
                proxy,
                &env,
                options,
                async move {
                    let _ = stop_rx.await;
                    Ok(())
                },
                std::time::Duration::from_secs(2),
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        stop_tx.send(()).unwrap();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("local server shutdown timed out")
            .expect("local server task panicked");
        assert!(
            outcome.is_ok(),
            "expected clean local shutdown, got: {outcome:?}"
        );
    }
}
