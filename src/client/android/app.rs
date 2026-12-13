//! The module action is independent of publisher logins and configuration.
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use axum::body::{Body, Bytes, to_bytes};
use hyper::{Request, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::timeout};
use tokio_util::task::AbortOnDropHandle;
use url::Url;

use crate::Result;

const PACKAGE: &str = "app.ssmcp.relay";
const PM: &str = "/system/bin/pm";
const FIRST_VERIFIER: u32 = 19; // SSMCP Android 0.2.7
const MAX_APK: usize = 16 * 1024 * 1024;
const FEEDS: [&str; 2] = [
    "https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/apps/ssmcp-android/update.json",
    "https://api.github.com/repos/LIghtJUNction/ssmcp/contents/apps/ssmcp-android/update.json?ref=main",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    tag: String,
    version_name: String,
    version_code: u32,
    size: usize,
    sha256: String,
}

fn version(value: &str) -> bool {
    let mut parts = value.split('.');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

impl Release {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let release: Self = serde_json::from_slice(bytes)?;
        if !version(&release.version_name)
            || !(release.tag == format!("android-v{}", release.version_name)
                || release.tag.strip_prefix('v').is_some_and(version))
            || !(1..=i32::MAX as u32).contains(&release.version_code)
            || !(1..=MAX_APK).contains(&release.size)
            || release.sha256.len() != 64
            || !release.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid Android release metadata".into());
        }
        Ok(release)
    }

    fn asset(&self) -> Result<Url> {
        Ok(Url::parse(&format!(
            "https://github.com/LIghtJUNction/ssmcp/releases/download/{}/ssmcp-android.apk",
            self.tag
        ))?)
    }

    fn verify(&self, bytes: &[u8]) -> bool {
        bytes.len() == self.size
            && self.sha256.eq_ignore_ascii_case(
                &data_encoding::HEXLOWER.encode(digest(&SHA256, bytes).as_ref()),
            )
    }

    fn outcome(&self, installed: u32, fresh: bool) -> Value {
        let key = if fresh {
            "app_installed"
        } else if installed < self.version_code {
            "app_available"
        } else {
            "app_current"
        };
        json!({"key":key,"installed":installed,"latest":self.version_code,"version":self.version_name})
    }
}

fn asset_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

// Metadata never follows redirects, so even an erroneous redirect to an APK
// cannot turn an installed-device version check into an asset transfer.
async fn fetch(mut url: Url, limit: usize, asset: bool) -> Result<Bytes> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls));
    for _ in 0..4 {
        let host = url.host_str().ok_or("missing host")?;
        let tcp = TcpStream::connect((host, 443)).await?;
        let tls = connector
            .connect(
                rustls::pki_types::ServerName::try_from(host.to_owned())?,
                tcp,
            )
            .await?;
        let (mut sender, driver) = http1::handshake(TokioIo::new(tls)).await?;
        let _driver = AbortOnDropHandle::new(tokio::spawn(driver));
        let req = Request::get(&url[url::Position::BeforePath..])
            .header(header::HOST, host)
            .header(
                header::USER_AGENT,
                concat!("SSMCP-Android/", env!("CARGO_PKG_VERSION")),
            )
            .header(
                header::ACCEPT,
                if asset {
                    "application/octet-stream"
                } else {
                    "application/vnd.github.raw+json"
                },
            )
            .header(header::ACCEPT_ENCODING, "identity")
            .body(Body::empty())?;
        let response = sender.send_request(req).await?;
        if asset && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let target = url.join(
                response
                    .headers()
                    .get(header::LOCATION)
                    .ok_or("missing redirect")?
                    .to_str()?,
            )?;
            if !asset_redirect(&target) {
                return Err("unexpected APK origin".into());
            }
            url = target;
            continue;
        }
        if response.status() != 200 {
            return Err("release unavailable".into());
        }
        return Ok(to_bytes(Body::new(response.into_body()), limit).await?);
    }
    Err("too many APK redirects".into())
}

fn package_code(output: &str) -> Result<Option<u32>> {
    let mut found = None;
    for line in output.lines().filter(|s| !s.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let name = fields
            .next()
            .and_then(|v| v.strip_prefix("package:"))
            .ok_or("package query failed")?;
        if name != PACKAGE {
            continue;
        }
        let code = fields
            .find_map(|s| s.strip_prefix("versionCode:"))
            .ok_or("missing version code")?
            .parse::<u32>()?;
        if code == 0 || found.replace(code).is_some() {
            return Err("invalid package query".into());
        }
    }
    Ok(found)
}

trait Device {
    async fn installed(&self) -> Result<Option<u32>>;
    async fn latest(&self) -> Result<Release>;
    async fn download(&self, release: &Release) -> Result<Bytes>;
    async fn install(&self, apk: Bytes) -> Result<()>;
}

// Only the interactive sudo modes need the local verifier added in 0.2.7.
// Inspect the primary user's package without fetching the feed or starting an installer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verifier {
    Missing,
    Old,
    Ready,
    Unknown,
}

async fn check_verifier(device: &impl Device) -> Verifier {
    match device.installed().await {
        Ok(None) => Verifier::Missing,
        Ok(Some(code)) if code < FIRST_VERIFIER => Verifier::Old,
        Ok(Some(_)) => Verifier::Ready,
        Err(_) => Verifier::Unknown,
    }
}

pub(super) async fn verifier() -> Verifier {
    check_verifier(&Android).await
}

struct Android;
impl Device for Android {
    async fn installed(&self) -> Result<Option<u32>> {
        let output = timeout(
            Duration::from_secs(8),
            Command::new(PM)
                .args([
                    "list",
                    "packages",
                    "--user",
                    "0",
                    "--show-versioncode",
                    PACKAGE,
                ])
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err("package manager unavailable".into());
        }
        package_code(std::str::from_utf8(&output.stdout)?)
    }
    async fn latest(&self) -> Result<Release> {
        for address in FEEDS {
            if let Ok(Ok(data)) = timeout(
                Duration::from_secs(10),
                fetch(Url::parse(address)?, 8192, false),
            )
            .await
                && let Ok(release) = Release::parse(&data)
            {
                return Ok(release);
            }
        }
        Err("cannot check Android release".into())
    }
    async fn download(&self, release: &Release) -> Result<Bytes> {
        timeout(
            Duration::from_secs(90),
            fetch(release.asset()?, release.size, true),
        )
        .await?
    }
    async fn install(&self, apk: Bytes) -> Result<()> {
        // PackageManager rejects replacement even if another installer races us.
        let mut child = Command::new(PM)
            .args(["install", "-R", "--user", "0", "-S", &apk.len().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        timeout(Duration::from_secs(60), async move {
            let mut input = child.stdin.take().ok_or("installer pipe unavailable")?;
            input.write_all(&apk).await?;
            drop(input);
            let output = child.wait_with_output().await?;
            if !output.status.success() || std::str::from_utf8(&output.stdout)?.trim() != "Success"
            {
                return Err("installation failed".into());
            }
            Ok(())
        })
        .await?
    }
}

async fn apply(
    device: &impl Device,
    needs_verifier: bool,
) -> std::result::Result<Value, &'static str> {
    let installed = device.installed().await.map_err(|_| "app_check_failed")?;
    let release = device.latest().await.map_err(|_| "app_check_failed")?;
    if needs_verifier
        && release.version_code < FIRST_VERIFIER
        && installed.is_none_or(|code| code < FIRST_VERIFIER)
    {
        return Err("app_feed_old");
    }
    if let Some(code) = installed {
        return Ok(release.outcome(code, false));
    }
    // Check again after network I/O, before downloading any APK bytes.
    if let Some(code) = device.installed().await.map_err(|_| "app_check_failed")? {
        return Ok(release.outcome(code, false));
    }
    let apk = device
        .download(&release)
        .await
        .map_err(|_| "app_install_failed")?;
    if !release.verify(&apk) {
        return Err("app_install_failed");
    }
    if let Some(code) = device.installed().await.map_err(|_| "app_check_failed")? {
        return Ok(release.outcome(code, false));
    }
    device
        .install(apk)
        .await
        .map_err(|_| "app_install_failed")?;
    if device.installed().await.ok() != Some(Some(release.version_code)) {
        return Err("app_install_failed");
    }
    Ok(release.outcome(release.version_code, true))
}

#[cfg(target_os = "android")]
pub(super) fn in_progress(state: &Path) -> bool {
    std::fs::File::open(state).is_ok_and(|lock| {
        matches!(
            lock.try_lock_shared(),
            Err(std::fs::TryLockError::WouldBlock)
        )
    })
}

pub(super) async fn run(state: &Path) -> Value {
    // The CLI and browser can both be open. Keep this lock separate from
    // publisher operations, without creating a temporary APK or lock file.
    let Ok(lock) = std::fs::File::open(state) else {
        return json!({"key":"app_check_failed"});
    };
    if lock.try_lock().is_err() {
        return json!({"key":"app_busy"});
    }
    apply(&Android, super::shell::needs_verifier(state))
        .await
        .unwrap_or_else(|key| json!({"key":key}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Fake {
        code: Cell<Option<u32>>,
        checks: Cell<usize>,
        downloads: Cell<usize>,
        installs: Cell<usize>,
        fail_query: bool,
        fail_feed: bool,
        corrupt: bool,
        race: bool,
    }
    fn manifest() -> Value {
        json!({"versionName":"0.2.6","versionCode":18,"tag":"android-v0.2.6","size":3,
            "sha256":data_encoding::HEXLOWER.encode(digest(&SHA256, b"apk").as_ref())})
    }
    impl Device for Fake {
        async fn installed(&self) -> Result<Option<u32>> {
            if self.fail_query {
                return Err("offline".into());
            }
            Ok(self.code.get())
        }
        async fn latest(&self) -> Result<Release> {
            self.checks.set(self.checks.get() + 1);
            if self.fail_feed {
                return Err("offline".into());
            }
            if self.race {
                self.code.set(Some(19));
            }
            Release::parse(manifest().to_string().as_bytes())
        }
        async fn download(&self, _: &Release) -> Result<Bytes> {
            self.downloads.set(self.downloads.get() + 1);
            Ok(Bytes::from_static(if self.corrupt {
                b"bad"
            } else {
                b"apk"
            }))
        }
        async fn install(&self, data: Bytes) -> Result<()> {
            assert_eq!(data.as_ref(), b"apk");
            assert!(self.code.get().is_none());
            self.installs.set(self.installs.get() + 1);
            self.code.set(Some(18));
            Ok(())
        }
    }

    #[tokio::test]
    async fn verifier_check_is_local_and_never_installs() {
        for (code, expected) in [
            (None, Verifier::Missing),
            (Some(18), Verifier::Old),
            (Some(19), Verifier::Ready),
            (Some(21), Verifier::Ready),
        ] {
            let d = Fake::default();
            d.code.set(code);
            assert_eq!(check_verifier(&d).await, expected);
            assert_eq!(
                (d.checks.get(), d.downloads.get(), d.installs.get()),
                (0, 0, 0)
            );
        }
        let d = Fake {
            fail_query: true,
            ..Fake::default()
        };
        assert_eq!(check_verifier(&d).await, Verifier::Unknown);
    }

    #[tokio::test]
    async fn installed_older_equal_newer_and_racing_are_metadata_only() {
        for code in [17, 18, 19] {
            let d = Fake::default();
            d.code.set(Some(code));
            let view = apply(&d, false).await.unwrap();
            assert_eq!(
                view["key"],
                if code < 18 {
                    "app_available"
                } else {
                    "app_current"
                }
            );
            assert_eq!(
                (d.checks.get(), d.downloads.get(), d.installs.get()),
                (1, 0, 0)
            );
        }
        let d = Fake {
            race: true,
            ..Fake::default()
        };
        assert_eq!(apply(&d, false).await.unwrap()["installed"], 19);
        assert_eq!(d.downloads.get(), 0);
    }

    #[tokio::test]
    async fn approval_mode_rejects_incompatible_feed_before_downloading() {
        for installed in [None, Some(17)] {
            let d = Fake::default();
            d.code.set(installed);
            assert_eq!(apply(&d, true).await.unwrap_err(), "app_feed_old");
            assert_eq!((d.downloads.get(), d.installs.get()), (0, 0));
        }
        let d = Fake::default();
        d.code.set(Some(21));
        assert_eq!(apply(&d, true).await.unwrap()["key"], "app_current");
        assert_eq!((d.downloads.get(), d.installs.get()), (0, 0));
    }

    #[tokio::test]
    async fn missing_app_installs_once_then_checks_only() {
        let d = Fake::default();
        assert_eq!(apply(&d, false).await.unwrap()["key"], "app_installed");
        assert_eq!(apply(&d, false).await.unwrap()["key"], "app_current");
        assert_eq!(
            (d.checks.get(), d.downloads.get(), d.installs.get()),
            (2, 1, 1)
        );
    }

    #[tokio::test]
    async fn query_errors_and_bad_apks_do_not_install() {
        for d in [
            Fake {
                fail_query: true,
                ..Fake::default()
            },
            Fake {
                fail_feed: true,
                ..Fake::default()
            },
        ] {
            assert_eq!(apply(&d, false).await.unwrap_err(), "app_check_failed");
            assert_eq!((d.downloads.get(), d.installs.get()), (0, 0));
        }
        let d = Fake {
            corrupt: true,
            ..Fake::default()
        };
        assert_eq!(apply(&d, false).await.unwrap_err(), "app_install_failed");
        assert_eq!(d.installs.get(), 0);
    }

    #[test]
    fn require_exact_package_and_official_asset() {
        assert_eq!(
            package_code("package:app.ssmcp.relay.fixture versionCode:9\n").unwrap(),
            None
        );
        assert_eq!(
            package_code("package:app.ssmcp.relay versionCode:18\n").unwrap(),
            Some(18)
        );
        assert!(package_code("package:app.ssmcp.relay").is_err());
        assert!(package_code("Error: package manager unavailable").is_err());
        for (key, value) in [
            ("tag", json!("../other")),
            ("size", json!(MAX_APK + 1)),
            ("versionCode", json!(0)),
            ("sha256", json!("broken")),
        ] {
            let mut m = manifest();
            m[key] = value;
            assert!(Release::parse(m.to_string().as_bytes()).is_err());
        }
        assert!(asset_redirect(
            &Url::parse("https://release-assets.githubusercontent.com/a").unwrap()
        ));
        for target in [
            "http://objects.githubusercontent.com/a",
            "https://elsewhere.example/a",
            "https://github.com:444/a",
        ] {
            assert!(!asset_redirect(&Url::parse(target).unwrap()));
        }
    }
}
