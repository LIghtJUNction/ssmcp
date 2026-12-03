use axum::http::{HeaderMap, header};
use data_encoding::BASE64URL_NOPAD;
use ring::{digest, hmac};
use std::{
    borrow::Cow,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{Result, config::valid_name};

const TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Clone, Copy)]
pub(super) enum Account<'a> {
    Local(&'a str),
    Github(&'a str),
    OAuthGithub(&'a str),
}

impl<'a> Account<'a> {
    pub(super) fn matches_name(self, username: &str) -> bool {
        matches!(self, Self::Local(name) | Self::Github(name) if name == username)
    }

    pub(super) fn key(self) -> Cow<'a, str> {
        match self {
            Self::Local(name) => Cow::Borrowed(name),
            Self::Github(name) => Cow::Owned(format!("github:{name}")),
            Self::OAuthGithub(subject) => Cow::Owned(format!("github:github-{subject}")),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Mcp,
    Publish,
}

impl Scope {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Publish => "publish",
        }
    }
}

pub(crate) struct Credentials(hmac::Key);

impl Credentials {
    pub(crate) fn load(env: &str) -> Result<Self> {
        Ok(Self::new(super::token(env)?.as_bytes()))
    }

    pub(super) fn new(secret: &[u8]) -> Self {
        Self(hmac::Key::new(hmac::HMAC_SHA256, secret))
    }

    pub(crate) fn issue(&self, username: &str) -> Result<String> {
        if !valid_name(username) || username.len() > 64 {
            return Err("account name must be 1–64 ASCII letters, digits or ._-".into());
        }
        self.sign("v1", username, TOKEN_LIFETIME)
    }

    pub(super) fn sign(&self, kind: &str, value: &str, lifetime: Duration) -> Result<String> {
        let expiry = (SystemTime::now().duration_since(UNIX_EPOCH)? + lifetime).as_secs();
        let payload = format!("{kind}.{value}.{expiry}");
        let tag = hmac::sign(&self.0, payload.as_bytes());
        Ok(format!(
            "{payload}.{}",
            BASE64URL_NOPAD.encode(tag.as_ref())
        ))
    }

    pub(super) fn verify<'a>(&self, token: &'a str) -> Option<(&'a str, &'a str)> {
        if token.len() > 256 {
            return None;
        }
        let (payload, signature) = token.rsplit_once('.')?;
        let (kind, data) = payload.split_once('.')?;
        let (value, expiry) = data.rsplit_once('.')?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        if expiry.parse::<u64>().ok()? <= now {
            return None;
        }
        let signature = BASE64URL_NOPAD.decode(signature.as_bytes()).ok()?;
        hmac::verify(&self.0, payload.as_bytes(), &signature).ok()?;
        Some((kind, value))
    }

    pub(super) fn bearer<'a>(
        &self,
        headers: &'a HeaderMap,
        scope: Scope,
        resource: Option<&str>,
    ) -> Option<Account<'a>> {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
        if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        match self.verify(token)? {
            ("v1", name) => Some(Account::Local(name)),
            ("gh1", name) => Some(Account::Github(name)),
            ("gh-oauth1", claims) => {
                let (subject, scope_and_hash) = claims.split_once('~')?;
                let (token_scope, resource_hash) = scope_and_hash.split_once('~')?;
                let hash = digest::digest(&digest::SHA256, resource?.as_bytes());
                if token_scope != scope.name()
                    || resource_hash != BASE64URL_NOPAD.encode(hash.as_ref())
                    || !subject.bytes().all(|byte| byte.is_ascii_digit())
                    || !subject
                        .parse::<u64>()
                        .is_ok_and(|id| id > 0 && id.to_string() == subject)
                {
                    return None;
                }
                Some(Account::OAuthGithub(subject))
            }
            _ => None,
        }
    }
}
