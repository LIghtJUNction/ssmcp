//! One authenticated TLS stream for one range of a prepared download.
//! Only the existing publisher tunnels carry the offer and the one-use key.
use super::*;
use data_encoding::{BASE64, HEXLOWER};
use if_addrs::{IfAddr, Ifv4Addr};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
};
use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const NAME: &str = "transfer.ssmcp.invalid";
const LABEL: &[u8] = b"EXPORTER-ssmcp-lan-v1";
const CONNECT: Duration = Duration::from_millis(1500);
const OFFER_TTL: Duration = Duration::from_secs(6);
const SEGMENT_TTL: Duration = Duration::from_secs(15);
const MAX_ADDRS: usize = 4;
static LISTENERS: Semaphore = Semaphore::const_new(16);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Offer {
        offset: u64,
        length: u64,
    },
    Pull {
        offset: u64,
        length: u64,
        offer: Offer,
    },
}

// Never log this structure or put it into a public job receipt.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    addr: SocketAddrV4,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    additional: Vec<SocketAddrV4>,
    cert: String,
    key: String,
}

fn interfaces() -> Vec<Ifv4Addr> {
    let mut addresses = Vec::new();
    for iface in if_addrs::get_if_addrs().unwrap_or_default() {
        if iface.is_p2p()
            || !iface.is_oper_up()
            || [
                "docker",
                "br-",
                "veth",
                "virbr",
                "tun",
                "utun",
                "tailscale",
                "wg",
                "magicnet",
            ]
            .iter()
            .any(|prefix| iface.name.starts_with(prefix))
        {
            continue;
        }
        if let IfAddr::V4(net) = iface.addr
            && net.ip.is_private()
            && (8..=30).contains(&net.prefixlen)
            && !addresses.contains(&net)
        {
            addresses.push(net);
        }
    }
    addresses
}

pub(super) fn available() -> bool {
    !interfaces().is_empty()
}

fn on_link(local: &Ifv4Addr, peer: Ipv4Addr) -> bool {
    let mask = u32::from(local.netmask);
    let network = u32::from(local.ip) & mask;
    peer.is_private()
        && peer != local.ip
        && u32::from(peer) & mask == network
        && u32::from(peer) != network
        && u32::from(peer) != (network | !mask)
}

fn valid_range(size: u64, offset: u64, length: u64) -> bool {
    (1..=(32 << 20)).contains(&length) && length <= size.saturating_sub(offset)
}

pub(super) async fn control(
    proxy: &Arc<Proxy>,
    entry: &Arc<Entry>,
    mut phase: tokio::sync::OwnedMutexGuard<Phase>,
    request: Request,
) -> Response {
    let Ok(bytes) = to_bytes(request.into_body(), 4096).await else {
        return failure(StatusCode::PAYLOAD_TOO_LARGE, "LAN control exceeds 4 KiB");
    };
    let unavailable = || failure(StatusCode::SERVICE_UNAVAILABLE, "LAN unavailable");
    match serde_json::from_slice(&bytes) {
        Ok(Command::Offer { offset, length })
            if !entry.upload && valid_range(entry.size, offset, length) =>
        {
            let Phase::Download(stamp, hash) = &*phase else {
                return unavailable();
            };
            match offer(entry.clone(), stamp.clone(), hash.clone(), offset, length).await {
                Ok(value) => json_response(json!(value)),
                Err(_) => unavailable(),
            }
        }
        Ok(Command::Pull {
            offset,
            length,
            offer,
        }) if entry.upload && valid_range(entry.size, offset, length) => {
            if !matches!(&*phase, Phase::Upload(state) if state.offset == offset) {
                return failure(StatusCode::CONFLICT, "LAN upload offset changed");
            }
            let Ok(Ok(stream)) = timeout(CONNECT, connect(offer)).await else {
                return unavailable();
            };
            let request = Request::builder()
                .method(Method::PUT)
                .header(header::CONTENT_LENGTH, length)
                .header("upload-offset", offset)
                .body(receive(stream, length))
                .expect("numeric range");
            let proxy = proxy.clone();
            let entry = entry.clone();
            // Keep the durable offset even when the control response is lost.
            tokio::spawn(async move { upload(&proxy, &entry, &mut phase, request).await })
                .await
                .unwrap_or_else(|_| unavailable())
        }
        _ => failure(StatusCode::BAD_REQUEST, "invalid LAN operation or range"),
    }
}

fn verify_peer(key: &[u8; 32], binding: &[u8; 32], proof: &[u8; 32]) -> crate::Result<()> {
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, key), binding, proof)
        .map_err(|_| "invalid LAN proof".into())
}

async fn offer(
    entry: Arc<Entry>,
    stamp: Stamp,
    hash: Option<Arc<Mutex<PrefixHash>>>,
    offset: u64,
    length: u64,
) -> crate::Result<Offer> {
    let slot = LISTENERS.try_acquire()?;
    let mut endpoints = Vec::new();
    let mut listeners = futures_util::stream::FuturesUnordered::new();
    for net in interfaces().into_iter().take(MAX_ADDRS) {
        let Ok(listener) = TcpListener::bind((net.ip, 0)).await else {
            continue;
        };
        let SocketAddr::V4(addr) = listener.local_addr()? else {
            continue;
        };
        if addr.port() < 1024 {
            continue;
        }
        endpoints.push(addr);
        listeners.push(async move {
            let (socket, peer) = listener.accept().await?;
            match peer {
                SocketAddr::V4(remote) if on_link(&net, *remote.ip()) => Ok(socket),
                _ => Err(io::Error::other("not on LAN")),
            }
        });
    }
    if endpoints.is_empty() {
        return Err("no LAN address".into());
    }
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec![NAME.to_owned()])?;
    let tls =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
            )?;
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "entropy unavailable")?;
    let response = Offer {
        addr: endpoints.remove(0),
        additional: endpoints,
        cert: BASE64.encode(cert.der()),
        key: HEXLOWER.encode(&key),
    };
    tokio::spawn(async move {
        let _slot = slot;
        let handshake = async move {
            let tcp = listeners.next().await.ok_or("no listener")??;
            drop(listeners);
            let mut socket = TlsAcceptor::from(Arc::new(tls)).accept(tcp).await?;
            let binding = socket
                .get_ref()
                .1
                .export_keying_material([0u8; 32], LABEL, None)?;
            let mut proof = [0u8; 32];
            socket.read_exact(&mut proof).await?;
            verify_peer(&key, &binding, &proof)?;
            Ok::<_, crate::Error>(socket)
        };
        let Ok(Ok(mut socket)) = timeout(OFFER_TTL, handshake).await else {
            return;
        };
        if entry.expired() || entry.lifecycle.load(Ordering::Acquire) != ACTIVE {
            return;
        }
        let send = async {
            let request = Request::builder()
                .method(Method::GET)
                .header(
                    header::RANGE,
                    format!("bytes={offset}-{}", offset + length - 1),
                )
                .body(Body::empty())?;
            let response = download(&entry, stamp, hash, request).await;
            if response.status() != StatusCode::PARTIAL_CONTENT {
                return Err("source unavailable".into());
            }
            let mut stream = response.into_body().into_data_stream();
            while let Some(chunk) = stream.next().await {
                socket.write_all(&chunk?).await?;
            }
            socket.shutdown().await?;
            Ok::<(), crate::Error>(())
        };
        let _ = timeout(SEGMENT_TTL, send).await;
    });
    Ok(response)
}

type Connection = tokio_rustls::client::TlsStream<TcpStream>;

async fn connect(offer: Offer) -> crate::Result<Connection> {
    if offer.additional.len() >= MAX_ADDRS || !valid_hash(&offer.key) {
        return Err("invalid LAN offer".into());
    }
    let key = HEXLOWER.decode(offer.key.as_bytes())?;
    let cert = CertificateDer::from(BASE64.decode(offer.cert.as_bytes())?);
    let mut roots = RootCertStore::empty();
    roots.add(cert.clone())?;
    let tls =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(tls));
    let local = interfaces();
    let mut attempts = futures_util::stream::FuturesUnordered::new();
    for addr in std::iter::once(offer.addr).chain(offer.additional) {
        if addr.port() < 1024 || local.iter().any(|net| net.ip == *addr.ip()) {
            continue;
        }
        let Some(net) = local.iter().find(|net| on_link(net, *addr.ip())) else {
            continue;
        };
        let connector = connector.clone();
        attempts.push(async move {
            let socket = TcpSocket::new_v4()?;
            socket.bind(SocketAddr::from((net.ip, 0)))?;
            let tcp = socket.connect(SocketAddr::V4(addr)).await?;
            connector
                .connect(ServerName::try_from(NAME).expect("fixed DNS name"), tcp)
                .await
        });
    }
    while let Some(attempt) = attempts.next().await {
        let Ok(mut stream) = attempt else { continue };
        let session = stream.get_ref().1;
        if session.peer_certificates().and_then(|chain| chain.first()) != Some(&cert) {
            continue;
        }
        let binding = session.export_keying_material([0u8; 32], LABEL, None)?;
        let proof = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), &binding);
        stream.write_all(proof.as_ref()).await?;
        stream.flush().await?;
        return Ok(stream);
    }
    Err("no matching LAN endpoint".into())
}

fn receive(stream: Connection, length: u64) -> Body {
    let deadline = Instant::now() + SEGMENT_TTL;
    Body::from_stream(futures_util::stream::try_unfold(
        (stream, length),
        move |(mut stream, left)| async move {
            let mut bytes = vec![0u8; left.clamp(1, 64 * 1024) as usize];
            let n = tokio::time::timeout_at(deadline, stream.read(&mut bytes)).await??;
            if n == 0 && left == 0 {
                return Ok::<_, io::Error>(None);
            }
            if n == 0 || left == 0 {
                return Err(io::Error::other("unexpected LAN range length"));
            }
            bytes.truncate(n);
            Ok(Some((Bytes::from(bytes), (stream, left - n as u64))))
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_is_bound_to_this_offer_and_tls_session() {
        let key = [8; 32];
        let binding = [42; 32];
        let proof = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), &binding);
        let proof = proof.as_ref().try_into().unwrap();
        assert!(verify_peer(&key, &binding, proof).is_ok());
        assert!(verify_peer(&[9; 32], &binding, proof).is_err());
        assert!(verify_peer(&key, &[41; 32], proof).is_err());
        assert!(verify_peer(&key, &binding, &[0; 32]).is_err());
    }
    #[test]
    fn private_ranges_exclude_local_foreign_and_broadcast_addresses() {
        let net = Ifv4Addr {
            ip: Ipv4Addr::new(192, 168, 5, 3),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            prefixlen: 24,
            broadcast: None,
        };
        assert!(on_link(&net, Ipv4Addr::new(192, 168, 5, 4)));
        for ip in [
            "192.168.5.3",
            "192.168.5.0",
            "192.168.5.255",
            "192.168.6.3",
            "127.0.0.1",
            "169.254.1.1",
            "203.0.113.4",
        ] {
            assert!(!on_link(&net, ip.parse().unwrap()));
        }
        assert!(valid_range(10, 8, 2));
        assert!(!valid_range(10, 9, 2));
        assert!(!valid_range(10, u64::MAX, 1));
        assert!(!valid_range(10, 10, 0));
        assert!(!valid_range(1 << 30, 0, (32 << 20) + 1));
    }
}
