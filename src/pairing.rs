//! Zero-server-log `#fragment` pairing links for web consoles and one-time
//! external MCP mount shares.
//!
//! Bootstrap secrets live strictly in the URL `#fragment` (never sent in HTTP
//! requests, reverse-proxy logs, or CDN analytics). After local redemption,
//! web frontends scrub the fragment immediately via `history.replaceState`.

#![allow(dead_code)]

use crate::Result;
use serde::{Deserialize, Serialize};
use url::Url;

pub(crate) const PAIRING_VERSION: u8 = 1;

/// Minimal client-side snippet to remove the `#fragment` secret from browser
/// history immediately after local bootstrap token exchange.
pub(crate) const FRAGMENT_SCRUB_JS: &str =
    r#"window.history.replaceState(null, "", window.location.pathname + window.location.search);"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PairingPayload {
    pub(crate) version: u8,
    pub(crate) token: String,
    pub(crate) fingerprint: Option<String>,
    pub(crate) device: Option<String>,
    pub(crate) expires_at: u64,
}

/// Build an HTTPS pairing URL carrying all bootstrap secrets exclusively in `#fragment`.
pub(crate) fn build_pairing_url(base_url: &str, payload: &PairingPayload) -> Result<String> {
    let mut url = Url::parse(base_url)?;
    if url.scheme() != "https" {
        return Err("pairing URL must use https://".into());
    }
    if payload.token.trim().is_empty() || payload.token.len() > 512 {
        return Err("invalid pairing bootstrap token".into());
    }
    // Never leave any token in the query string.
    if url
        .query_pairs()
        .any(|(k, _)| k.eq_ignore_ascii_case("token"))
    {
        return Err("pairing base URL must not contain a token query parameter".into());
    }
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("v", &payload.version.to_string());
    serializer.append_pair("token", &payload.token);
    if let Some(fp) = &payload.fingerprint {
        serializer.append_pair("fp", fp);
    }
    if let Some(dev) = &payload.device {
        serializer.append_pair("dev", dev);
    }
    serializer.append_pair("exp", &payload.expires_at.to_string());
    url.set_fragment(Some(&serializer.finish()));
    Ok(url.to_string())
}

/// Parse and validate a `#fragment` pairing URL. Explicitly rejects links that
/// leaked `token` into the HTTP `?query` string.
pub(crate) fn parse_pairing_url(raw_url: &str, now_unix: u64) -> Result<PairingPayload> {
    let url = Url::parse(raw_url)?;
    if url.scheme() != "https" {
        return Err("pairing URL must use https://".into());
    }
    if url
        .query_pairs()
        .any(|(k, _)| k.eq_ignore_ascii_case("token"))
    {
        return Err("refusing pairing URL with token exposed in query string".into());
    }
    let fragment = url
        .fragment()
        .filter(|f| !f.is_empty())
        .ok_or("missing #fragment pairing payload")?;

    let mut version = None;
    let mut token = None;
    let mut fingerprint = None;
    let mut device = None;
    let mut expires_at = None;

    for (k, v) in url::form_urlencoded::parse(fragment.as_bytes()) {
        match k.as_ref() {
            "v" => version = v.parse::<u8>().ok(),
            "token" => token = Some(v.into_owned()),
            "fp" if !v.is_empty() => fingerprint = Some(v.into_owned()),
            "dev" if !v.is_empty() => device = Some(v.into_owned()),
            "exp" => expires_at = v.parse::<u64>().ok(),
            _ => {}
        }
    }

    let version = version.ok_or("missing pairing version")?;
    if version != PAIRING_VERSION {
        return Err("unsupported pairing link version".into());
    }
    let token = token
        .filter(|t| !t.trim().is_empty() && t.len() <= 512)
        .ok_or("missing pairing bootstrap token")?;
    let expires_at = expires_at.ok_or("missing pairing expiration")?;
    if now_unix >= expires_at {
        return Err("pairing link has expired".into());
    }

    Ok(PairingPayload {
        version,
        token,
        fingerprint,
        device,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_url_keeps_secret_strictly_in_fragment_and_validates_expiry() {
        let now = 1_700_000_000;
        let payload = PairingPayload {
            version: PAIRING_VERSION,
            token: "boot-secret-abc123".into(),
            fingerprint: Some("aabbccdd".into()),
            device: Some("light".into()),
            expires_at: now + 300,
        };
        let url = build_pairing_url("https://relay.example/pair", &payload).unwrap();
        assert!(url.starts_with("https://relay.example/pair#"));
        assert!(
            !url.split('#')
                .next()
                .unwrap()
                .contains("boot-secret-abc123")
        );

        let parsed = parse_pairing_url(&url, now).unwrap();
        assert_eq!(parsed, payload);

        // Expired link rejected.
        assert!(parse_pairing_url(&url, now + 301).is_err());

        // Query-leaked token rejected.
        assert!(
            parse_pairing_url(
                "https://relay.example/pair?token=leaked#v=1&token=x&exp=1700000500",
                now
            )
            .is_err()
        );
    }
}
