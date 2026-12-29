//! Hot-reloadable TLS acceptor and lightweight atomic runtime counters for `ssmcpd`.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tokio_rustls::TlsAcceptor;

use crate::{Result, sync::RwLockExt};

pub(super) struct ServerMetrics {
    started_at: Instant,
    pub(super) connections_accepted: AtomicU64,
    pub(super) requests_total: AtomicU64,
    pub(super) tls_reloads: AtomicU64,
    pub(super) accept_errors: AtomicU64,
}

impl ServerMetrics {
    pub(super) fn new() -> Self {
        Self {
            started_at: Instant::now(),
            connections_accepted: AtomicU64::new(0),
            requests_total: AtomicU64::new(0),
            tls_reloads: AtomicU64::new(0),
            accept_errors: AtomicU64::new(0),
        }
    }

    pub(super) fn shutdown_summary(&self) -> String {
        format!(
            "uptime_secs={}, connections_accepted={}, requests_total={}, tls_reloads={}, accept_errors={}",
            self.started_at.elapsed().as_secs(),
            self.connections_accepted.load(Ordering::Relaxed),
            self.requests_total.load(Ordering::Relaxed),
            self.tls_reloads.load(Ordering::Relaxed),
            self.accept_errors.load(Ordering::Relaxed),
        )
    }
}

pub(super) struct TlsState {
    acceptor: RwLock<TlsAcceptor>,
    fingerprint: Arc<RwLock<String>>,
    paths: Option<(PathBuf, PathBuf)>,
}

impl TlsState {
    pub(super) fn from_files(cert: &Path, key: &Path) -> Result<Self> {
        let (acceptor, fp) = load_tls_acceptor(cert, key)?;
        Ok(Self {
            acceptor: RwLock::new(acceptor),
            fingerprint: Arc::new(RwLock::new(fp)),
            paths: Some((cert.to_path_buf(), key.to_path_buf())),
        })
    }

    #[cfg(test)]
    pub(super) fn from_acceptor(acceptor: TlsAcceptor) -> Self {
        Self {
            acceptor: RwLock::new(acceptor),
            fingerprint: Arc::new(RwLock::new(String::new())),
            paths: None,
        }
    }

    pub(super) fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.read_unpoisoned().clone()
    }

    pub(super) fn fingerprint_handle(&self) -> Arc<RwLock<String>> {
        self.fingerprint.clone()
    }

    /// Reloads the TLS certificate and private key from disk without dropping
    /// active connections. Fails closed, keeping the previous certificate active
    /// if the new files cannot be read or validated.
    pub(super) fn reload(&self, metrics: &ServerMetrics) -> Result<()> {
        let Some((cert, key)) = &self.paths else {
            return Err("TLS reload requires file-backed certificate paths".into());
        };
        let (acceptor, fp) = load_tls_acceptor(cert, key)?;
        *self.acceptor.write_unpoisoned() = acceptor;
        *self.fingerprint.write_unpoisoned() = fp;
        let reloads = metrics.tls_reloads.fetch_add(1, Ordering::Relaxed) + 1;
        eprintln!("ssmcpd: reloaded TLS certificate (reloads={reloads})");
        Ok(())
    }
}

fn load_tls_acceptor(cert: &Path, key: &Path) -> Result<(TlsAcceptor, String)> {
    let certs = CertificateDer::pem_file_iter(cert)?.collect::<std::result::Result<Vec<_>, _>>()?;
    let fingerprint = certs
        .first()
        .map(|leaf| {
            let digest = ring::digest::digest(&ring::digest::SHA256, leaf.as_ref());
            let mut hex = String::with_capacity(digest.as_ref().len() * 2);
            for byte in digest.as_ref() {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            hex
        })
        .unwrap_or_default();
    let key = PrivateKeyDer::from_pem_file(key)?;
    let tls = ServerConfig::builder_with_provider(Arc::new(crate::tls_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok((TlsAcceptor::from(Arc::new(tls)), fingerprint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_swaps_valid_cert_and_fails_closed_on_invalid() {
        let dir =
            std::env::temp_dir().join(format!("ssmcp-tls-reload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");

        let encode_pem = |label: &str, der: &[u8]| {
            let b64 = data_encoding::BASE64.encode(der);
            format!("-----BEGIN {label}-----\n{b64}\n-----END {label}-----\n")
        };
        let write_cert = |cn: &str| {
            let cert = rcgen::generate_simple_self_signed(vec![cn.to_owned()]).unwrap();
            std::fs::write(
                &cert_path,
                encode_pem("CERTIFICATE", cert.cert.der().as_ref()),
            )
            .unwrap();
            std::fs::write(
                &key_path,
                encode_pem("PRIVATE KEY", &cert.signing_key.serialize_der()),
            )
            .unwrap();
        };

        write_cert("first.localhost");
        let state = TlsState::from_files(&cert_path, &key_path).unwrap();
        let metrics = ServerMetrics::new();

        write_cert("second.localhost");
        assert!(state.reload(&metrics).is_ok());
        assert_eq!(metrics.tls_reloads.load(Ordering::Relaxed), 1);

        std::fs::write(&cert_path, "not a valid pem").unwrap();
        assert!(state.reload(&metrics).is_err());
        assert_eq!(
            metrics.tls_reloads.load(Ordering::Relaxed),
            1,
            "failed reload must not increment reload counter or poison acceptor"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
