use axum::http::{HeaderMap, header};
use data_encoding::BASE64URL_NOPAD;
use ring::{digest, hmac};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Result;

fn email_subject(subject: &str) -> bool {
    subject.strip_prefix("email-").is_some_and(|hash| {
        hash.len() == 32
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(super) enum Account<'a> {
    OAuth(&'a str),
    Workload(&'a str),
    Lan {
        username: &'a str,
        fingerprint: String,
    },
}

impl Account<'_> {
    pub(super) fn is_workload(&self) -> bool {
        matches!(self, Self::Workload(_))
    }

    pub(super) fn matches_name(&self, username: &str) -> bool {
        match self {
            Self::Workload(_) => false,
            Self::OAuth(subject) => {
                subject
                    .parse::<u64>()
                    .is_ok_and(|id| id > 0 && id.to_string() == *subject)
                    && username.strip_prefix("github-") == Some(subject)
            }
            Self::Lan {
                username: account, ..
            } => username == *account,
        }
    }

    pub(super) fn key(&self) -> String {
        match self {
            Self::OAuth(subject) | Self::Workload(subject)
                if subject.starts_with("oidc-") || email_subject(subject) =>
            {
                (*subject).to_owned()
            }
            Self::OAuth(subject) | Self::Workload(subject) => format!("github:github-{subject}"),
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

    /// A relay-local opaque fingerprint of a verified human OAuth account.
    /// Use the signing secret to prevent enumerating low-entropy user IDs.
    pub(super) fn account_fingerprint(
        &self,
        account: &Account<'_>,
        resource: &str,
    ) -> Option<String> {
        let (Self::OAuth(key), Account::OAuth(_)) = (self, account) else {
            return None;
        };
        let value = format!("ssmcp-consumer-identity-v1\0{resource}\0{}", account.key());
        Some(BASE64URL_NOPAD.encode(hmac::sign(key, value.as_bytes()).as_ref()))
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
        let (value, workload) = if let Some(value) = payload.strip_prefix("wag-oauth1.") {
            if !matches!(scope, Scope::Mcp) {
                return None;
            }
            (value, true)
        } else {
            (payload.strip_prefix("gh-oauth1.")?, false)
        };
        let (claims, expiry) = value.rsplit_once('.')?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        if expiry.parse::<u64>().ok()? <= now {
            return None;
        }
        let signature = BASE64URL_NOPAD.decode(signature.as_bytes()).ok()?;
        hmac::verify(key, payload.as_bytes(), &signature).ok()?;
        let (subject, grant) = claims.split_once('~')?;
        let (token_scope, resource_hash) = grant.split_once('~')?;
        let resource_hash = if let Some((hash, nonce)) = resource_hash.split_once('~') {
            if nonce.len() != 32
                || !nonce
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return None;
            }
            hash
        } else {
            if workload {
                return None;
            }
            resource_hash
        };
        let hash = digest::digest(&digest::SHA256, resource.as_bytes());
        if token_scope != scope.name()
            || resource_hash != BASE64URL_NOPAD.encode(hash.as_ref())
            || !(subject
                .parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == subject)
                || email_subject(subject)
                || subject.strip_prefix("oidc-").is_some_and(|hash| {
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }))
        {
            return None;
        }
        Some(if workload {
            Account::Workload(subject)
        } else {
            Account::OAuth(subject)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"nonce-regression-test-signing-key";
    const RESOURCE: &str = "https://receiver.example/mcp";
    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    fn credentials() -> Credentials {
        Credentials::OAuth(hmac::Key::new(hmac::HMAC_SHA256, SECRET))
    }

    fn signed(subject: &str, scope: Scope, resource: &str, nonce: Option<&str>) -> String {
        let audience =
            BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, resource.as_bytes()).as_ref());
        let suffix = nonce.map_or_else(String::new, |nonce| format!("~{nonce}"));
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 600;
        let payload = format!(
            "gh-oauth1.{subject}~{}~{audience}{suffix}.{expires}",
            scope.name()
        );
        let signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, SECRET),
            payload.as_bytes(),
        );
        format!("{payload}.{}", BASE64URL_NOPAD.encode(signature.as_ref()))
    }

    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers
    }

    #[test]
    fn verified_account_fingerprint_is_stable_and_origin_specific() {
        let credentials = credentials();
        let alice = Account::OAuth("42");
        let bob = Account::OAuth("43");
        let identity = credentials.account_fingerprint(&alice, RESOURCE).unwrap();
        assert_eq!(identity.len(), 43);
        assert_eq!(
            identity,
            credentials.account_fingerprint(&alice, RESOURCE).unwrap()
        );
        assert_ne!(
            identity,
            credentials.account_fingerprint(&bob, RESOURCE).unwrap()
        );
        assert_ne!(
            identity,
            credentials
                .account_fingerprint(&alice, "https://other.example/mcp")
                .unwrap()
        );
        assert!(
            credentials
                .account_fingerprint(&Account::Workload("42"), RESOURCE)
                .is_none()
        );
    }

    #[test]
    fn accepts_legacy_and_nonce_access_tokens() {
        let credentials = credentials();
        let oidc_subject = format!("oidc-{}", "a".repeat(64));
        let email_subject = format!("email-{}", "b".repeat(32));
        for subject in ["42", oidc_subject.as_str(), email_subject.as_str()] {
            for scope in [Scope::Mcp, Scope::Publish] {
                for nonce in [None, Some(NONCE)] {
                    let token = signed(subject, scope, RESOURCE, nonce);
                    let headers = headers(&token);
                    let account = credentials
                        .bearer(&headers, scope, RESOURCE)
                        .expect("valid token");
                    assert_eq!(
                        account.key(),
                        if subject.starts_with("oidc-") || subject.starts_with("email-") {
                            subject.to_owned()
                        } else {
                            format!("github:github-{subject}")
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn email_identities_have_disjoint_owner_keys_and_cannot_claim_github_names() {
        let credentials = credentials();
        let id = format!("email-{}", "b".repeat(32));
        let token = signed(&id, Scope::Publish, RESOURCE, Some(NONCE));
        let hdr = headers(&token);
        let subject = credentials.bearer(&hdr, Scope::Publish, RESOURCE).unwrap();
        assert_eq!(subject.key(), id);
        assert!(!subject.matches_name("github-42"));
        assert!(!subject.matches_name(&format!("github-{id}")));
        assert_ne!(subject.key(), Account::OAuth("42").key());
        for invalid in [
            "email-42".to_owned(),
            format!("email-{}", "A".repeat(32)),
            format!("email-{}", "a".repeat(33)),
        ] {
            let token = signed(&invalid, Scope::Publish, RESOURCE, Some(NONCE));
            assert!(
                credentials
                    .bearer(&headers(&token), Scope::Publish, RESOURCE)
                    .is_none()
            );
        }
        let workload = workload_token(&id, RESOURCE, Some(NONCE));
        let hdr = headers(&workload);
        assert_eq!(
            credentials
                .bearer(&hdr, Scope::Mcp, RESOURCE)
                .unwrap()
                .key(),
            id
        );
        assert!(credentials.bearer(&hdr, Scope::Publish, RESOURCE).is_none());
    }

    #[test]
    fn email_access_tokens_are_issuer_audience_and_lifetime_bound() {
        let credentials = credentials();
        let issuer = Credentials::OAuth(hmac::Key::new(
            hmac::HMAC_SHA256,
            b"independent-test-issuer-signing-key",
        ));
        let id = format!("email-{}", "c".repeat(32));
        let token = signed(&id, Scope::Mcp, RESOURCE, Some(NONCE));
        assert!(
            credentials
                .bearer(&headers(&token), Scope::Mcp, RESOURCE)
                .is_some()
        );
        assert!(
            issuer
                .bearer(&headers(&token), Scope::Mcp, RESOURCE)
                .is_none()
        );
        assert!(
            credentials
                .bearer(&headers(&token), Scope::Mcp, "https://other.example/mcp")
                .is_none()
        );
        let (payload, _) = token.rsplit_once('.').unwrap();
        let (claims, _) = payload.rsplit_once('.').unwrap();
        let expired = format!("{claims}.1");
        let signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, SECRET),
            expired.as_bytes(),
        );
        let expired = format!("{expired}.{}", BASE64URL_NOPAD.encode(signature.as_ref()));
        assert!(
            credentials
                .bearer(&headers(&expired), Scope::Mcp, RESOURCE)
                .is_none()
        );
    }

    fn workload_token(subject: &str, resource: &str, nonce: Option<&str>) -> String {
        let token = signed(subject, Scope::Mcp, resource, nonce);
        let (payload, _) = token.rsplit_once('.').unwrap();
        let payload = payload.replacen("gh-oauth1.", "wag-oauth1.", 1);
        let signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, SECRET),
            payload.as_bytes(),
        );
        format!("{payload}.{}", BASE64URL_NOPAD.encode(signature.as_ref()))
    }

    #[test]
    fn workload_tokens_preserve_routing_but_cannot_publish_or_change_audience() {
        let credentials = credentials();
        let token = workload_token("42", RESOURCE, Some(NONCE));
        let headers = headers(&token);
        let identity = credentials.bearer(&headers, Scope::Mcp, RESOURCE).unwrap();
        assert!(identity.is_workload());
        assert_eq!(identity.key(), "github:github-42");
        assert!(!identity.matches_name("github-42"));
        assert!(
            credentials
                .bearer(&headers, Scope::Publish, RESOURCE)
                .is_none()
        );
        assert!(
            credentials
                .bearer(&headers, Scope::Mcp, "https://receiver.example/mcp/other")
                .is_none()
        );
        let missing_grant = workload_token("42", RESOURCE, None);
        assert!(
            credentials
                .bearer(&super::tests::headers(&missing_grant), Scope::Mcp, RESOURCE)
                .is_none()
        );
    }

    #[test]
    fn rejects_nonce_tampering_and_mismatched_grants() {
        let credentials = credentials();
        let token = signed("42", Scope::Mcp, RESOURCE, Some(NONCE));
        let tampered = token.replacen(
            &format!("~{NONCE}."),
            "~ffffffffffffffffffffffffffffffff.",
            1,
        );
        assert_ne!(token, tampered);
        assert!(
            credentials
                .bearer(&headers(&tampered), Scope::Mcp, RESOURCE)
                .is_none()
        );
        assert!(
            credentials
                .bearer(&headers(&token), Scope::Publish, RESOURCE)
                .is_none()
        );
        assert!(
            credentials
                .bearer(&headers(&token), Scope::Mcp, "https://another.example/mcp")
                .is_none()
        );
    }

    #[test]
    fn rejects_signed_malformed_nonce_fields() {
        let credentials = credentials();
        for nonce in [
            String::new(),
            "a".repeat(31),
            "a".repeat(33),
            "A".repeat(32),
            format!("{}g", "a".repeat(31)),
            format!("{NONCE}~extra"),
        ] {
            let token = signed("42", Scope::Mcp, RESOURCE, Some(&nonce));
            assert!(
                credentials
                    .bearer(&headers(&token), Scope::Mcp, RESOURCE)
                    .is_none(),
                "{nonce}"
            );
        }
    }
}
