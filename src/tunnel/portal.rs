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
    oauth::{CALLBACK_PATH, LOGIN_PATH},
    server::{Relay, same_origin},
};
use crate::config::valid_mount;

const COOKIE: &str = "__Host-ssmcp";
const COOKIE_FLAGS: &str = "Path=/; Secure; HttpOnly; SameSite=Lax";
const SIGN_IN: &str = r#"<form method="post" action="/login">
<label>Account token <input type="password" name="token" required autocomplete="off"></label>
<button>Sign in</button></form>"#;

#[derive(Deserialize)]
struct Login {
    token: String,
}

pub(super) fn handles(path: &str) -> bool {
    matches!(
        path,
        "/" | "/login" | "/logout" | "/token" | LOGIN_PATH | CALLBACK_PATH
    )
}

pub(super) async fn route(relay: &Relay, request: Request) -> Response {
    let referrer = match request.uri().path() {
        LOGIN_PATH | CALLBACK_PATH => "no-referrer",
        _ => "same-origin",
    };
    let mut response = match (request.method(), request.uri().path()) {
        (&Method::GET, "/") => home(relay, request.headers()).await,
        (_, LOGIN_PATH | CALLBACK_PATH) => match &relay.github {
            Some(github) => github.route(&relay.credentials, request).await,
            None => StatusCode::NOT_FOUND.into_response(),
        },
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
                Ok(Form(form)) if relay.credentials.api_token(&form.token).is_some() => {
                    session(&form.token, "")
                }
                _ => sign_in(
                    relay,
                    StatusCode::UNAUTHORIZED,
                    "<p>Invalid or expired account token.</p>",
                ),
            }
        }
        (&Method::POST, "/token") => issue_token(relay, request.headers()),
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
        .headers_mut()
        .insert(header::REFERRER_POLICY, HeaderValue::from_static(referrer));
    response
}

fn sign_in(relay: &Relay, status: StatusCode, message: &str) -> Response {
    let github = if relay.github.is_some() {
        r#"<p><a href="/oauth/github">Sign in with GitHub</a></p>"#
    } else {
        ""
    };
    page(status, &format!("{message}{github}{SIGN_IN}"))
}

fn issue_token(relay: &Relay, headers: &HeaderMap) -> Response {
    if relay.github.is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(session) = cookie(headers, COOKIE) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(token) = relay.credentials.issue_github_token(session) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    page(
        StatusCode::OK,
        &format!(
            "<p>This SSMCP token is valid for 30 days. Use it for the publisher and the MCP client.</p>
             <label>SSMCP token <textarea readonly rows=3 cols=40>{token}</textarea></label>
             <p><a href=\"/\">Back to your mounts</a></p>"
        ),
    )
}

async fn home(relay: &Relay, headers: &HeaderMap) -> Response {
    let token = cookie(headers, COOKIE).unwrap_or_default();
    let github = relay.credentials.github_session(token);
    let Some(account) = github.or_else(|| relay.credentials.api_token(token)) else {
        return sign_in(relay, StatusCode::OK, "");
    };
    let username = account.name();
    let mut body = format!(
        "<p>Signed in as <strong>{username}</strong></p>
         <form method=\"post\" action=\"/logout\"><button>Sign out</button></form>"
    );
    if github.is_some() && relay.github.is_some() {
        body.push_str(
            r#"<form method="post" action="/token"><button>Get SSMCP token</button></form>"#,
        );
    }
    body.push_str("<h2>MCP mounts</h2>");
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/")
        .body(Body::empty())
        .expect("valid directory request");
    let directory = timeout(IO_TIMEOUT, async {
        let response = relay.forward(&account.key(), request).await;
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

pub(super) fn cookie<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|field| field.trim().split_once('='))
        .find_map(|(name, token)| (name == key).then_some(token))
}

pub(super) fn session(token: &str, lifetime: &str) -> Response {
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
