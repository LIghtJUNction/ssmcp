//! Public native downloads and authenticated relay-to-relay requests.
//! Only the receiver builds control messages and selects a publisher.
mod snapshot;
use super::{Meter, Publisher, Relay, hosts::output, send_to_publisher};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::{fmt::Write as _, io, time::Duration};
use tokio::time::timeout;
pub(super) const PREFIX: &str = "/mcp/_shares/";
const MISS: StatusCode = StatusCode::NOT_FOUND;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const OFF: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
type Http<T> = Result<T, StatusCode>;
fn string<'a>(v: &'a Value, key: &str) -> Http<&'a str> {
    v[key].as_str().ok_or(MISS)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
fn decode(s: &str) -> Http<String> {
    let mut bytes = Vec::new();
    let mut iter = s.bytes();
    while let Some(c) = iter.next() {
        let b = if c == b'%' {
            let mut digit = || {
                iter.next()
                    .and_then(|v| (v as char).to_digit(16))
                    .ok_or(BAD)
            };
            (digit()? * 16 + digit()?) as u8
        } else {
            c
        };
        if matches!(b, b'/' | b'\\') || b.is_ascii_control() {
            return Err(BAD);
        }
        bytes.push(b);
    }
    let value = String::from_utf8(bytes).map_err(|_| BAD)?;
    if value.is_empty() || value.starts_with('.') || value.chars().any(char::is_control) {
        return Err(MISS);
    }
    Ok(value)
}
fn page(title: &str, links: Vec<(String, String, bool, Option<u64>)>) -> Response {
    let mut body = String::from(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>SSMCP · 文件分享</title>
<style>:root{color-scheme:light dark;font:16px/1.6 system-ui,sans-serif}body{max-width:44rem;margin:clamp(2rem,10vh,7rem) auto;padding:0 1.4rem}small,span{opacity:.65;font: .85rem ui-monospace,monospace;white-space:nowrap}h1{font-size:1.75rem;line-height:1.3;font-weight:520;margin:.5rem 0 2rem;overflow-wrap:anywhere}a{display:flex;align-items:center;justify-content:space-between;gap:1rem;text-decoration:none;color:inherit;padding:1rem .25rem;border-bottom:1px solid #8883}a:hover,a:focus-visible{color:light-dark(#1553b4,#96bfff)}b{font-weight:450;overflow-wrap:anywhere}</style><main><small>SSMCP</small>"#,
    );
    let _ = write!(body, "<h1>{}</h1>", escape(title));
    if links.is_empty() {
        body.push_str("<p>暂无可访问的文件</p>");
    }
    for (href, name, directory, size) in links {
        let tag = if directory {
            "目录 →".into()
        } else {
            size.map_or_else(|| "下载 ↓".into(), |n| format!("{n} B ↓"))
        };
        let _ = write!(
            body,
            r#"<a href="{}"><b>{}</b><span>{tag}</span></a>"#,
            escape(&href),
            escape(&name)
        );
    }
    body.push_str("</main></html>");
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}
async fn native(peer: &Publisher, query: &Value, range: Option<&HeaderValue>) -> Http<Response> {
    publisher_request(peer, "/_/export", query, range).await
}
async fn publisher_request(
    peer: &Publisher,
    endpoint: &'static str,
    query: &Value,
    range: Option<&HeaderValue>,
) -> Http<Response> {
    let mut req = Request::post(endpoint).header(header::CONTENT_TYPE, "application/json");
    if let Some(range) = range {
        req = req.header(header::RANGE, range);
    }
    let reply = timeout(
        Duration::from_secs(12),
        send_to_publisher(
            peer,
            req.body(Body::from(query.to_string())).map_err(|_| BAD)?,
        ),
    )
    .await
    .map_err(|_| OFF)??;
    if reply.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(reply.status());
    }
    if !reply.status().is_success()
        || reply
            .headers()
            .get("x-ssmcp-export")
            .is_none_or(|v| v != "1")
    {
        return Err(MISS);
    }
    Ok(reply)
}
async fn node(peer: &Publisher, query: &Value) -> Http<Value> {
    parse_node(native(peer, query, None).await?).await
}
async fn active_node(peer: &Publisher, query: &Value) -> Http<Value> {
    parse_node(publisher_request(peer, "/_/export/action", query, None).await?).await
}
async fn parse_node(reply: Response) -> Http<Value> {
    let bytes = timeout(
        Duration::from_secs(10),
        to_bytes(reply.into_body(), 4 * 1024 * 1024),
    )
    .await
    .map_err(|_| OFF)?
    .map_err(|_| MISS)?;
    serde_json::from_slice(&bytes).map_err(|_| MISS)
}
fn is_directory(value: &Value) -> Http<bool> {
    match value["kind"].as_str() {
        Some("file") => Ok(false),
        Some("directory") => Ok(true),
        _ => Err(MISS),
    }
}
async fn checked_body(meter: &Meter, mut policy: Value, body: Body) -> Http<Body> {
    let mut data = body.into_data_stream();
    let first = match data.next().await {
        Some(Ok(bytes)) => bytes,
        Some(Err(_)) => return Err(OFF),
        None => return Ok(Body::empty()),
    };
    policy["bytes"] = json!(first.len());
    meter.shares(&policy).await?;
    let meter = meter.clone();
    let tail = stream::try_unfold(
        (data, policy, meter),
        |(mut data, mut policy, meter)| async move {
            let Some(chunk) = data.next().await else {
                return Ok::<_, io::Error>(None);
            };
            let chunk = chunk.map_err(io::Error::other)?;
            policy["bytes"] = json!(chunk.len());
            meter
                .shares(&policy)
                .await
                .map_err(|_| io::Error::other("share ended"))?;
            Ok(Some((chunk, (data, policy, meter))))
        },
    );
    Ok(Body::from_stream(
        stream::once(async move { Ok(first) }).chain(tail),
    ))
}
impl Relay {
    pub(super) async fn active_export(
        &self,
        key: &str,
        device: &str,
        path: &str,
        execute: bool,
    ) -> Http<Value> {
        let peer = self
            .wait_for_named_publisher(key, device)
            .await
            .ok_or(OFF)?;
        let op = if execute {
            "fingerprint"
        } else {
            "probe_write"
        };
        let data = active_node(&peer, &json!({"op":op, "path":path})).await?;
        if is_directory(&data)? || (execute && !data["sha256"].is_string()) {
            return Err(MISS);
        }
        Ok(data)
    }
    pub(super) async fn export_directory(&self, key: &str, device: &str, path: &str) -> Http<bool> {
        let peer = self
            .wait_for_named_publisher(key, device)
            .await
            .ok_or(OFF)?;
        is_directory(&node(&peer, &json!({"op":"stat","path":path})).await?)
    }
    pub(super) async fn share_response(&self, request: Request) -> Response {
        let head = request.method() == Method::HEAD;
        let mut r = self
            .share_route(request)
            .await
            .unwrap_or_else(|s| s.into_response());
        if head {
            *r.body_mut() = Body::empty();
        }
        let h = r.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
        h.insert(
            "x-robots-tag",
            HeaderValue::from_static("noindex, nofollow, noarchive"),
        );
        r
    }

    async fn share_route(&self, req: Request) -> Http<Response> {
        let meter = self.meter.as_ref().ok_or(MISS)?;
        if req.uri().query().is_some() {
            return Err(BAD);
        }
        let path = req.uri().path().strip_prefix(PREFIX).ok_or(MISS)?;
        if path.len() > 12500 {
            return Err(BAD);
        }
        let head = req.method() == Method::HEAD;
        if path == "capture" {
            return snapshot::capture(self, meter, req).await;
        }
        let federation = path == "peer";
        let mut range = None;
        let mut href = PREFIX.to_owned();
        let (mut check, operation) = if federation {
            if req.method() != Method::POST {
                return Err(MISS);
            }
            let bytes = timeout(
                Duration::from_secs(5),
                to_bytes(req.into_body(), 2 * 1024 * 1024),
            )
            .await
            .map_err(|_| BAD)?
            .map_err(|_| BAD)?;
            let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
            let answer = meter
                .shares(&json!({"op":"incoming","envelope":envelope}))
                .await?;
            if answer["listing"].is_object() {
                return Ok((
                    [(header::CONTENT_TYPE, "application/json")],
                    output(answer["listing"].clone()).to_string(),
                )
                    .into_response());
            }
            if let Some(id) = answer["identity"].as_str() {
                return Ok((
                    [(header::CONTENT_TYPE, "application/json")],
                    json!({"id":id}).to_string(),
                )
                    .into_response());
            }
            (
                json!({"op":"check","id":answer["id"],"tail":answer["tail"],"subject":answer["subject"],"operation":answer["request"]["op"]}),
                answer["request"].clone(),
            )
        } else {
            if !matches!(*req.method(), Method::GET | Method::HEAD) {
                return Err(StatusCode::METHOD_NOT_ALLOWED);
            }
            if path.is_empty() {
                let index = meter.shares(&json!({"op":"index"})).await?;
                let mut links = vec![];
                for item in index["entries"].as_array().ok_or(MISS)? {
                    links.push((
                        format!("{PREFIX}{}", string(item, "id")?),
                        string(item, "name")?.to_owned(),
                        item["directory"] == true,
                        None,
                    ));
                }
                links.sort_by(|a, b| a.1.cmp(&b.1));
                return Ok(page("公开文件", links));
            }
            let mut split = path.strip_suffix('/').unwrap_or(path).split('/');
            let id = split
                .next()
                .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or(MISS)?;
            let mut tail = String::new();
            href.push_str(id);
            for part in split {
                let name = decode(part)?;
                tail.push('/');
                tail.push_str(&name);
                href.push('/');
                href.push_str(&encode(&name));
            }
            if !req.headers().contains_key(header::IF_RANGE) {
                if req.headers().get_all(header::RANGE).iter().count() > 1 {
                    return Err(StatusCode::RANGE_NOT_SATISFIABLE);
                }
                range = req.headers().get(header::RANGE).cloned();
            }
            (json!({"op":"check","id":id,"tail":tail}), Value::Null)
        };
        let info = meter.shares(&check).await?;
        if let Some(size) = info["snapshot_size"].as_u64() {
            check["directory"] = json!(false);
            if federation {
                return snapshot::named(meter, check, size, operation).await;
            }
            let name = string(&info, "path")?.rsplit('/').next().ok_or(MISS)?;
            return snapshot::download(meter, check, size, name, head, range).await;
        }
        let peer = self
            .wait_for_named_publisher(string(&info, "owner_key")?, string(&info, "device")?)
            .await
            .ok_or(OFF)?;
        let path = string(&info, "path")?;
        // No client-supplied flag can enable active use. Only an exact, named
        // grant returned by the local authority can select the action endpoint.
        let active = matches!(info["permissions"].as_str(), Some("rw-" | "--x"));
        let mut data = if active {
            if !federation
                || !check["subject"].is_string()
                || check["tail"] != ""
                || info["root"] != path
            {
                return Err(MISS);
            }
            let exec = info["permissions"] == "--x";
            let probe = if exec { "fingerprint" } else { "probe_write" };
            let mut value = active_node(&peer, &json!({"op":probe, "path":path})).await?;
            if is_directory(&value)?
                || (exec && string(&value, "sha256")? != string(&info, "sha256")?)
            {
                return Err(MISS);
            }
            if let Some(fields) = value.as_object_mut() {
                fields.remove("sha256");
            }
            value
        } else {
            node(&peer, &json!({"op":"stat","path":path})).await?
        };
        let directory = is_directory(&data)?;
        check["directory"] = json!(directory);
        let confirmed = meter.shares(&check).await?;
        if active
            && ["owner_key", "device", "path", "permissions", "sha256"]
                .iter()
                .any(|&key| confirmed[key] != info[key])
        {
            return Err(MISS);
        }
        let name = path.rsplit('/').next().ok_or(MISS)?;
        let display = if federation {
            string(&operation, "path")?
        } else {
            ""
        };
        let op = if federation {
            string(&operation, "op")?
        } else if directory {
            "ls"
        } else {
            "download"
        };
        match op {
            "stat" if federation => {}
            "exec" if federation && !directory && info["permissions"] == "--x" => {
                if operation.get("args").is_some_and(|v| v != &json!({}))
                    || operation.as_object().is_none_or(|o| {
                        o.keys()
                            .any(|k| !matches!(k.as_str(), "op" | "args" | "path"))
                    })
                {
                    return Err(MISS);
                }
                data = active_node(
                    &peer,
                    &json!({"op":"exec","path":path,"sha256":info["sha256"]}),
                )
                .await?;
            }
            "write" if federation && !directory && info["permissions"] == "rw-" => {
                let mut query = operation.clone();
                query["path"] = json!(path);
                data = active_node(&peer, &query).await?;
            }
            "read" if federation && !directory && info["permissions"] != "--x" => {
                let mut query = operation.clone();
                query["path"] = json!(path);
                data = node(&peer, &query).await?;
            }
            "ls" if directory => {
                data = node(&peer, &json!({"op":"ls","path":path})).await?;
                if !is_directory(&data)? {
                    return Err(MISS);
                }
                let mut entries = data["entries"].take().as_array().ok_or(MISS)?.clone();
                let mut filter = check.clone();
                filter["entries"] = json!(entries);
                let names = meter.shares(&filter).await?;
                let visible = names["names"]
                    .as_array()
                    .ok_or(MISS)?
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<std::collections::BTreeSet<_>>();
                entries.retain(|e| e["name"].as_str().is_some_and(|n| visible.contains(n)));
                let mut links = vec![];
                for entry in &mut entries {
                    let child = string(entry, "name")?;
                    if federation {
                        entry["path"] = json!(format!("{display}/{child}"));
                    } else {
                        links.push((
                            format!("{href}/{}", encode(child)),
                            child.to_owned(),
                            is_directory(entry)?,
                            entry["size"].as_u64(),
                        ));
                    }
                }
                if !federation {
                    return Ok(page(name, links));
                }
                data["entries"] = json!(entries);
            }
            "download" if !federation && !directory => {
                let r =
                    native(&peer, &json!({"op":"download","path":path}), range.as_ref()).await?;
                let mut out = Response::builder()
                    .status(r.status())
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .header(
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename*=UTF-8''{}", encode(name)),
                    );
                for h in [
                    header::CONTENT_LENGTH,
                    header::CONTENT_RANGE,
                    header::ACCEPT_RANGES,
                ] {
                    if let Some(v) = r.headers().get(&h) {
                        out = out.header(h, v);
                    }
                }
                let body = if head {
                    Body::empty()
                } else {
                    checked_body(meter, check, r.into_body()).await?
                };
                return out.body(body).map_err(|_| OFF);
            }
            _ => return Err(MISS),
        }
        data["path"] = json!(display);
        let failed = op == "exec" && data["exitCode"] != 0;
        let mut payload = output(data);
        if failed {
            payload["isError"] = json!(true);
        }
        check["bytes"] = json!(payload.to_string().len());
        meter.shares(&check).await?;
        Ok((
            [(header::CONTENT_TYPE, "application/json")],
            payload.to_string(),
        )
            .into_response())
    }
}
