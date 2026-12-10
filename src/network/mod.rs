//! Network resources and bounded native byte streams. No system proxy changes.
pub(crate) mod io;
pub(crate) mod socks;

use crate::Result;
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};

pub(crate) const PATH: &str = "/network";
pub(crate) const INTERNAL: &str = "/_/network";
pub(crate) const PUBLIC: &str = "/tunnel/_network/";
pub(crate) const PROTOCOL: &str = "ssmcp-network-v1";
pub(crate) const CHUNK: usize = 16 * 1024;
pub(crate) const CONTROL_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Policy {
    #[serde(rename = "type")]
    kind: String,
    pub(crate) enabled: bool,
    pub(crate) hosts: Vec<String>,
    pub(crate) ports: Vec<u16>,
    pub(crate) devices: Vec<String>,
    pub(crate) max_bytes: u64,
    pub(crate) max_connections: usize,
    pub(crate) ttl_secs: u64,
    pub(crate) idle_secs: u64,
    pub(crate) allow_private: bool,
    pub(crate) allow_run: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            kind: "network".into(),
            enabled: false,
            hosts: vec![],
            ports: vec![80, 443],
            devices: vec![],
            max_bytes: 64 * 1024 * 1024,
            max_connections: 8,
            ttl_secs: 300,
            idle_secs: 60,
            allow_private: false,
            allow_run: false,
        }
    }
}
impl Policy {
    pub(crate) fn parse(value: serde_json::Value) -> Result<Self> {
        let p: Self = serde_json::from_value(value)?;
        p.validate()?;
        Ok(p)
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.kind != "network"
            || self.hosts.len() > 128
            || self.ports.len() > 128
            || self.devices.len() > 128
            || self.ports.contains(&0)
            || !(1..=64).contains(&self.max_connections)
            || !(1..=3600).contains(&self.ttl_secs)
            || !(1..=600).contains(&self.idle_secs)
            || !(1..=8 * 1024 * 1024 * 1024).contains(&self.max_bytes)
        {
            return Err("invalid network policy limits".into());
        }
        for host in &self.hosts {
            validate_pattern(host)?;
        }
        for device in &self.devices {
            if device != "*" && device != "default" && !crate::config::valid_publisher(device) {
                return Err("invalid network source device".into());
            }
        }
        if self.enabled
            && (self.hosts.is_empty() || self.devices.is_empty() || self.ports.is_empty())
        {
            return Err(
                "enabled network resources require explicit hosts, ports and devices".into(),
            );
        }
        Ok(())
    }
    pub(crate) fn authorize(&self, grant: &Grant, host: &str, port: u16) -> Result<String> {
        self.validate()?;
        if !self.enabled {
            return Err("network sharing is disabled".into());
        }
        if !self.devices.iter().any(|d| d == "*" || d == &grant.source) {
            return Err("source device is outside the network policy".into());
        }
        let host = normalize_host(host)?;
        if !self.ports.contains(&port)
            || !grant.ports.contains(&port)
            || !matches_host(&self.hosts, &host)
            || !matches_host(&grant.hosts, &host)
        {
            return Err("target is outside the network authorization".into());
        }
        grant.validate()?;
        Ok(host)
    }
    pub(crate) fn bounds(&self, grant: &Grant) -> Result<Grant> {
        grant.validate()?;
        let mut g = grant.clone();
        g.max_bytes = g.max_bytes.min(self.max_bytes);
        g.max_connections = g.max_connections.min(self.max_connections);
        g.ttl_secs = g.ttl_secs.min(self.ttl_secs);
        g.idle_secs = g.idle_secs.min(self.idle_secs);
        Ok(g)
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) hosts: Vec<String>,
    pub(crate) ports: Vec<u16>,
    pub(crate) max_bytes: u64,
    pub(crate) max_connections: usize,
    pub(crate) ttl_secs: u64,
    pub(crate) idle_secs: u64,
}
impl Grant {
    pub(crate) fn validate(&self) -> Result<()> {
        if !valid_id(&self.id)
            || self.hosts.is_empty()
            || self.hosts.len() > 128
            || self.ports.is_empty()
            || self.ports.len() > 128
            || self.ports.contains(&0)
            || !(1..=64).contains(&self.max_connections)
            || !(1..=3600).contains(&self.ttl_secs)
            || !(1..=600).contains(&self.idle_secs)
            || !(1..=8 * 1024 * 1024 * 1024).contains(&self.max_bytes)
            || !(self.source == "default" || crate::config::valid_publisher(&self.source))
        {
            return Err("invalid network grant".into());
        }
        for host in &self.hosts {
            validate_pattern(host)?;
        }
        Ok(())
    }
}
pub(crate) fn random_id() -> Result<String> {
    let random = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
        .map_err(|_| "network identity unavailable")?;
    Ok(data_encoding::HEXLOWER.encode(&random.expose()))
}
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn normalize_host(host: &str) -> Result<String> {
    let host = host.trim_end_matches('.').trim_matches(['[', ']']);
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return Err("provide an ASCII DNS name or IP address".into());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    if host.split('.').any(|p| {
        p.is_empty()
            || p.len() > 63
            || p.starts_with('-')
            || p.ends_with('-')
            || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return Err("invalid target hostname".into());
    }
    // Reject legacy numeric forms that some resolvers interpret as local IPv4.
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || host
            .split('.')
            .any(|p| p.starts_with("0x") || p.starts_with("0X"))
    {
        return Err("ambiguous numeric target".into());
    }
    Ok(host.to_ascii_lowercase())
}
fn validate_pattern(pattern: &str) -> Result<()> {
    if pattern == "*" {
        return Ok(());
    }
    let name = pattern.strip_prefix("*.").unwrap_or(pattern);
    if normalize_host(name)? != name
        || (pattern.starts_with("*.") && name.parse::<IpAddr>().is_ok())
    {
        return Err("network host patterns must be canonical names, IPs, * or *.domain".into());
    }
    Ok(())
}
pub(crate) fn matches_host(patterns: &[String], host: &str) -> bool {
    patterns.iter().any(|p| {
        p == "*"
            || p == host
            || p.strip_prefix("*.").is_some_and(|suffix| {
                host.strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
            })
    })
}

/// Globally routable addresses only by default. Metadata, transition ranges and
/// unspecified/multicast addresses remain blocked even with explicit private access.
pub(crate) fn allowed_ip(ip: IpAddr, allow_private: bool) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            if a == 0 || a >= 224 || (a == 169 && b == 254)
                || (a == 100 && (64..=127).contains(&b)) // CGNAT metadata including 100.100.100.200
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b == 18 || b == 19))
                || (a == 192 && b == 0 && c == 2)
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113)
                || ip == std::net::Ipv4Addr::new(168,63,129,16)
            {
                return false;
            }
            allow_private || !(ip.is_loopback() || ip.is_private() || ip.is_link_local())
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return allowed_ip(v4.into(), allow_private);
            }
            let s = ip.segments();
            if ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unicast_link_local()
                || (s[0] == 0x64 && s[1] == 0xff9b)
                || (s[0] == 0x2001 && (s[1] == 0 || s[1] == 0xdb8))
                || s[0] == 0x2002
                || ip
                    == "fd00:ec2::254"
                        .parse::<std::net::Ipv6Addr>()
                        .expect("metadata address")
            {
                return false;
            }
            if ip.is_loopback() || ip.is_unique_local() {
                return allow_private;
            }
            // Exclude unassigned, IPv4-compatible and translation prefixes.
            (s[0] & 0xe000) == 0x2000
        }
    }
}
pub(crate) async fn resolve(
    policy: &Policy,
    grant: &Grant,
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>> {
    let host = policy.authorize(grant, host, port)?;
    let mut addresses: Vec<_> =
        timeout(Duration::from_secs(10), lookup_host((host.as_str(), port)))
            .await??
            .take(33)
            .collect();
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty()
        || addresses.len() > 32
        || addresses
            .iter()
            .any(|a| !allowed_ip(a.ip(), policy.allow_private))
    {
        return Err("DNS answer contains a forbidden or unavailable address".into());
    }
    Ok(addresses)
}
pub(crate) async fn dial(
    policy: &Policy,
    grant: &Grant,
    host: &str,
    port: u16,
) -> Result<TcpStream> {
    let addresses = resolve(policy, grant, host, port).await?;
    // Dial the validated socket address, never ask the OS to resolve the name again.
    timeout(Duration::from_secs(10), async {
        let mut last = None;
        for address in addresses {
            match TcpStream::connect(address).await {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    return Ok(stream);
                }
                Err(error) => last = Some(error),
            }
        }
        Err::<TcpStream, crate::Error>(
            last.map(crate::Error::from)
                .unwrap_or_else(|| "target unavailable".into()),
        )
    })
    .await?
}

#[cfg(test)]
mod tests;
