// Private client-side authorization plan for an opt-in Meter owner pilot.
// Not connected to a CLI, receiver, process launcher, or ordinary OAuth cache.
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    num::NonZeroU16,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Publisher,
    Consumer,
}

impl Role {
    pub fn scope(self) -> &'static str {
        match self {
            Self::Publisher => "publish",
            Self::Consumer => "mcp",
        }
    }

    pub fn state_folder(self) -> &'static str {
        match self {
            Self::Publisher => "publish",
            Self::Consumer => "consume",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Device,
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    InvalidClient,
    SameClient,
    WrongIssuer,
    WrongResource,
    UnsupportedFlow,
    WrongRegistration,
}

pub struct PilotProfile<'a> {
    // Canonical issuer URI from operator configuration. Upstream issuer
    // discovery and TLS verification must already have succeeded.
    issuer: &'a str,
    publisher_client: &'a str,
    consumer_client: &'a str,
    consumer_callback_port: NonZeroU16,
}

pub struct Approved {
    role: Role,
    expected_client: String,
    cache_identity: [String; 6],
    callback: Option<NonZeroU16>,
}

impl<'a> PilotProfile<'a> {
    pub fn new(
        issuer: &'a str,
        publisher_client: &'a str,
        consumer_client: &'a str,
        consumer_callback_port: NonZeroU16,
    ) -> Result<Self, Denied> {
        let valid_client = |value: &str| {
            !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())
        };
        if !valid_client(publisher_client) || !valid_client(consumer_client) {
            return Err(Denied::InvalidClient);
        }
        if publisher_client == consumer_client {
            return Err(Denied::SameClient);
        }
        Ok(Self {
            issuer,
            publisher_client,
            consumer_client,
            consumer_callback_port,
        })
    }

    /// The caller supplies structured, validated discovery data: canonical
    /// issuer, resource verifying to that issuer/origin and the parsed URL path.
    pub fn request(
        &self,
        role: Role,
        flow: Flow,
        verified_issuer: &str,
        resource_at_verified_origin: bool,
        resource_path: &str,
        selected_owner: &str,
    ) -> Result<Approved, Denied> {
        if self.issuer != verified_issuer {
            return Err(Denied::WrongIssuer);
        }
        let valid_owner = !selected_owner.is_empty()
            && selected_owner.len() <= 128
            && selected_owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !resource_at_verified_origin
            || !valid_owner
            || match role {
                Role::Publisher => resource_path.strip_prefix("/tunnel/") != Some(selected_owner),
                Role::Consumer => resource_path != "/mcp",
            }
        {
            return Err(Denied::WrongResource);
        }
        let (expected_client, callback) = match (role, flow) {
            (Role::Publisher, Flow::Device) => (self.publisher_client, None),
            (Role::Consumer, Flow::Browser) => {
                (self.consumer_client, Some(self.consumer_callback_port))
            }
            _ => return Err(Denied::UnsupportedFlow),
        };
        Ok(Approved {
            role,
            expected_client: expected_client.into(),
            cache_identity: [
                verified_issuer.into(),
                resource_path.into(),
                selected_owner.into(),
                role.scope().into(),
                expected_client.into(),
                callback.map(|port| port.to_string()).unwrap_or_default(),
            ],
            callback,
        })
    }
}

impl Approved {
    pub(super) fn enrolled_client(&self) -> &str {
        &self.expected_client
    }

    /// The ID is public and exact; do not infer approval from a label.
    pub fn request_parameters(
        &self,
        registered_client: &str,
    ) -> Result<[(&'static str, &'static str); 2], Denied> {
        if !self.client_matches(registered_client) {
            return Err(Denied::WrongRegistration);
        }
        Ok([("scope", self.role.scope()), ("owner_terminal", "1")])
    }

    /// Check the loaded terminal-only credential before any refresh. Changing
    /// the enrolled ID must never refresh a previous or ordinary credential.
    pub fn client_matches(&self, client_id: &str) -> bool {
        client_id == self.expected_client
    }

    // Do not reuse the ordinary issuer key (it may ignore a same-origin issuer
    // path). Hash full canonical issuer, role, owner, resource, client and redirect.
    pub(super) fn credential_key(&self) -> String {
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(b"SSMCP owner terminal OAuth v1\0");
        for field in &self.cache_identity {
            digest.update(&(field.len() as u64).to_be_bytes());
            digest.update(field.as_bytes());
        }
        data_encoding::BASE64URL_NOPAD.encode(digest.finish().as_ref())
    }

    /// Keep these files out of the ordinary account/reuse/logout scans.
    pub fn state_directory(&self, state_home: &Path) -> PathBuf {
        state_home
            .join("owner-terminal-v1")
            .join(self.role.state_folder())
    }

    pub fn browser_redirect(&self) -> Option<String> {
        self.callback
            .map(|port| format!("http://127.0.0.1:{port}/callback"))
    }

    /// No ephemeral port, address-family fallback, wildcard binding, forward,
    /// or alternate redirect on a busy port.
    pub fn bind_browser(&self) -> io::Result<TcpListener> {
        let port = self.callback.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "not a browser consent flow")
        })?;
        TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.get()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ISSUER: &str = "https://fixture.invalid/ssmcp";
    fn profile(port: u16) -> PilotProfile<'static> {
        PilotProfile::new(
            ISSUER,
            "fixture-publisher",
            "fixture-consumer",
            NonZeroU16::new(port).unwrap(),
        )
        .unwrap()
    }
    fn publisher(approved: &PilotProfile<'static>) -> Approved {
        approved
            .request(
                Role::Publisher,
                Flow::Device,
                ISSUER,
                true,
                "/tunnel/alice",
                "alice",
            )
            .unwrap()
    }
    fn consumer(approved: &PilotProfile<'static>) -> Approved {
        approved
            .request(Role::Consumer, Flow::Browser, ISSUER, true, "/mcp", "alice")
            .unwrap()
    }

    #[test]
    fn exact_role_and_consent_only() {
        let approved = profile(45124);
        assert_eq!(
            publisher(&approved)
                .request_parameters("fixture-publisher")
                .unwrap(),
            [("scope", "publish"), ("owner_terminal", "1")]
        );
        assert_eq!(
            consumer(&approved)
                .request_parameters("fixture-consumer")
                .unwrap(),
            [("scope", "mcp"), ("owner_terminal", "1")]
        );
        assert_eq!(publisher(&approved).browser_redirect(), None);
        assert_eq!(
            consumer(&approved).browser_redirect().as_deref(),
            Some("http://127.0.0.1:45124/callback")
        );
    }

    #[test]
    fn reversed_or_unenrolled_grant_always_denied() {
        let approved = profile(45124);
        let publisher = publisher(&approved);
        let consumer = consumer(&approved);
        assert_eq!(
            publisher.request_parameters("fixture-consumer"),
            Err(Denied::WrongRegistration)
        );
        assert_eq!(
            consumer.request_parameters("fixture-publisher"),
            Err(Denied::WrongRegistration)
        );
        assert_eq!(
            consumer.request_parameters("previous-consumer"),
            Err(Denied::WrongRegistration)
        );
        assert!(!consumer.client_matches("plain-mcp-fixture"));
        assert!(!consumer.client_matches("Fixture-consumer"));
        assert!(consumer.client_matches("fixture-consumer"));
        assert_eq!(consumer.enrolled_client(), "fixture-consumer");
        assert!(matches!(
            PilotProfile::new(ISSUER, "same", "same", NonZeroU16::new(45124).unwrap()),
            Err(Denied::SameClient)
        ));
        assert!(matches!(
            PilotProfile::new(ISSUER, "bad client", "con", NonZeroU16::new(45124).unwrap()),
            Err(Denied::InvalidClient)
        ));
    }

    #[test]
    fn do_not_reuse_ordinary_or_opposite_role_store() {
        let approved = profile(45124);
        let home = Path::new("state");
        let ordinary = home.join("publisher-auth");
        let publish = publisher(&approved).state_directory(home);
        let consume = consumer(&approved).state_directory(home);
        assert_eq!(publish, home.join("owner-terminal-v1").join("publish"));
        assert_eq!(consume, home.join("owner-terminal-v1").join("consume"));
        assert!(!publish.starts_with(&ordinary) && !consume.starts_with(ordinary));
        assert_ne!(publish, consume);
        assert_ne!(
            publisher(&approved).credential_key(),
            consumer(&approved).credential_key()
        );
        assert_ne!(
            consumer(&approved).credential_key(),
            consumer(&profile(45125)).credential_key()
        );
        let another = approved
            .request(Role::Consumer, Flow::Browser, ISSUER, true, "/mcp", "bob")
            .unwrap();
        assert_ne!(
            consumer(&approved).credential_key(),
            another.credential_key()
        );
    }

    #[test]
    fn reject_noncanonical_boundaries() {
        let approved = profile(45124);
        assert!(matches!(
            approved.request(
                Role::Consumer,
                Flow::Browser,
                "https://fixture.invalid/",
                true,
                "/mcp",
                "alice"
            ),
            Err(Denied::WrongIssuer)
        ));
        for path in ["/mcp/", "/mcp/other", "/tunnel/alice", "/%6dcp"] {
            assert!(matches!(
                approved.request(Role::Consumer, Flow::Browser, ISSUER, true, path, "alice"),
                Err(Denied::WrongResource)
            ));
        }
        for path in ["/tunnel/bob", "/tunnel/alice/", "/tunnel/%61lice"] {
            assert!(matches!(
                approved.request(Role::Publisher, Flow::Device, ISSUER, true, path, "alice"),
                Err(Denied::WrongResource)
            ));
        }
        assert!(matches!(
            approved.request(
                Role::Publisher,
                Flow::Device,
                ISSUER,
                false,
                "/tunnel/alice",
                "alice"
            ),
            Err(Denied::WrongResource)
        ));
        assert!(matches!(
            approved.request(Role::Publisher, Flow::Device, ISSUER, true, "/tunnel/", ""),
            Err(Denied::WrongResource)
        ));
        assert!(matches!(
            approved.request(
                Role::Publisher,
                Flow::Device,
                ISSUER,
                true,
                "/tunnel/a%2fb",
                "a%2fb"
            ),
            Err(Denied::WrongResource)
        ));
    }

    #[test]
    fn do_not_upgrade_consumer_device_flow_or_silently_switch_flows() {
        let approved = profile(45124);
        assert!(matches!(
            approved.request(Role::Consumer, Flow::Device, ISSUER, true, "/mcp", "alice"),
            Err(Denied::UnsupportedFlow)
        ));
        assert!(matches!(
            approved.request(
                Role::Publisher,
                Flow::Browser,
                ISSUER,
                true,
                "/tunnel/alice",
                "alice"
            ),
            Err(Denied::UnsupportedFlow)
        ));
        assert!(publisher(&approved).bind_browser().is_err());
    }

    #[test]
    fn loopback_port_is_exact_and_busy_fails_closed() {
        let occupied = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        let approved = profile(port);
        let consent = consumer(&approved);
        assert_eq!(
            consent.bind_browser().unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        drop(occupied);
        let listener = consent.bind_browser().unwrap();
        assert_eq!(
            listener.local_addr().unwrap(),
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into()
        );
    }
}
