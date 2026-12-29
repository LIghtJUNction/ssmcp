use std::io;
use tokio::net::TcpStream;

#[cfg(unix)]
const TCP_KEEPALIVE_IDLE_SECS: libc::c_int = 30;
#[cfg(unix)]
const TCP_KEEPALIVE_INTERVAL_SECS: libc::c_int = 10;
#[cfg(unix)]
const TCP_KEEPALIVE_PROBES: libc::c_int = 3;

/// Configures a tunnel TCP stream for low latency and rapid dead-peer detection.
///
/// Enables `TCP_NODELAY` and OS-level `SO_KEEPALIVE` probes so NAT gateways,
/// cellular carriers, and reverse proxies do not silently drop idle sockets.
pub(crate) fn configure_tcp_stream(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    enable_keepalive(stream)
}

#[cfg(unix)]
fn enable_keepalive(stream: &TcpStream) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = stream.as_raw_fd();
    set_int_sockopt(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)?;

    // Keepalive tuning parameters are best-effort across kernels/containers
    // where SO_KEEPALIVE succeeds even if a specific TCP_* knob is unsupported.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let _ = set_int_sockopt(
        fd,
        libc::IPPROTO_TCP,
        libc::TCP_KEEPIDLE,
        TCP_KEEPALIVE_IDLE_SECS,
    );
    #[cfg(target_os = "macos")]
    let _ = set_int_sockopt(
        fd,
        libc::IPPROTO_TCP,
        libc::TCP_KEEPALIVE,
        TCP_KEEPALIVE_IDLE_SECS,
    );
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "freebsd"
    ))]
    {
        let _ = set_int_sockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_KEEPINTVL,
            TCP_KEEPALIVE_INTERVAL_SECS,
        );
        let _ = set_int_sockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_KEEPCNT,
            TCP_KEEPALIVE_PROBES,
        );
    }
    Ok(())
}

#[cfg(unix)]
fn set_int_sockopt(
    fd: std::os::fd::RawFd,
    level: libc::c_int,
    name: libc::c_int,
    value: libc::c_int,
) -> io::Result<()> {
    // SAFETY: `fd` is an open socket borrowed from `TcpStream`, and `value` is a
    // valid stack-allocated `c_int` matching `size_of::<libc::c_int>()`.
    let rc = unsafe {
        libc::setsockopt(
            fd,
            level,
            name,
            (&raw const value).cast::<libc::c_void>(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn enable_keepalive(_stream: &TcpStream) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn configure_tcp_stream_enables_nodelay_and_keepalive() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap().0 });
        let client = TcpStream::connect(addr).await.unwrap();
        let server = accept.await.unwrap();

        configure_tcp_stream(&client).unwrap();
        configure_tcp_stream(&server).unwrap();

        assert!(client.nodelay().unwrap());
        assert!(server.nodelay().unwrap());

        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let mut keepalive: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: `client` is an open TCP socket and `keepalive` is a valid c_int buffer.
            let rc = unsafe {
                libc::getsockopt(
                    client.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_KEEPALIVE,
                    (&raw mut keepalive).cast::<libc::c_void>(),
                    &raw mut len,
                )
            };
            assert_eq!(rc, 0);
            assert_ne!(keepalive, 0);
        }
    }
}
