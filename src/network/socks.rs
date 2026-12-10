//! RFC 1928 CONNECT adapter with mandatory RFC 1929 credentials.
use crate::Result;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) async fn target<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    secret: &str,
) -> Result<(String, u16)> {
    if s.read_u8().await? != 5 {
        return Err("SOCKS version must be 5".into());
    }
    let n = s.read_u8().await?;
    if n == 0 {
        return Err("missing SOCKS methods".into());
    }
    let mut methods = vec![0; n as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&2) {
        s.write_all(&[5, 255]).await?;
        return Err("SOCKS authentication required".into());
    }
    s.write_all(&[5, 2]).await?;
    if s.read_u8().await? != 1 {
        return Err("invalid SOCKS authentication".into());
    }
    let n = s.read_u8().await? as usize;
    let mut user = vec![0; n];
    s.read_exact(&mut user).await?;
    let n = s.read_u8().await? as usize;
    let mut password = vec![0; n];
    s.read_exact(&mut password).await?;
    let valid = user == b"ssmcp" && constant_equal(&password, secret.as_bytes());
    s.write_all(&[1, if valid { 0 } else { 1 }]).await?;
    if !valid {
        return Err("SOCKS authentication rejected".into());
    }
    let mut h = [0; 4];
    s.read_exact(&mut h).await?;
    if h[0] != 5 || h[1] != 1 || h[2] != 0 {
        reply(s, 7).await?;
        return Err("SOCKS supports CONNECT only".into());
    }
    let host = match h[3] {
        1 => {
            let mut a = [0; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let n = s.read_u8().await? as usize;
            if n == 0 {
                return Err("empty SOCKS target".into());
            }
            let mut a = vec![0; n];
            s.read_exact(&mut a).await?;
            String::from_utf8(a)?
        }
        _ => {
            reply(s, 8).await?;
            return Err("SOCKS address type unsupported".into());
        }
    };
    let port = s.read_u16().await?;
    Ok((super::normalize_host(&host)?, port))
}
fn constant_equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0, |v, (a, b)| v | (a ^ b)) == 0
}
pub(crate) async fn reply<S: AsyncWrite + Unpin>(s: &mut S, code: u8) -> Result<()> {
    s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok(())
}
