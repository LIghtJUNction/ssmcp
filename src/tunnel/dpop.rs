#![allow(dead_code)]
//! RFC 9449-style Demonstrating Proof-of-Possession (DPoP) with Ed25519 keys.
//!
//! Lowers the trust boundary of central/edge Relays: even if a Bearer token or
//! bootstrap credential leaks on a Relay node or log, it cannot be replayed
//! without the client's local Ed25519 private key.

use axum::http::{HeaderMap, header};
use data_encoding::BASE64URL_NOPAD;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{Result, sync::MutexExt};

pub(crate) const DPOP_HEADER: &str = "dpop";
const DPOP_TYP: &str = "dpop+jwt";
const DPOP_ALG: &str = "EdDSA";
const MAX_CLOCK_SKEW_SECS: i64 = 60;
const REPLAY_TTL_SECS: i64 = 120;
const MAX_REPLAY_ENTRIES: usize = 4096;
const MAX_PROOF_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedDpop {
    pub(crate) jkt: String,
    pub(crate) jti: String,
    pub(crate) iat: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DpopError(pub(crate) &'static str);

impl std::fmt::Display for DpopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DpopError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OkpJwk {
    kty: String,
    crv: String,
    x: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct DpopHeader {
    typ: String,
    alg: String,
    jwk: OkpJwk,
}

#[derive(Debug, Serialize, Deserialize)]
struct DpopClaims {
    jti: String,
    htm: String,
    htu: String,
    iat: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ath: Option<String>,
}

/// Client-side Ed25519 DPoP keypair for signing proofs of possession.
pub(crate) struct DpopKeyPair {
    inner: Ed25519KeyPair,
}

impl DpopKeyPair {
    pub(crate) fn generate() -> Result<Self> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "failed to generate Ed25519 DPoP keypair")?;
        let inner = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| "failed to parse generated Ed25519 keypair")?;
        Ok(Self { inner })
    }

    /// RFC 7638 canonical JWK thumbprint (`jkt`) of the Ed25519 public key.
    pub(crate) fn jkt(&self) -> String {
        let x = BASE64URL_NOPAD.encode(self.inner.public_key().as_ref());
        jwk_thumbprint(&x)
    }

    pub(crate) fn sign_proof(
        &self,
        htm: &str,
        htu: &str,
        access_token: Option<&str>,
    ) -> Result<String> {
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "failed to generate DPoP jti")?;
        let jti = BASE64URL_NOPAD.encode(&nonce);
        let iat = now_unix_secs();
        self.sign_proof_at(htm, htu, access_token, iat, &jti)
    }

    pub(crate) fn sign_proof_at(
        &self,
        htm: &str,
        htu: &str,
        access_token: Option<&str>,
        iat: i64,
        jti: &str,
    ) -> Result<String> {
        let header = DpopHeader {
            typ: DPOP_TYP.to_owned(),
            alg: DPOP_ALG.to_owned(),
            jwk: OkpJwk {
                kty: "OKP".to_owned(),
                crv: "Ed25519".to_owned(),
                x: BASE64URL_NOPAD.encode(self.inner.public_key().as_ref()),
            },
        };
        let claims = DpopClaims {
            jti: jti.to_owned(),
            htm: htm.to_ascii_uppercase(),
            htu: normalize_htu(htu).ok_or("invalid DPoP htu URI")?,
            iat,
            ath: access_token.map(token_hash),
        };
        let header_b64 = BASE64URL_NOPAD.encode(&serde_json::to_vec(&header)?);
        let claims_b64 = BASE64URL_NOPAD.encode(&serde_json::to_vec(&claims)?);
        let signing_input = format!("{header_b64}.{claims_b64}");
        let sig = self.inner.sign(signing_input.as_bytes());
        let sig_b64 = BASE64URL_NOPAD.encode(sig.as_ref());
        Ok(format!("{signing_input}.{sig_b64}"))
    }
}

/// One-time bootstrap credential bound to a client's public key thumbprint (`cnf_jkt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootstrapBinding {
    pub(crate) jti: String,
    pub(crate) cnf_jkt: String,
    pub(crate) device: String,
    pub(crate) expires_at: i64,
}

#[derive(Default)]
pub(crate) struct BootstrapRegistry {
    pending: Mutex<HashMap<String, BootstrapBinding>>,
}

impl BootstrapRegistry {
    pub(crate) fn issue(&self, binding: BootstrapBinding) {
        let now = now_unix_secs();
        let mut map = self.pending.lock_unpoisoned();
        map.retain(|_, entry| entry.expires_at > now);
        map.insert(binding.jti.clone(), binding);
    }

    /// Atomically consume a one-time bootstrap credential only if the presenting
    /// DPoP proof's public key thumbprint matches `cnf_jkt`.
    pub(crate) fn redeem(
        &self,
        bootstrap_jti: &str,
        presented_jkt: &str,
        now_unix: i64,
    ) -> std::result::Result<BootstrapBinding, DpopError> {
        let mut map = self.pending.lock_unpoisoned();
        let Some(entry) = map.get(bootstrap_jti) else {
            return Err(DpopError(
                "unknown or already consumed bootstrap credential",
            ));
        };
        if entry.expires_at <= now_unix {
            map.remove(bootstrap_jti);
            return Err(DpopError("bootstrap credential expired"));
        }
        if !constant_time_eq(entry.cnf_jkt.as_bytes(), presented_jkt.as_bytes()) {
            return Err(DpopError("bootstrap credential key thumbprint mismatch"));
        }
        map.remove(bootstrap_jti).ok_or(DpopError(
            "unknown or already consumed bootstrap credential",
        ))
    }
}

/// Verifier with bounded `jti` replay protection for local `ssmcpd` enforcement.
#[derive(Default)]
pub(crate) struct DpopVerifier {
    seen_jti: Mutex<HashMap<String, i64>>,
}

impl DpopVerifier {
    /// Verify an optional `DPoP` HTTP request header. Returns `Ok(None)` when no
    /// `DPoP` header is sent (preserving full backwards compatibility with legacy
    /// Bearer clients), or `Ok(Some(VerifiedDpop))` when valid.
    pub(crate) fn verify_request_header(
        &self,
        headers: &HeaderMap,
        method: &str,
        target_htu: &str,
    ) -> std::result::Result<Option<VerifiedDpop>, DpopError> {
        let mut values = headers.get_all(DPOP_HEADER).iter();
        let Some(first) = values.next() else {
            return Ok(None);
        };
        if values.next().is_some() {
            return Err(DpopError("multiple DPoP headers are not allowed"));
        }
        let proof = first
            .to_str()
            .map_err(|_| DpopError("invalid DPoP header encoding"))?;
        let token = extract_auth_token(headers);
        self.verify_proof(proof, method, target_htu, token, None, now_unix_secs())
            .map(Some)
    }

    pub(crate) fn verify_proof(
        &self,
        proof: &str,
        expected_htm: &str,
        expected_htu: &str,
        access_token: Option<&str>,
        expected_jkt: Option<&str>,
        now_unix: i64,
    ) -> std::result::Result<VerifiedDpop, DpopError> {
        if proof.is_empty() || proof.len() > MAX_PROOF_BYTES {
            return Err(DpopError("invalid DPoP proof length"));
        }
        let mut parts = proof.split('.');
        let (Some(header_b64), Some(claims_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(DpopError("malformed DPoP JWT"));
        };

        let header_bytes = BASE64URL_NOPAD
            .decode(header_b64.as_bytes())
            .map_err(|_| DpopError("invalid DPoP header base64url"))?;
        let header: DpopHeader = serde_json::from_slice(&header_bytes)
            .map_err(|_| DpopError("invalid DPoP header JSON"))?;
        if header.typ != DPOP_TYP || header.alg != DPOP_ALG {
            return Err(DpopError("unsupported DPoP typ or alg"));
        }
        if header.jwk.kty != "OKP" || header.jwk.crv != "Ed25519" {
            return Err(DpopError("unsupported DPoP JWK key type"));
        }

        let public_key_bytes = BASE64URL_NOPAD
            .decode(header.jwk.x.as_bytes())
            .map_err(|_| DpopError("invalid DPoP public key encoding"))?;
        if public_key_bytes.len() != 32 {
            return Err(DpopError("invalid Ed25519 public key length"));
        }
        let sig_bytes = BASE64URL_NOPAD
            .decode(sig_b64.as_bytes())
            .map_err(|_| DpopError("invalid DPoP signature encoding"))?;
        let signing_input = format!("{header_b64}.{claims_b64}");
        UnparsedPublicKey::new(&ED25519, &public_key_bytes)
            .verify(signing_input.as_bytes(), &sig_bytes)
            .map_err(|_| DpopError("DPoP signature verification failed"))?;

        let claims_bytes = BASE64URL_NOPAD
            .decode(claims_b64.as_bytes())
            .map_err(|_| DpopError("invalid DPoP claims base64url"))?;
        let claims: DpopClaims = serde_json::from_slice(&claims_bytes)
            .map_err(|_| DpopError("invalid DPoP claims JSON"))?;

        if claims.jti.is_empty() || claims.jti.len() > 128 {
            return Err(DpopError("invalid DPoP jti"));
        }
        if !claims.htm.eq_ignore_ascii_case(expected_htm) {
            return Err(DpopError("DPoP htm mismatch"));
        }
        let expected_htu = normalize_htu(expected_htu).ok_or(DpopError("invalid target htu"))?;
        let claim_htu = normalize_htu(&claims.htu).ok_or(DpopError("invalid claim htu"))?;
        if claim_htu != expected_htu {
            return Err(DpopError("DPoP htu mismatch"));
        }
        if (now_unix - claims.iat).abs() > MAX_CLOCK_SKEW_SECS {
            return Err(DpopError("DPoP iat outside allowed clock skew"));
        }
        if let Some(token) = access_token {
            let expected_ath = token_hash(token);
            let Some(actual_ath) = claims.ath.as_deref() else {
                return Err(DpopError("missing DPoP ath token binding"));
            };
            if !constant_time_eq(expected_ath.as_bytes(), actual_ath.as_bytes()) {
                return Err(DpopError("DPoP ath token binding mismatch"));
            }
        }

        let jkt = jwk_thumbprint(&header.jwk.x);
        if let Some(bound_jkt) = expected_jkt
            && !constant_time_eq(bound_jkt.as_bytes(), jkt.as_bytes())
        {
            return Err(DpopError("DPoP key thumbprint does not match bound key"));
        }

        // Enforce single-use jti replay protection.
        let replay_key = format!("{jkt}:{}", claims.jti);
        let mut seen = self.seen_jti.lock_unpoisoned();
        seen.retain(|_, exp| *exp > now_unix);
        if seen.contains_key(&replay_key) {
            return Err(DpopError("replayed DPoP jti"));
        }
        if seen.len() >= MAX_REPLAY_ENTRIES {
            // Drop oldest entry when bounded cache is full.
            if let Some(oldest_key) = seen
                .iter()
                .min_by_key(|(_, exp)| *exp)
                .map(|(k, _)| k.clone())
            {
                seen.remove(&oldest_key);
            }
        }
        seen.insert(replay_key, now_unix + REPLAY_TTL_SECS);

        Ok(VerifiedDpop {
            jkt,
            jti: claims.jti,
            iat: claims.iat,
        })
    }
}

fn jwk_thumbprint(x: &str) -> String {
    // RFC 7638 lexicographically sorted required members for OKP: crv, kty, x.
    let canonical = format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{x}"}}"#);
    BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, canonical.as_bytes()).as_ref())
}

fn token_hash(token: &str) -> String {
    BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, token.as_bytes()).as_ref())
}

fn normalize_htu(raw: &str) -> Option<String> {
    let mut parsed = url::Url::parse(raw).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

fn extract_auth_token(headers: &HeaderMap) -> Option<&str> {
    let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = auth.split_once(char::is_whitespace)?;
    if scheme.eq_ignore_ascii_case("Bearer") || scheme.eq_ignore_ascii_case("DPoP") {
        let token = token.trim();
        (!token.is_empty()).then_some(token)
    } else {
        None
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_dpop_proof_verifies_and_blocks_replay_and_tampering() {
        let key = DpopKeyPair::generate().unwrap();
        let verifier = DpopVerifier::default();
        let token = "secret-bearer-token-xyz";
        let htu = "https://relay.example/mcp";
        let now = 1_700_000_000;

        let proof = key
            .sign_proof_at("POST", htu, Some(token), now, "nonce-1")
            .unwrap();
        let verified = verifier
            .verify_proof(
                &proof,
                "POST",
                "https://relay.example/mcp?foo=bar",
                Some(token),
                Some(&key.jkt()),
                now,
            )
            .unwrap();
        assert_eq!(verified.jkt, key.jkt());
        assert_eq!(verified.jti, "nonce-1");

        // Replaying the exact same proof fails.
        assert_eq!(
            verifier
                .verify_proof(&proof, "POST", htu, Some(token), None, now)
                .unwrap_err()
                .0,
            "replayed DPoP jti"
        );

        // Using a stolen token with an attacker's key fails bound jkt check.
        let attacker = DpopKeyPair::generate().unwrap();
        let forged = attacker
            .sign_proof_at("POST", htu, Some(token), now, "nonce-2")
            .unwrap();
        assert_eq!(
            verifier
                .verify_proof(&forged, "POST", htu, Some(token), Some(&key.jkt()), now)
                .unwrap_err()
                .0,
            "DPoP key thumbprint does not match bound key"
        );

        // Wrong HTTP method or URI fails.
        let proof3 = key
            .sign_proof_at("GET", htu, Some(token), now, "nonce-3")
            .unwrap();
        assert_eq!(
            verifier
                .verify_proof(&proof3, "POST", htu, Some(token), None, now)
                .unwrap_err()
                .0,
            "DPoP htm mismatch"
        );

        // Missing or wrong token binding (ath) fails.
        let proof4 = key
            .sign_proof_at("POST", htu, Some("other-token"), now, "nonce-4")
            .unwrap();
        assert_eq!(
            verifier
                .verify_proof(&proof4, "POST", htu, Some(token), None, now)
                .unwrap_err()
                .0,
            "DPoP ath token binding mismatch"
        );

        // Expired timestamp fails.
        let stale = key
            .sign_proof_at("POST", htu, Some(token), now - 120, "nonce-5")
            .unwrap();
        assert_eq!(
            verifier
                .verify_proof(&stale, "POST", htu, Some(token), None, now)
                .unwrap_err()
                .0,
            "DPoP iat outside allowed clock skew"
        );
    }

    #[test]
    fn bootstrap_credential_is_single_use_and_bound_to_jkt() {
        let key = DpopKeyPair::generate().unwrap();
        let attacker = DpopKeyPair::generate().unwrap();
        let registry = BootstrapRegistry::default();
        let now = 1_700_000_000;
        registry.issue(BootstrapBinding {
            jti: "boot-1".into(),
            cnf_jkt: key.jkt(),
            device: "light".into(),
            expires_at: now + 60,
        });

        // Wrong key cannot redeem it (and does not consume it).
        assert_eq!(
            registry
                .redeem("boot-1", &attacker.jkt(), now)
                .unwrap_err()
                .0,
            "bootstrap credential key thumbprint mismatch"
        );

        // Legitimate holder redeems once.
        let redeemed = registry.redeem("boot-1", &key.jkt(), now).unwrap();
        assert_eq!(redeemed.device, "light");

        // Second redemption fails (one-time).
        assert_eq!(
            registry.redeem("boot-1", &key.jkt(), now).unwrap_err().0,
            "unknown or already consumed bootstrap credential"
        );
    }
}
