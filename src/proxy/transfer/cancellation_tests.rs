//! Exercise HTTP-future cancellation with real streamed bodies and disk output.
use super::*;
use crate::config::{Mount, Mounts, native::tests::Scratch};
use std::{fs, path::Path};
use tokio::sync::{mpsc, oneshot};

fn proxy(scratch: &Scratch) -> Arc<Proxy> {
    Proxy::new(Mounts::from([
        ("/".to_owned(), Mount::Directory),
        (
            "/files".to_owned(),
            Mount::Native(Arc::new(scratch.mount(false))),
        ),
    ]))
}

fn payload(size: usize) -> Vec<u8> {
    (0..size).map(|index| (index % 251) as u8).collect()
}

async fn prepare_file(proxy: &Arc<Proxy>, name: &str, bytes: &[u8]) -> String {
    let sha256 =
        data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    let response = forward(
        proxy,
        Request::builder()
            .method(Method::POST)
            .uri(ENDPOINT)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "action":"upload","path":format!("/files/{name}"),
                    "size":bytes.len(),"sha256":sha256,"overwrite":false,
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&response).unwrap();
    assert_eq!(receipt["status"], "ready");
    receipt["id"].as_str().unwrap().to_owned()
}

type BodySender = mpsc::Sender<Result<Bytes, io::Error>>;

fn streaming_upload(
    proxy: Arc<Proxy>,
    id: &str,
    size: usize,
) -> (
    tokio::task::JoinHandle<Response>,
    BodySender,
    oneshot::Receiver<()>,
) {
    let (sender, receiver) = mpsc::channel::<Result<Bytes, io::Error>>(1);
    let (observed, next_poll) = oneshot::channel();
    // The consumer cannot request its second chunk until it has processed the
    // first. This is a stream boundary, not inspection of the transfer's state.
    let body = futures_util::stream::unfold(
        (receiver, Some(observed), false),
        |(mut receiver, mut observed, yielded)| async move {
            if yielded && let Some(observed) = observed.take() {
                let _ = observed.send(());
            }
            receiver
                .recv()
                .await
                .map(|chunk| (chunk, (receiver, observed, true)))
        },
    );
    let request = Request::builder()
        .method(Method::PUT)
        .uri(format!("{ENDPOINT}/{id}"))
        .header(header::CONTENT_LENGTH, size)
        .header("upload-offset", "0")
        .body(Body::from_stream(body))
        .unwrap();
    let handler = tokio::spawn(async move { forward(&proxy, request).await });
    (handler, sender, next_poll)
}

async fn wait_for_partial_disk_write(directory: &Path, expected: usize) {
    timeout(Duration::from_secs(5), async {
        loop {
            let written = fs::read_dir(directory)
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| {
                    // Windows directory entries can retain the old size while
                    // a writer is open; inspect the file through a fresh handle.
                    fs::File::open(entry.path())
                        .and_then(|file| file.metadata())
                        .is_ok_and(|meta| meta.is_file() && meta.len() == expected as u64)
                });
            if written {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("first body chunk must reach disk");
}

async fn request(proxy: &Arc<Proxy>, id: &str, method: Method) -> Response {
    forward(
        proxy,
        Request::builder()
            .method(method)
            .uri(format!("{ENDPOINT}/{id}"))
            .header(header::CONTENT_LENGTH, 0)
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

async fn wait_for_complete(proxy: &Arc<Proxy>, id: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            let response = request(proxy, id, Method::HEAD).await;
            if response.status() == StatusCode::OK
                && response
                    .headers()
                    .get("upload-complete")
                    .is_some_and(|value| value == "true")
            {
                break;
            }
            assert!(
                response.status() == StatusCode::CONFLICT || response.status() == StatusCode::OK,
                "unexpected HEAD status: {}",
                response.status(),
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("independent upload worker must preserve its completion receipt");
}

#[tokio::test]
async fn aborting_http_response_future_preserves_completed_upload_and_receipt() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let bytes = payload(2 * 1024 * 1024 + 37);
    let first = 128 * 1024;
    let id = prepare_file(&proxy, "response-aborted.bin", &bytes).await;
    let (handler, sender, consumed) = streaming_upload(Arc::clone(&proxy), &id, bytes.len());
    sender
        .send(Ok(Bytes::copy_from_slice(&bytes[..first])))
        .await
        .unwrap();
    timeout(Duration::from_secs(5), consumed)
        .await
        .unwrap()
        .unwrap();
    wait_for_partial_disk_write(&scratch.0, first).await;
    assert!(!scratch.0.join("response-aborted.bin").exists());

    // Cancel the outer HTTP future while its upload body remains available.
    // The transfer's worker must own completion independently of that future.
    handler.abort();
    assert!(handler.await.unwrap_err().is_cancelled());
    sender
        .send(Ok(Bytes::copy_from_slice(&bytes[first..])))
        .await
        .unwrap();
    drop(sender);
    wait_for_complete(&proxy, &id).await;

    assert_eq!(
        fs::read(scratch.0.join("response-aborted.bin")).unwrap(),
        bytes
    );
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    let head = request(&proxy, &id, Method::HEAD).await;
    assert_eq!(
        head.headers().get("upload-offset").unwrap(),
        bytes.len().to_string().as_str()
    );
    assert_eq!(head.headers().get("upload-complete").unwrap(), "true");
    assert_eq!(
        request(&proxy, &id, Method::PUT).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        fs::read(scratch.0.join("response-aborted.bin")).unwrap(),
        bytes
    );
}

#[tokio::test]
async fn deleting_in_flight_stream_prevents_publication_and_removes_partial_file() {
    let scratch = Scratch::new();
    let proxy = proxy(&scratch);
    let bytes = payload(1024 * 1024 + 19);
    let first = 96 * 1024;
    let id = prepare_file(&proxy, "cancelled-stream.bin", &bytes).await;
    let (handler, sender, consumed) = streaming_upload(Arc::clone(&proxy), &id, bytes.len());
    sender
        .send(Ok(Bytes::copy_from_slice(&bytes[..first])))
        .await
        .unwrap();
    timeout(Duration::from_secs(5), consumed)
        .await
        .unwrap()
        .unwrap();
    wait_for_partial_disk_write(&scratch.0, first).await;

    assert_eq!(
        request(&proxy, &id, Method::DELETE).await.status(),
        StatusCode::NO_CONTENT
    );
    // Even if the sender finishes immediately after the successful DELETE,
    // the accepted cancellation must prevent publication of the final name.
    let _ = sender
        .send(Ok(Bytes::copy_from_slice(&bytes[first..])))
        .await;
    drop(sender);
    let response = timeout(Duration::from_secs(5), handler)
        .await
        .unwrap()
        .unwrap();
    assert!(
        response.status().is_client_error(),
        "cancelled stream returned {}",
        response.status()
    );
    assert!(!scratch.0.join("cancelled-stream.bin").exists());
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    assert_eq!(
        request(&proxy, &id, Method::HEAD).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[cfg(unix)]
#[tokio::test]
async fn losing_ancestor_lookup_permission_before_commit_discards_the_upload() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    fs::create_dir(scratch.0.join("nested")).unwrap();
    let proxy = proxy(&scratch);
    let bytes = payload(64 * 1024 + 19);
    let first = 32 * 1024;
    let id = prepare_file(&proxy, "nested/revoked.bin", &bytes).await;
    let (handler, sender, consumed) = streaming_upload(Arc::clone(&proxy), &id, bytes.len());
    sender
        .send(Ok(Bytes::copy_from_slice(&bytes[..first])))
        .await
        .unwrap();
    timeout(Duration::from_secs(5), consumed)
        .await
        .unwrap()
        .unwrap();
    let permissions = fs::metadata(&scratch.0).unwrap().permissions();
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o600)).unwrap();
    let _ = sender
        .send(Ok(Bytes::copy_from_slice(&bytes[first..])))
        .await;
    drop(sender);
    let result = timeout(Duration::from_secs(5), handler).await;
    fs::set_permissions(&scratch.0, permissions).unwrap();
    assert_eq!(result.unwrap().unwrap().status(), StatusCode::FORBIDDEN);
    assert!(!scratch.0.join("nested/revoked.bin").exists());
    assert_eq!(fs::read_dir(scratch.0.join("nested")).unwrap().count(), 0);
}
