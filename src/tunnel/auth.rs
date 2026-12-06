use axum::http::{HeaderMap, header};
use data_encoding::BASE64URL_NOPAD;
use ring::{digest, hmac};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Result;

pub(super) enum Account<'a> {
    OAuth(&'a str),
    Lan {
        username: &'a str,
        fingerprint: String,
    },
}

impl Account<'_> {
    pub(super) fn matches_name(&self, username: &str) -> bool {
        match self {
            Self::OAuth(subject) => {
                !subject.starts_with("oidc-") && username.strip_prefix("github-") == Some(subject)
            }
            Self::Lan {
                username: account, ..
            } => username == *account,
        }
    }

    pub(super) fn key(&self) -> String {
        match self {
            Self::OAuth(subject) if subject.starts_with("oidc-") => (*subject).to_owned(),
            Self::OAuth(subject) => format!("github:github-{subject}"),
            Self::Lan {
                username,
                fingerprint,
            } => format!("lan:{username}:{fingerprint}"),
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

pub(crate) enum Credentials {
    OAuth(hmac::Key),
    Lan(super::Accounts),
}

impl Credentials {
    pub(crate) fn load(env: &str) -> Result<Self> {
        Ok(Self::OAuth(hmac::Key::new(
            hmac::HMAC_SHA256,
            super::token(env)?.as_bytes(),
        )))
    }

    pub(super) fn bearer<'a>(
        &self,
        headers: &'a HeaderMap,
        scope: Scope,
        resource: &str,
    ) -> Option<Account<'a>> {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
        if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") || token.len() > 256 {
            return None;
        }
        let key = match self {
            Self::Lan(accounts) => {
                let (username, fingerprint) = accounts.verify(token)?;
                return Some(Account::Lan {
                    username,
                    fingerprint,
                });
            }
            Self::OAuth(key) => key,
        };
        let (payload, signature) = token.rsplit_once('.')?;
        let (claims, expiry) = payload.strip_prefix("gh-oauth1.")?.rsplit_once('.')?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        if expiry.parse::<u64>().ok()? <= now {
            return None;
        }
        let signature = BASE64URL_NOPAD.decode(signature.as_bytes()).ok()?;
        hmac::verify(key, payload.as_bytes(), &signature).ok()?;
        let (subject, grant) = claims.split_once('~')?;
        let (token_scope, resource_hash) = grant.split_once('~')?;
        let hash = digest::digest(&digest::SHA256, resource.as_bytes());
        if token_scope != scope.name()
            || resource_hash != BASE64URL_NOPAD.encode(hash.as_ref())
            || !(subject
                .parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == subject)
                || subject.strip_prefix("oidc-").is_some_and(|hash| {
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }))
        {
            return None;
        }
        Some(Account::OAuth(subject))
    }
}
