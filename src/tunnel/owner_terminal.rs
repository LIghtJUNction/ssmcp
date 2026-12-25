//! Dedicated, owner-only terminal protocol for the native OAuth relay.
//! No use of a shared mount, ordinary exec, or forwarded caller headers.
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};

pub(crate) const OFFER: HeaderName = HeaderName::from_static("x-ssmcp-owner-terminal-v1");
pub(crate) const SESSION: HeaderName = HeaderName::from_static("x-ssmcp-owner-terminal-session");
pub(crate) const PUBLIC: &str = "/mcp/_/owner-windows-exec";
pub(crate) const PRIVATE: &str = "/_/owner-windows-exec";
pub(crate) const LIMIT: usize = 16 * 1024;

pub(crate) fn one<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a HeaderValue> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

pub(crate) fn offer(headers: &HeaderMap) -> Option<&HeaderValue> {
    one(headers, &OFFER).filter(|value| {
        value.len() == 64
            && value
                .as_bytes()
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Terminal {
    Cmd,
    Powershell,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Invocation {
    pub device: String,
    pub terminal: Terminal,
    pub args: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Command {
    pub terminal: Terminal,
    pub args: Vec<String>,
}

pub(crate) struct Binding {
    pub proof: HeaderValue,
    pub session: HeaderValue,
    pub selected: Vec<Terminal>,
    pub permits: tokio::sync::Semaphore,
}

pub(crate) async fn handle(
    binding: Option<&Binding>,
    request: axum::extract::Request,
) -> axum::response::Response {
    use axum::{
        http::{Method, StatusCode},
        response::IntoResponse,
    };
    let Some(binding) = binding else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let proof_ok = one(request.headers(), &OFFER)
        .is_some_and(|v| crate::constant_time_eq(v.as_bytes(), binding.proof.as_bytes()));
    let session_ok = one(request.headers(), &SESSION)
        .is_some_and(|v| crate::constant_time_eq(v.as_bytes(), binding.session.as_bytes()));
    if request.method() != Method::POST
        || request.uri().query().is_some()
        || !(proof_ok & session_ok)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), LIMIT).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(command) = serde_json::from_slice::<Command>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !binding.selected.contains(&command.terminal) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(_slot) = binding.permits.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    #[cfg(windows)]
    return match crate::client::windows_shells::run(command.terminal, &command.args).await {
        Ok(value) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            value.to_string(),
        )
            .into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            (
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                serde_json::json!({"error": error.to_string()}).to_string(),
            ),
        )
            .into_response(),
    };
    #[cfg(not(windows))]
    StatusCode::NOT_IMPLEMENTED.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, extract::Request, http::StatusCode};

    #[tokio::test]
    async fn publisher_refuses_missing_binding_stale_sessions_and_unselected_shells() {
        let binding = Binding {
            proof: HeaderValue::from_static("current-proof"),
            session: HeaderValue::from_static("current-session"),
            selected: vec![Terminal::Cmd],
            permits: tokio::sync::Semaphore::new(2),
        };
        let req = |proof, session, terminal| {
            Request::post(PRIVATE)
                .header(OFFER, proof)
                .header(SESSION, session)
                .body(Body::from(format!(
                    r#"{{"terminal":"{terminal}","args":[]}}"#
                )))
                .unwrap()
        };
        assert_eq!(
            handle(None, req("current-proof", "current-session", "cmd"))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        for request in [
            Request::post(PRIVATE).body(Body::empty()).unwrap(),
            req("stale-proof", "current-session", "cmd"),
            req("current-proof", "stale-session", "cmd"),
            req("current-proof", "current-session", "powershell"),
        ] {
            assert_eq!(
                handle(Some(&binding), request).await.status(),
                StatusCode::FORBIDDEN
            );
        }
    }
}
