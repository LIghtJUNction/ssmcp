//! Exercise the internal streaming SHA-256 handshake through real native mounts.
use super::*;
use crate::config::{Mount, Mounts, native::tests::Scratch};
use serde_json::Value;
use std::fs;

fn proxy(scratch: &Scratch) -> Arc<Proxy> {
    Proxy::new(Mounts::from([
        ("/".to_owned(), Mount::Directory),
        (
            "/files".to_owned(),
            Mount::Native(Arc::new(scratch.mount(false))),
        ),
    ]))
}

fn digest(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

async fn receipt(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 16 * 1024).await.unwrap()).unwrap()
}

async fn ticket(proxy: &Arc<Proxy>, spec: Value) -> String {
    let request = Request::post(ENDPOINT)
        .header(STREAM_HEADER, "v1")
        .header("x-ssmcp-job-ttl-seconds", "21600")
        .body(Body::from(spec.to_string()))
        .unwrap();
    let result = receipt(forward(proxy, request).await).await;
    assert_eq!(result["stream_sha256"], true);
    assert_eq!(result["sha256"], PENDING);
    assert_eq!(result["expires_in"], 21600);
    format!("{ENDPOINT}/{}", result["id"].as_str().unwrap())
}

async fn head(proxy: &Arc<Proxy>, url: &str) -> Response {
    forward(proxy, Request::head(url).body(Body::empty()).unwrap()).await
}

async fn put(
    proxy: &Arc<Proxy>,
    url: &str,
    offset: u64,
    data: &'static str,
    hash: Option<&str>,
) -> Response {
    let mut request = Request::put(url)
        .header(header::CONTENT_LENGTH, data.len())
        .header("upload-offset", offset);
    if let Some(hash) = hash {
        request = request.header(FINAL_HEADER, hash);
    }
    forward(proxy, request.body(Body::from(data)).unwrap()).await
}

#[tokio::test]
async fn source_replays_prefix_once_and_rechecks_snapshot_before_final_digest() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let path = scratch.0.join("src");
    fs::write(&path, "abcdefgh").unwrap();
    let url = ticket(&proxy, json!({"action":"download","path":"/files/src"})).await;

    for (range, bytes) in [
        ("bytes=0-4", "abcde"),
        ("bytes=1-2", "bc"),
        ("bytes=3-7", "defgh"),
    ] {
        assert_eq!(head(&proxy, &url).await.status(), StatusCode::CONFLICT);
        let response = forward(
            &proxy,
            Request::get(url.as_str())
                .header(header::RANGE, range)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::ETAG], format!("\"{PENDING}\""));
        assert_eq!(to_bytes(response.into_body(), 8).await.unwrap(), bytes);
    }
    let expected = digest(b"abcdefgh");
    assert_eq!(
        head(&proxy, &url).await.headers()[header::ETAG],
        format!("\"{expected}\"")
    );
    fs::write(path, "different").unwrap();
    assert_eq!(
        head(&proxy, &url).await.status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert!(PrefixHash::new().observe(1, b"gap").is_err());
}

#[tokio::test]
async fn staged_upload_is_published_only_after_a_matching_final_digest() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let path = scratch.0.join("dst");
    fs::write(&path, "original").unwrap();
    let hash = digest(b"hello");
    for correct in [false, true] {
        let url = ticket(
            &proxy,
            json!({"action":"upload","path":"/files/dst","overwrite":true,
            "size":5, "sha256":PENDING}),
        )
        .await;
        assert_eq!(
            put(&proxy, &url, 0, "", Some(&hash)).await.status(),
            StatusCode::BAD_REQUEST
        );
        let result = receipt(put(&proxy, &url, 0, "hello", None).await).await;
        assert_eq!(result["offset"], 5);
        assert_eq!(result["status"], "partial");
        assert_eq!(result["sha256"], PENDING);
        let pending = head(&proxy, &url).await;
        assert_eq!(pending.headers()["upload-complete"], "false");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let response = put(
            &proxy,
            &url,
            5,
            "",
            Some(if correct { &hash } else { PENDING }),
        )
        .await;
        if correct {
            let result = receipt(response).await;
            assert_eq!(result["sha256"], hash);
            assert_eq!(result["status"], "complete");
            let completed = head(&proxy, &url).await;
            assert_eq!(completed.headers()[header::ETAG], format!("\"{hash}\""));
            assert_eq!(completed.headers()["upload-complete"], "true");
            assert_eq!(fs::read(&path).unwrap(), b"hello");
        } else {
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(fs::read(&path).unwrap(), b"original");
        }
    }
}

#[tokio::test]
async fn empty_file_can_finalize_but_external_upload_digest_is_fixed() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let hash = digest(b"");
    fs::write(scratch.0.join("empty"), b"").unwrap();
    let src = ticket(&proxy, json!({"action":"download","path":"/files/empty"})).await;
    assert_eq!(
        head(&proxy, &src).await.headers()[header::ETAG],
        format!("\"{hash}\"")
    );
    let dst = ticket(
        &proxy,
        json!({"action":"upload","path":"/files/out","size":0,"sha256":PENDING}),
    )
    .await;
    let result = receipt(put(&proxy, &dst, 0, "", Some(&hash)).await).await;
    assert_eq!(result["sha256"], hash);
    assert_eq!(fs::metadata(scratch.0.join("out")).unwrap().len(), 0);

    let spec = json!({"action":"upload","path":"/files/raw","size":0,"sha256":PENDING});
    let request = Request::post(ENDPOINT)
        .body(Body::from(spec.to_string()))
        .unwrap();
    let raw = receipt(forward(&proxy, request).await).await;
    assert_eq!(raw["expires_in"], TTL.as_secs());
    assert!(raw.get("stream_sha256").is_none());
    let url = format!("{ENDPOINT}/{}", raw["id"].as_str().unwrap());
    assert_eq!(
        put(&proxy, &url, 0, "", Some(&hash)).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put(&proxy, &url, 0, "", None).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(!scratch.0.join("raw").exists());
}

#[tokio::test]
async fn internal_ticket_extended_only_by_progress_and_never_beyond_cap() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let spec = json!({"action":"upload","path":"/files/out","size":1,"sha256":PENDING});
    let request = Request::post(ENDPOINT)
        .header("x-ssmcp-job-ttl-seconds", "21601")
        .body(Body::from(spec.to_string()))
        .unwrap();
    assert_eq!(
        forward(&proxy, request).await.status(),
        StatusCode::BAD_REQUEST
    );
    let url = ticket(&proxy, spec).await;
    let entry = proxy
        .transports
        .transfers
        .entries
        .lock()
        .unwrap()
        .get(url.rsplit('/').next().unwrap())
        .unwrap()
        .clone();
    tokio::time::pause();
    tokio::time::advance(TTL - Duration::from_secs(5)).await;
    assert!(!entry.expired());
    entry.progress();
    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(!entry.expired());
    tokio::time::advance(TTL).await;
    entry.progress();
    assert!(entry.expired());
    proxy.transports.transfers.reap();
    assert!(
        proxy
            .transports
            .transfers
            .entries
            .lock()
            .unwrap()
            .is_empty()
    );
}
