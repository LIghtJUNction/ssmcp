use axum::{
    Form,
    body::{Body, to_bytes},
    extract::{FromRequest, Request},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use std::fmt::Write;
use tokio::time::timeout;

use super::{
    IO_TIMEOUT, endpoint,
    server::{Relay, same_origin},
};
use crate::config::valid_mount;

const COOKIE: &str = "__Host-ssmcp";
const COOKIE_FLAGS: &str = "Path=/; Secure; HttpOnly; SameSite=Strict";
const SIGN_IN: &str = r#"<form method="post" action="/login">
<label>Account token <input type="password" name="token" required autocomplete="off"></label>
<button>Sign in</button></form>"#;

#[derive(Deserialize)]
struct Login {
    token: String,
}

pub(super) async fn route(relay: &Relay, request: Request) -> Response {
    let mut response = match (request.method(), request.uri().path()) {
        (&Method::GET, "/") => home(relay, request.headers()).await,
        (&Method::POST, path) if path != "/" && !same_origin(request.headers()) => {
            StatusCode::FORBIDDEN.into_response()
        }
        (&Method::POST, "/login") => {
            let (parts, body) = request.into_parts();
            let Ok(body) = to_bytes(body, 1024).await else {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            };
            let request = Request::from_parts(parts, Body::from(body));
            match Form::<Login>::from_request(request, &()).await {
                Ok(Form(form)) if relay.credentials.verify(&form.token).is_some() => {
                    session(&form.token, "")
                }
                _ => page(
                    StatusCode::UNAUTHORIZED,
                    &format!("<p>Invalid or expired account token.</p>{SIGN_IN}"),
                ),
            }
        }
        (&Method::POST, "/logout") => session("", "; Max-Age=0"),
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    response
}

async fn home(relay: &Relay, headers: &HeaderMap) -> Response {
    let Some(username) = cookie(headers).and_then(|token| relay.credentials.verify(token)) else {
        return page(StatusCode::OK, SIGN_IN);
    };
    let mut body = format!(
        "<p>Signed in as <strong>{username}</strong></p>
         <form method=\"post\" action=\"/logout\"><button>Sign out</button></form>
         <h2>MCP mounts</h2>"
    );
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/")
        .body(Body::empty())
        .expect("valid directory request");
    let directory = timeout(IO_TIMEOUT, async {
        let response = relay.forward(username, request).await;
        if response.status() != StatusCode::OK {
            return None;
        }
        to_bytes(response.into_body(), 1024 * 1024).await.ok()
    })
    .await;
    if let Ok(Some(bytes)) = directory
        && let Ok(paths) = std::str::from_utf8(&bytes)
    {
        body.push_str("<ul>");
        for path in paths.lines().filter(|path| valid_mount(path)) {
            let _ = write!(body, "<li><code>{}</code></li>", endpoint(path));
        }
        body.push_str("</ul>");
    } else {
        body.push_str("<p>Your publisher is offline.</p>");
    }
    page(StatusCode::OK, &body)
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|field| field.trim().split_once('='))
        .find_map(|(name, token)| (name == COOKIE).then_some(token))
}

fn session(token: &str, lifetime: &str) -> Response {
    let mut response = Redirect::to("/").into_response();
    let cookie = format!("{COOKIE}={token}; {COOKIE_FLAGS}{lifetime}");
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).expect("valid session cookie"),
    );
    response
}

fn page(status: StatusCode, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
         <title>SSMCP</title><main><h1>SSMCP</h1>{body}</main></html>"
    );
    (status, Html(html)).into_response()
}
