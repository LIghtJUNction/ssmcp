//! Private publisher endpoint for grants checked by the receiving relay.
//! Public reads and named, human-approved actions use separate request types.
//! Neither route evaluates a shell command or contacts an MCP provider.
use super::{Mount, Proxy, is_guide_path, shell, transfer};
use crate::config::native::{self, Info, NativeMount, transfer::Stamp};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs::File, sync::Arc};
use tokio::sync::Semaphore;

pub(super) const ENDPOINT: &str = "/_/export";
pub(super) const ACTION: &str = "/_/export/action";
mod action;

pub(super) fn slots() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(8))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Query {
    Stat { path: String },
    Ls { path: String },
    Read(shell::ReadFile),
    Download { path: String },
}

enum Reply {
    Json(Value),
    Download(File, Stamp),
}

// Select the first native mount once. A more specific mount must never become
// visible just because an ancestor was shared.
fn resolve<'a, 'p>(proxy: &'a Proxy, path: &'p str) -> Option<(&'a NativeMount, &'p str, u16)> {
    let relative = path.strip_prefix('/')?;
    if path.len() > 4096
        || relative.starts_with('_')
        || is_guide_path(path)
        || matches!(relative.split('/').next(), Some("network" | "$$skills"))
        || !relative.split('/').all(native::export_segment)
    {
        return None;
    }
    let mut native = None;
    let ancestors =
        std::iter::once("/").chain(path.match_indices('/').skip(1).map(|(i, _)| &path[..i]));
    for at in ancestors.chain(std::iter::once(path)) {
        let Some(mount) = proxy.mounts.get(at) else {
            continue;
        };
        if native.is_some() || (at != path && mount.mode() & 0o100 == 0) {
            return None;
        }
        match mount.unrestricted() {
            Mount::Directory => {}
            Mount::Native(source) => {
                let tail = path[at.len()..].trim_start_matches('/');
                native = Some((
                    source.as_ref(),
                    tail,
                    if at == path { mount.mode() } else { 0o777 },
                ));
            }
            _ => return None,
        }
    }
    native
}

fn node(name: &str, info: &Info, cap: u16) -> Option<Value> {
    let required = if info.kind == "directory" {
        0o500
    } else {
        0o400
    };
    if !info.exportable || info.mode() & cap & required != required {
        return None;
    }
    let mut result = json!({"name":name, "kind":info.kind, "mode":format!("{required:04o}")});
    if let Some(size) = info.size {
        result["size"] = json!(size);
    }
    Some(result)
}

fn inspect(proxy: &Proxy, query: Query) -> Result<Reply, StatusCode> {
    let path = match &query {
        Query::Stat { path } | Query::Ls { path } | Query::Download { path } => path,
        Query::Read(read) => &read.path,
    };
    let hidden = StatusCode::NOT_FOUND;
    let (mount, tail, cap) = resolve(proxy, path).ok_or(hidden)?;
    let info = mount.info(tail).map_err(|_| hidden)?;
    let mut metadata = node(path.rsplit('/').next().ok_or(hidden)?, &info, cap).ok_or(hidden)?;
    match query {
        Query::Stat { .. } => Ok(Reply::Json(metadata)),
        Query::Ls { .. } => {
            let mut entries = Vec::new();
            if info.kind == "directory" {
                for (name, child) in mount.entries(tail).map_err(|_| hidden)? {
                    if native::export_segment(&name)
                        && !proxy.mounts.contains_key(&format!("{path}/{name}"))
                        && let Some(entry) = node(&name, &child, 0o777)
                    {
                        entries.push(entry);
                    }
                }
            } else {
                entries.push(metadata.clone());
            }
            metadata["entries"] = Value::Array(entries);
            Ok(Reply::Json(metadata))
        }
        _ => {
            let file = mount.export_reader(tail).map_err(|_| hidden)?;
            let stamp = Stamp::of(&file).map_err(|_| hidden)?;
            let size = stamp.size;
            let Query::Read(read) = query else {
                if size > transfer::MAX_SIZE {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                return Ok(Reply::Download(file, stamp));
            };
            if read.range().is_none() && size > native::FILE_LIMIT as u64 {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let (offset, limit) = read.range().unwrap_or((0, native::FILE_LIMIT));
            let chunk = native::read_range(file, size, offset, limit)
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            let mut data = shell::render_read("", read, chunk)
                .map_err(|_| StatusCode::BAD_REQUEST)?["structuredContent"]
                .take();
            if let Some(fields) = data.as_object_mut() {
                fields.remove("path");
            }
            Ok(Reply::Json(data))
        }
    }
}

pub(super) async fn forward(proxy: &Arc<Proxy>, request: Request) -> Response {
    if request.method() != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() || parts.headers.contains_key(header::CONTENT_ENCODING) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(permit) = proxy.export_slots.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let active = parts.uri.path() == ACTION;
    let max = if active { 2 * 1024 * 1024 } else { 32 * 1024 };
    let Ok(bytes) = to_bytes(body, max).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    if active {
        if parts.headers.contains_key(header::RANGE) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        return match action::run(proxy, &bytes).await {
            Ok(value) => mark(transfer::json_response(value)),
            Err(status) => status.into_response(),
        };
    }
    let Ok(query) = serde_json::from_slice::<Query>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let proxy = Arc::clone(proxy);
    let result = tokio::task::spawn_blocking(move || inspect(&proxy, query)).await;
    if permit.semaphore().is_closed() {
        return StatusCode::GONE.into_response();
    }
    let response = match result {
        Ok(Ok(Reply::Json(value))) => transfer::json_response(value),
        Ok(Ok(Reply::Download(file, stamp))) => {
            let mut ranges = parts.headers.get_all(header::RANGE).iter();
            let range = match ranges.next() {
                None => None,
                Some(_) if parts.headers.contains_key(header::IF_RANGE) => None,
                Some(value) => {
                    let parsed = value
                        .to_str()
                        .ok()
                        .and_then(|v| transfer::byte_range(v, stamp.size));
                    if parsed.is_none() || ranges.next().is_some() {
                        return (
                            StatusCode::RANGE_NOT_SATISFIABLE,
                            [(header::CONTENT_RANGE, format!("bytes */{}", stamp.size))],
                        )
                            .into_response();
                    }
                    parsed
                }
            };
            transfer::stream_download(file, stamp, range, move || !permit.semaphore().is_closed())
                .await
        }
        Ok(Err(status)) => return status.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    mark(response)
}

fn mark(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("x-ssmcp-export", header::HeaderValue::from_static("1"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{Mounts, native::tests::Scratch},
        proxy::{PublisherProxy, RELAY_HOST},
    };
    use axum::body::Body;
    use std::fs;

    fn proxy(scratch: &Scratch, mode: u16) -> Arc<Proxy> {
        Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/data".into(),
                Mount::Native(Arc::new(scratch.mount(true))).with_mode(mode),
            ),
        ]))
    }

    fn request(query: Value) -> Request {
        Request::post(ENDPOINT)
            .header(header::HOST, RELAY_HOST)
            .body(Body::from(query.to_string()))
            .unwrap()
    }

    async fn send(proxy: &Arc<Proxy>, query: Value) -> Response {
        super::super::forward(proxy, request(query)).await
    }

    async fn body(response: Response) -> Value {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-ssmcp-export"], "1");
        serde_json::from_slice(&to_bytes(response.into_body(), 512 * 1024).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn only_native_files_and_directories_are_projected() {
        let scratch = Scratch::new();
        fs::write(scratch.0.join("hello"), "a你!").unwrap();
        fs::write(scratch.0.join(".env"), "hidden").unwrap();
        fs::create_dir(scratch.0.join("sub")).unwrap();
        fs::create_dir(scratch.0.join(".private")).unwrap();
        fs::write(scratch.0.join(".private/hello"), "hidden").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};
            fs::write(scratch.0.join("tool"), "executable").unwrap();
            fs::set_permissions(scratch.0.join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
            symlink("hello", scratch.0.join("link")).unwrap();
            symlink(".", scratch.0.join("alias")).unwrap();
        }
        let p = proxy(&scratch, 0o500);
        let listing = body(send(&p, json!({"op":"ls","path":"/data"})).await).await;
        assert_eq!(
            listing,
            json!({"name":"data","mode":"0500","kind":"directory","entries":[
                {"name":"hello","size":5,"kind":"file","mode":"0400"},
                {"name":"sub","kind":"directory","mode":"0500"}
            ]})
        );
        for path in [
            "/",
            "/AGENTS.md",
            "/_/export",
            "/data/.env",
            "/data/.private/hello",
            "/data/../hello",
            "/data/tool",
            "/data/link",
            "/data/alias/hello",
            "/data//hello",
            "data/hello",
        ] {
            for op in ["stat", "read", "download", "ls"] {
                assert_eq!(
                    send(&p, json!({"op":op,"path":path})).await.status(),
                    StatusCode::NOT_FOUND,
                    "{op} {path}"
                );
            }
        }
        let path = "/data/hello";
        assert_eq!(
            body(send(&p, json!({"op":"read","path":path,"offset":0,"limit":2})).await).await,
            json!({"text":"a","size":5,"offset":0,"next_offset":1,"eof":false})
        );
        assert_eq!(
            body(send(&p, json!({"op":"read","path":path,"encoding":"base64"})).await).await,
            json!({"base64":data_encoding::BASE64.encode("a你!".as_bytes())})
        );
        let denied = proxy(&scratch, 0o400);
        assert_eq!(
            send(&denied, json!({"op":"read","path":path}))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        for query in [
            json!({"op":"exec","path":path}),
            json!({"op":"write","path":path}),
            json!({"op":"read","path":path,"command":"ls"}),
        ] {
            assert_eq!(send(&p, query).await.status(), StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn a_nested_native_mount_does_not_extend_a_share() {
        let scratch = Scratch::new();
        fs::create_dir(scratch.0.join("other")).unwrap();
        fs::write(scratch.0.join(".hidden"), "no").unwrap();
        let second = Scratch::new();
        fs::write(second.0.join("secret"), "private").unwrap();
        let p = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/data".into(),
                Mount::Native(Arc::new(scratch.mount(false))),
            ),
            (
                "/data/other".into(),
                Mount::Native(Arc::new(second.mount(false))),
            ),
            (
                "/alias".into(),
                Mount::Native(Arc::new(
                    NativeMount::open_auto(&scratch.0.join(".hidden")).unwrap(),
                )),
            ),
            (
                "/single".into(),
                Mount::Native(Arc::new(
                    NativeMount::open_auto(&second.0.join("secret")).unwrap(),
                ))
                .with_mode(0o400),
            ),
        ]));
        assert_eq!(
            body(send(&p, json!({"op":"ls","path":"/data"})).await).await["entries"],
            json!([])
        );
        for path in ["/alias", "/data/other", "/data/other/secret"] {
            assert_eq!(
                send(&p, json!({"op":"stat","path":path})).await.status(),
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            body(send(&p, json!({"op":"read","path":"/single"})).await).await,
            json!({"text":"private"})
        );
    }

    #[tokio::test]
    async fn streams_ranges_and_stops_on_mount_reload() {
        let scratch = Scratch::new();
        fs::write(scratch.0.join("hello"), "0123456789").unwrap();
        let publisher = PublisherProxy::new(proxy(&scratch, 0o500).mounts.clone());
        let p = publisher.current.read().unwrap().clone();
        let query = json!({"op":"download","path":"/data/hello"});
        let mut part = request(query.clone());
        part.headers_mut()
            .insert(header::RANGE, "bytes=2-4".parse().unwrap());
        let response = super::super::forward(&p, part).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "3");
        assert_eq!(to_bytes(response.into_body(), 10).await.unwrap(), "234");
        let mut bad = request(query.clone());
        bad.headers_mut()
            .insert(header::RANGE, "bytes=1-2,3-4".parse().unwrap());
        assert_eq!(
            super::super::forward(&p, bad).await.status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
        let mut bad_host = request(query.clone());
        bad_host
            .headers_mut()
            .insert(header::HOST, "other.invalid".parse().unwrap());
        assert_eq!(
            super::super::forward(&p, bad_host).await.status(),
            StatusCode::FORBIDDEN
        );
        let response = send(&p, query).await;
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "10");
        publisher.replace_mounts(Mounts::new());
        assert!(to_bytes(response.into_body(), 10).await.is_err());
    }
}
