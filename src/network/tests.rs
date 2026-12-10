use super::io::{Metered, Usage};
use super::*;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

fn grant() -> Grant {
    Grant {
        id: "a".repeat(32),
        source: "source".into(),
        hosts: vec!["example.com".into()],
        ports: vec![443],
        max_bytes: 4096,
        max_connections: 2,
        ttl_secs: 60,
        idle_secs: 10,
    }
}
#[test]
fn sharing_defaults_off_and_requires_explicit_scope() {
    let p = Policy::default();
    assert!(!p.enabled);
    assert!(!p.allow_run);
    assert!(p.authorize(&grant(), "example.com", 443).is_err());
    assert!(Policy { enabled: true, ..p }.validate().is_err());
}
#[test]
fn host_scope_and_ports_cannot_be_widened_by_a_grant() {
    let p = Policy {
        enabled: true,
        hosts: vec!["*.example.com".into()],
        devices: vec!["source".into()],
        ..Policy::default()
    };
    let mut g = grant();
    g.hosts = vec!["*".into()];
    assert!(p.authorize(&g, "api.example.com", 443).is_ok());
    for host in [
        "example.com",
        "example.com.attacker.test",
        "badexample.com",
        "api.example.com@attacker.test",
    ] {
        assert!(p.authorize(&g, host, 443).is_err(), "{host}");
    }
    assert!(p.authorize(&g, "api.example.com", 22).is_err());
    g.source = "different".into();
    assert!(p.authorize(&g, "api.example.com", 443).is_err());
}
#[test]
fn ssrf_metadata_and_transition_addresses_are_rejected() {
    for ip in [
        "0.0.0.0",
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.0.1",
        "169.254.169.254",
        "100.100.100.200",
        "168.63.129.16",
        "224.0.0.1",
        "255.255.255.255",
        "192.0.2.1",
        "198.18.0.1",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fd12::1",
        "fd00:ec2::254",
        "ff02::1",
        "64:ff9b::a9fe:a9fe",
        "2002:7f00:1::",
        "2001:db8::1",
        "2001::1",
    ] {
        assert!(!allowed_ip(ip.parse().unwrap(), false), "{ip}");
    }
    for ip in [
        "169.254.169.254",
        "100.100.100.200",
        "168.63.129.16",
        "fd00:ec2::254",
        "::ffff:169.254.169.254",
        "64:ff9b::a9fe:a9fe",
    ] {
        assert!(!allowed_ip(ip.parse().unwrap(), true), "{ip}");
    }
    for ip in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
        assert!(allowed_ip(ip.parse().unwrap(), false), "{ip}");
    }
    assert!(allowed_ip("127.0.0.1".parse().unwrap(), true));
}
#[test]
fn names_and_limits_are_canonical_and_bounded() {
    for host in [
        "2130706433",
        "127.1",
        "0177.0.0.1",
        "0x7f.0.0.1",
        "foo/bar",
        "foo%00.test",
        "foo@bar",
        "a:b",
        "a..test",
    ] {
        assert!(normalize_host(host).is_err(), "{host}");
    }
    assert_eq!(normalize_host("EXAMPLE.COM.").unwrap(), "example.com");
    assert_eq!(normalize_host("[::1]").unwrap(), "::1");
    let mut g = grant();
    g.max_bytes = 0;
    assert!(g.validate().is_err());
    g = grant();
    g.ttl_secs = 3601;
    assert!(g.validate().is_err());
    g = grant();
    g.max_connections = 65;
    assert!(g.validate().is_err());
}
#[tokio::test]
async fn remote_resolution_checks_all_addresses_before_connecting() {
    let p = Policy {
        enabled: true,
        hosts: vec!["localhost".into()],
        devices: vec!["source".into()],
        ..Policy::default()
    };
    let mut g = grant();
    g.hosts = vec!["localhost".into()];
    assert!(resolve(&p, &g, "localhost", 443).await.is_err());
}
#[tokio::test]
async fn byte_quota_is_shared_and_exact_across_both_directions() {
    let mut g = grant();
    g.max_bytes = 10;
    let usage = Usage::new(&g);
    let (socket, mut peer) = duplex(64);
    let mut socket = Metered {
        inner: socket,
        usage: usage.clone(),
    };
    peer.write_all(b"reply").await.unwrap();
    let mut bytes = [0; 5];
    socket.read_exact(&mut bytes).await.unwrap();
    socket.write_all(b"hello").await.unwrap();
    assert_eq!(usage.sent.load(Ordering::Relaxed), 5);
    assert_eq!(usage.received.load(Ordering::Relaxed), 5);
    assert!(socket.write_all(b"x").await.is_err());
    peer.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"hello");
}
#[tokio::test]
async fn half_close_preserves_the_other_direction_and_count() {
    let usage = Usage::new(&grant());
    let (socket, mut peer) = duplex(64);
    let mut socket = Metered {
        inner: socket,
        usage: usage.clone(),
    };
    socket.write_all(b"request").await.unwrap();
    socket.shutdown().await.unwrap();
    let mut received = Vec::new();
    peer.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, b"request");
    peer.write_all(b"reply after FIN").await.unwrap();
    peer.shutdown().await.unwrap();
    received.clear();
    socket.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, b"reply after FIN");
    assert_eq!(usage.sent.load(Ordering::Relaxed), 7);
    assert_eq!(usage.received.load(Ordering::Relaxed), 15);
}
#[tokio::test(start_paused = true)]
async fn lease_expiry_idle_and_cancellation_release_waiters() {
    let mut g = grant();
    g.idle_secs = 2;
    let usage = Usage::new(&g);
    usage.ended().await;
    assert!(!usage.live());
    let usage = Usage::new(&grant());
    usage.cancel.cancel();
    usage.ended().await;
    assert!(!usage.live());
    let mut g = grant();
    g.ttl_secs = 1;
    let usage = Usage::new(&g);
    usage.ended().await;
    assert!(!usage.live());
}
#[tokio::test]
async fn socks_rejects_unauthenticated_clients_and_udp() {
    let (mut client, mut server) = duplex(128);
    let task = tokio::spawn(async move { socks::target(&mut server, "secret").await });
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut reply = [0; 2];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply, [5, 255]);
    assert!(task.await.unwrap().is_err());
    let (mut client, mut server) = duplex(128);
    let task = tokio::spawn(async move { socks::target(&mut server, "secret").await });
    client.write_all(&[5, 1, 2]).await.unwrap();
    client.read_exact(&mut reply).await.unwrap();
    client.write_all(b"\x01\x05ssmcp\x06secret").await.unwrap();
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply, [1, 0]);
    client.write_all(&[5, 3, 0, 1]).await.unwrap();
    let mut result = [0; 10];
    client.read_exact(&mut result).await.unwrap();
    assert_eq!(result[1], 7);
    assert!(task.await.unwrap().is_err());
}
