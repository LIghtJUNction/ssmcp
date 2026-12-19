use super::*;
use crate::tunnel::{auth::Account, owner_terminal as protocol};

// Only this handler can attach the marker allowing the two proof headers
// through the tunnel. It is not representable as a public request header.
#[derive(Clone)]
pub(super) struct Authorized;

impl Relay {
    pub(super) async fn owner_terminal_request(&self, request: Request) -> Response {
        if self.meter.is_some() || !matches!(self.credentials, Credentials::OAuth(_)) {
            return StatusCode::NOT_FOUND.into_response();
        }
        if request.method() != Method::POST {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        if request.uri().query().is_some() || !same_origin(request.headers()) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let resource = self.resource(&super::super::endpoint("/"));
        let Some(identity @ Account::OAuth(_)) =
            self.credentials
                .bearer(request.headers(), Scope::Mcp, &resource)
        else {
            return self.challenge(&super::super::endpoint("/"), Scope::Mcp);
        };
        let key = identity.key();
        let bytes = match timeout(
            IO_TIMEOUT,
            axum::body::to_bytes(request.into_body(), protocol::LIMIT),
        )
        .await
        {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
        };
        let Ok(invocation) = serde_json::from_slice::<protocol::Invocation>(&bytes) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let device = invocation.device;
        if device != DEFAULT_PUBLISHER && !valid_publisher(&device) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        // Direct account-key lookup only: caller never supplies owner, path,
        // relay, alias, projection, or grant. The authenticated key is the owner.
        let Some(publisher) = self.wait_for_named_publisher(&key, &device).await else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let (Some(binding), Some(proof)) = (
            publisher.tunnel(),
            publisher.owner_terminal.get().and_then(Option::as_ref),
        ) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let command = protocol::Command {
            terminal: invocation.terminal,
            args: invocation.args,
        };
        let Ok(body) = serde_json::to_vec(&command) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let mut internal = Request::builder()
            .method(Method::POST)
            .uri(protocol::PRIVATE)
            .header(header::CONTENT_TYPE, "application/json")
            .header(protocol::OFFER, proof.clone())
            .header(protocol::SESSION, binding)
            .body(Body::from(body))
            .expect("fixed internal request path");
        internal.extensions_mut().insert(Authorized);
        match send_to_publisher(&publisher, internal).await {
            Ok(response) => public_response(response, None).await,
            Err(status) => status.into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{digest, hmac};

    fn key() -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, b"owner-terminal-fixture-only")
    }

    fn bearer(subject: u32, scope: Scope) -> HeaderValue {
        use data_encoding::BASE64URL_NOPAD;
        let resource = "https://receiver.example/mcp";
        let hash =
            BASE64URL_NOPAD.encode(digest::digest(&digest::SHA256, resource.as_bytes()).as_ref());
        let claims = format!("gh-oauth1.{subject}~{}~{hash}.4102444800", scope.name());
        let signature = BASE64URL_NOPAD.encode(hmac::sign(&key(), claims.as_bytes()).as_ref());
        HeaderValue::from_str(&format!("Bearer {claims}.{signature}")).unwrap()
    }

    fn relay() -> Relay {
        Relay {
            credentials: Credentials::OAuth(key()),
            meter: None,
            public_url: "https://receiver.example".into(),
            accounts: Mutex::new(BTreeMap::new()),
            publishers_changed: Notify::new(),
            root_sessions: Mutex::new(HashMap::new()),
            root_scopes: hosts::RootScopes::default(),
            empty_meta: Proxy::empty_meta(),
            access_sessions: access::AccessSessions::default(),
            mailboxes: Default::default(),
            transfers: transfer::Transfers::default(),
            networks: network::Networks::default(),
        }
    }

    #[tokio::test]
    async fn native_owner_route_selects_only_the_authenticated_account_and_exact_session() {
        let relay = relay();
        let peer = Arc::new(Publisher::default());
        let legacy = Arc::new(Publisher::default());
        let session = HeaderValue::from_static("9876543210abcdef9876543210abcdef");
        let proof = HeaderValue::from_static(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        );
        let _lease = peer.claim(session.clone()).unwrap();
        let _legacy_lease = legacy.claim(session.clone()).unwrap();
        peer.owner_terminal.set(Some(proof.clone())).unwrap();
        legacy.owner_terminal.set(None).unwrap();
        let owner_key = Account::OAuth("1").key();
        let delegated_key = Account::OAuth("2").key();
        relay.accounts.lock().unwrap().insert(
            owner_key,
            BTreeMap::from([("desktop".into(), Arc::downgrade(&peer))]),
        );
        relay.accounts.lock().unwrap().insert(
            delegated_key,
            BTreeMap::from([("desktop".into(), Arc::downgrade(&legacy))]),
        );
        let request = |subject, scope, body: &'static str| {
            Request::builder()
                .method(Method::POST)
                .uri(protocol::PUBLIC)
                .header(header::AUTHORIZATION, bearer(subject, scope))
                .body(Body::from(body))
                .unwrap()
        };
        const BENIGN: &str = r#"{"device":"desktop","terminal":"cmd","args":["/c","echo ready"]}"#;
        assert_eq!(
            relay
                .owner_terminal_request(request(1, Scope::Publish, BENIGN))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            relay
                .owner_terminal_request(request(2, Scope::Mcp, BENIGN))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(relay.owner_terminal_request(request(2, Scope::Mcp,
            r#"{"owner":"1","device":"desktop","terminal":"cmd","args":["/c","echo ready"]}"#)).await.status(), StatusCode::BAD_REQUEST);
        let waiting = peer.park().unwrap();
        let fixture = tokio::spawn(async move {
            let assignment = waiting.await.unwrap();
            let service = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                assert_eq!(req.uri().path(), protocol::PRIVATE);
                assert_eq!(req.headers()[&protocol::OFFER], proof);
                assert_eq!(req.headers()[&protocol::SESSION], session);
                async move { Ok::<_, Infallible>(Response::new(Body::from("synthetic-owner-ok"))) }
            });
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(assignment.stream), service)
                .await
                .unwrap();
        });
        let response = relay
            .owner_terminal_request(request(1, Scope::Mcp, BENIGN))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap(),
            "synthetic-owner-ok"
        );
        fixture.abort();
    }
}
