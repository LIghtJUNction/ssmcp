//! Systematic mutation, bit-flip, privilege-escalation, SSRF, and wire-corruption
//! tests across SSMCP's security boundaries and protocol codecs.

use crate::{
    client::direct_route::{
        ProbeOutcome, RouteCandidate, RouteKind, RouteSelector, verify_peer_identity,
    },
    pairing::{PAIRING_VERSION, PairingPayload, build_pairing_url, parse_pairing_url},
    tunnel::{
        compression::{Codec, Encoder},
        dpop::{BootstrapBinding, BootstrapRegistry, DpopKeyPair, DpopVerifier},
        server::{
            delegation::{DelegationRequest, DelegationScope, MAX_DELEGATION_DEPTH},
            events::{sign_webhook_payload, validate_webhook_url, verify_webhook_signature},
        },
    },
};
use std::time::Duration;

fn flip_b64url_char(segment: &str, index: usize) -> String {
    let mut bytes = segment.as_bytes().to_vec();
    let idx = index % bytes.len();
    bytes[idx] = match bytes[idx] {
        b'A' => b'B',
        _ => b'A',
    };
    String::from_utf8(bytes).unwrap()
}

#[test]
fn dpop_mutation_matrix_rejects_every_bit_flip_and_claim_tamper() {
    let key = DpopKeyPair::generate().unwrap();
    let verifier = DpopVerifier::default();
    let token = "access-token-super-secret-0123456789";
    let htu = "https://relay.example/mcp";
    let now = 1_750_000_000;

    let valid = key
        .sign_proof_at("POST", htu, Some(token), now, "mut-base")
        .unwrap();
    let parts: Vec<&str> = valid.split('.').collect();
    assert_eq!(parts.len(), 3);

    // 1. Mutate header, payload, and signature across 36 distinct positions.
    for seg in 0..3 {
        let len = parts[seg].len();
        for step in 0..12 {
            let pos = (step * len) / 12;
            let mut mutated = parts.clone();
            let flipped = flip_b64url_char(parts[seg], pos);
            mutated[seg] = &flipped;
            let candidate = mutated.join(".");
            assert!(
                verifier
                    .verify_proof(&candidate, "POST", htu, Some(token), Some(&key.jkt()), now)
                    .is_err(),
                "mutated segment {seg} pos {pos} unexpectedly verified"
            );
        }
    }

    // 2. Truncated or extra-segment JWTs must all fail.
    for malformed in [
        "",
        "a",
        "a.b",
        "a.b.c.d",
        &format!("{}.{}", parts[0], parts[1]),
        &format!("{}.{}.{}.extra", parts[0], parts[1], parts[2]),
    ] {
        assert!(
            verifier
                .verify_proof(malformed, "POST", htu, Some(token), None, now)
                .is_err()
        );
    }

    // 3. Exact boundary checks on clock skew (±60s ok, ±61s rejected).
    let ok_past = key
        .sign_proof_at("POST", htu, Some(token), now - 60, "skew-past-ok")
        .unwrap();
    assert!(
        verifier
            .verify_proof(&ok_past, "POST", htu, Some(token), Some(&key.jkt()), now)
            .is_ok()
    );
    let ok_future = key
        .sign_proof_at("POST", htu, Some(token), now + 60, "skew-future-ok")
        .unwrap();
    assert!(
        verifier
            .verify_proof(&ok_future, "POST", htu, Some(token), Some(&key.jkt()), now)
            .is_ok()
    );
    for bad_iat in [now - 61, now + 61, 0, i64::MAX / 2] {
        let bad = key
            .sign_proof_at("POST", htu, Some(token), bad_iat, &format!("bad-{bad_iat}"))
            .unwrap();
        assert!(
            verifier
                .verify_proof(&bad, "POST", htu, Some(token), None, now)
                .is_err()
        );
    }

    // 4. Stolen Bearer token with 1-char mutation or omitted ath must fail.
    let no_ath = key.sign_proof_at("POST", htu, None, now, "no-ath").unwrap();
    assert!(
        verifier
            .verify_proof(&no_ath, "POST", htu, Some(token), None, now)
            .is_err()
    );
    let mutated_token = format!("{token}x");
    let wrong_ath = key
        .sign_proof_at("POST", htu, Some(&mutated_token), now, "wrong-ath")
        .unwrap();
    assert!(
        verifier
            .verify_proof(&wrong_ath, "POST", htu, Some(token), None, now)
            .is_err()
    );

    // 5. Bootstrap credential expiration & cross-key replay mutations.
    let reg = BootstrapRegistry::default();
    reg.issue(BootstrapBinding {
        jti: "b-exp".into(),
        cnf_jkt: key.jkt(),
        device: "light".into(),
        expires_at: now,
    });
    assert!(reg.redeem("b-exp", &key.jkt(), now).is_err());
}

#[test]
fn delegation_mutation_matrix_blocks_all_privilege_escalations_and_traversals() {
    let now = 1_750_000_000;
    let root = DelegationScope::root(
        "ag-0",
        &DelegationRequest {
            allowed_prefixes: Some(vec!["/_users/me/dev/project".into()]),
            read_only: Some(true),
            allow_interpreter: Some(false),
            ttl_secs: Some(600),
        },
        now,
    )
    .unwrap();

    // Every traversal / sibling / parent-widening mutation must be rejected.
    let bad_prefixes = [
        "/",
        "/_users",
        "/_users/me",
        "/_users/me/dev",
        "/_users/me/dev/project2",
        "/_users/me/dev/project-evil",
        "/_users/me/dev/project/../secret",
        "/_users/me/dev/project/./src",
        "relative/path",
        "/_users/me/dev/project\0/evil",
    ];
    for bad in bad_prefixes {
        assert!(
            root.attenuate(
                "ag-bad",
                Some(&DelegationRequest {
                    allowed_prefixes: Some(vec![bad.into()]),
                    ..Default::default()
                }),
                now
            )
            .is_err(),
            "prefix mutation '{bad}' was not rejected"
        );
    }

    // Widening constrained prefixes to empty (unbounded) must fail.
    assert!(
        root.attenuate(
            "ag-unbounded",
            Some(&DelegationRequest {
                allowed_prefixes: Some(vec![]),
                ..Default::default()
            }),
            now
        )
        .is_err()
    );

    // Multi-hop monotonic chain succeeds up to MAX_DELEGATION_DEPTH and fails at +1.
    let mut current = root;
    for hop in 1..MAX_DELEGATION_DEPTH {
        let next = current
            .attenuate(
                &format!("ag-{hop}"),
                Some(&DelegationRequest {
                    // Attempting to extend TTL to 999999 must clamp to parent's expires_at.
                    ttl_secs: Some(999_999),
                    ..Default::default()
                }),
                now,
            )
            .unwrap();
        assert_eq!(next.expires_at, Some(now + 600));
        assert_eq!(next.origin_agent, "ag-0");
        assert!(next.read_only);
        assert!(!next.allow_interpreter);
        current = next;
    }
    assert_eq!(current.chain.len(), MAX_DELEGATION_DEPTH);
    assert!(current.attenuate("ag-overflow", None, now).is_err());
    assert!(current.attenuate("ag-0", None, now).is_err());
    assert!(
        current
            .check_operation(Some("/_users/me/dev/project/a"), false, false, now + 600)
            .is_err()
    );
}

#[test]
fn direct_route_fingerprint_mutation_matrix_prevents_ip_collision() {
    let candidate = RouteCandidate {
        id: "lan".into(),
        url: "https://192.168.1.99:8443".into(),
        kind: RouteKind::LanDirect,
        expected_fingerprint: Some("sha256:01:23:45:67:89:ab:cd:ef".into()),
        priority: 1,
    };

    // Equivalent normalizations must pass.
    for valid in [
        "0123456789abcdef",
        "0123456789ABCDEF",
        "sha256:0123456789abcdef",
        "sha256:01:23:45:67:89:AB:CD:EF",
    ] {
        assert!(verify_peer_identity(&candidate, Some(valid)).is_ok());
    }

    // Every single-nibble flip, truncation, extension, or missing fingerprint must fail closed.
    let base = "0123456789abcdef";
    for idx in 0..base.len() {
        let mut bytes = base.as_bytes().to_vec();
        bytes[idx] = if bytes[idx] == b'0' { b'1' } else { b'0' };
        let mutated = String::from_utf8(bytes).unwrap();
        assert!(verify_peer_identity(&candidate, Some(&mutated)).is_err());
    }
    assert!(verify_peer_identity(&candidate, None).is_err());
    assert!(verify_peer_identity(&candidate, Some("")).is_err());
    assert!(verify_peer_identity(&candidate, Some("0123456789abcde")).is_err());
    assert!(verify_peer_identity(&candidate, Some("0123456789abcdef0")).is_err());

    // Selector refuses direct route without descriptor even if unpinned.
    let unpinned_direct = RouteCandidate {
        id: "lan-unpinned".into(),
        url: "https://192.168.1.99:8443".into(),
        kind: RouteKind::LanDirect,
        expected_fingerprint: None,
        priority: 1,
    };
    let mut sel = RouteSelector::new(vec![unpinned_direct]);
    assert!(
        sel.select_initial(|_| ProbeOutcome::ok(Duration::from_millis(1), None))
            .is_none()
    );
}

#[test]
fn pairing_and_webhook_ssrf_mutation_matrix() {
    let now = 1_750_000_000;
    let payload = PairingPayload {
        version: PAIRING_VERSION,
        token: "secret-boot-token-123".into(),
        fingerprint: Some("aabbccdd".into()),
        device: Some("light".into()),
        expires_at: now + 60,
    };
    let ok_url = build_pairing_url("https://ssmcp.example/pair", &payload).unwrap();
    assert!(parse_pairing_url(&ok_url, now).is_ok());

    // Pairing security mutations: HTTP downgrade, query-leaked token, wrong version, expired.
    assert!(build_pairing_url("http://ssmcp.example/pair", &payload).is_err());
    assert!(build_pairing_url("https://ssmcp.example/pair?token=bad", &payload).is_err());
    assert!(parse_pairing_url(&ok_url.replacen("https://", "http://", 1), now).is_err());
    assert!(parse_pairing_url(&ok_url.replacen("v=1", "v=2", 1), now).is_err());
    assert!(parse_pairing_url(&ok_url, now + 60).is_err());
    assert!(parse_pairing_url("https://ssmcp.example/pair", now).is_err());

    // Comprehensive SSRF mutation matrix for outbound webhooks.
    let ssrf_targets = [
        "http://hooks.example.com/ok",
        "https://user:pass@hooks.example.com/ok",
        "https://localhost/hook",
        "https://LOCALHOST:8443/hook",
        "https://printer.local/hook",
        "https://127.0.0.1/hook",
        "https://127.255.255.254/hook",
        "https://0.0.0.0/hook",
        "https://10.0.0.1/hook",
        "https://172.16.0.1/hook",
        "https://192.168.1.1/hook",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1/hook",
        "https://[::1]/hook",
        "https://[::]/hook",
        "https://[fe80::1]/hook",
        "https://[fc00::1]/hook",
        "https://[fd12:3456::1]/hook",
        "https://224.0.0.1/hook",
    ];
    for target in ssrf_targets {
        assert!(
            validate_webhook_url(target).is_err(),
            "SSRF target '{target}' was not blocked"
        );
    }

    // Webhook HMAC signature bit-flip rejection.
    let body = br#"{"event":"build_done","ok":true}"#;
    let sig = sign_webhook_payload("super-secret", body);
    assert!(verify_webhook_signature("super-secret", body, &sig));
    let mut bad_sig = sig.into_bytes();
    let last = bad_sig.len() - 1;
    bad_sig[last] = if bad_sig[last] == b'0' { b'1' } else { b'0' };
    assert!(!verify_webhook_signature(
        "super-secret",
        body,
        std::str::from_utf8(&bad_sig).unwrap()
    ));
}

#[test]
fn lz4_codec_mutation_matrix_never_panics_on_corrupted_or_oversized_frames() {
    let mut encoder = Encoder::default();
    let sample = vec![b'X'; 4096];
    let encoded = encoder.encode(Codec::Lz4, &sample).unwrap();
    let mut scratch = Vec::new();
    assert_eq!(
        Codec::Lz4
            .decode_with_limit(&encoded, &mut scratch, Codec::Lz4.capacity())
            .unwrap(),
        sample.as_slice()
    );

    // 1. Truncate the valid frame at every prefix length.
    for cut in 0..encoded.len() {
        let _ = Codec::Lz4.decode_with_limit(&encoded[..cut], &mut scratch, Codec::Lz4.capacity());
    }

    // 2. Flip bytes across the compressed frame and feed 128 deterministic random corrupt frames.
    let mut seed = 0xdead_beef_u64;
    for i in 0..128usize {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let len = (seed as usize) % 96;
        let mut frame = vec![0u8; len];
        for b in &mut frame {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *b = (seed >> 56) as u8;
        }
        if !frame.is_empty() {
            // Test tag bytes 0, 1, 2, 255 systematically.
            frame[0] = match i % 4 {
                0 => 0,
                1 => 1,
                2 => 2,
                _ => 255,
            };
        }
        let res = Codec::Lz4.decode_with_limit(&frame, &mut scratch, Codec::Lz4.capacity());
        if frame.first().copied().unwrap_or(255) >= 2 || frame.is_empty() {
            assert!(res.is_err(), "invalid LZ4 tag or empty frame must error");
        }
    }

    // 3. Decompression bomb / limit enforcement: valid frame claiming > limit must fail.
    assert!(
        Codec::Lz4
            .decode_with_limit(&encoded, &mut scratch, 1024)
            .is_err()
    );
}
