use axum::http::{HeaderMap, header};
use data_encoding::BASE64URL_NOPAD;
use ring::hmac;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{Result, config::valid_name};

const TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub(crate) struct Credentials(hmac::Key);

impl Credentials {
    pub(crate) fn load(env: &str) -> Result<Self> {
        Ok(Self(hmac::Key::new(
            hmac::HMAC_SHA256,
            super::token(env)?.as_bytes(),
        )))
    }

    pub(crate) fn issue(&self, username: &str) -> Result<String> {
        if !valid_name(username) || username.len() > 64 {
            return Err("account name must be 1–64 ASCII letters, digits or ._-".into());
        }
        let expiry = (SystemTime::now().duration_since(UNIX_EPOCH)? + TOKEN_LIFETIME).as_secs();
        let payload = format!("v1.{username}.{expiry}");
        let tag = hmac::sign(&self.0, payload.as_bytes());
        Ok(format!(
            "{payload}.{}",
            BASE64URL_NOPAD.encode(tag.as_ref())
        ))
    }

    pub(super) fn verify<'a>(&self, token: &'a str) -> Option<&'a str> {
        if token.len() > 128 {
            return None;
        }
        let (payload, signature) = token.rsplit_once('.')?;
        let (username, expiry) = payload.strip_prefix("v1.")?.rsplit_once('.')?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        if expiry.parse::<u64>().ok()? <= now {
            return None;
        }
        let signature = BASE64URL_NOPAD.decode(signature.as_bytes()).ok()?;
        hmac::verify(&self.0, payload.as_bytes(), &signature).ok()?;
        Some(username)
    }

    pub(super) fn bearer<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
        if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        self.verify(token)
    }
}
