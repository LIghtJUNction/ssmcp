//! Offline reads are served through Meter. Every block requires a fresh
//! authorization. The receiver cannot choose an object store, bucket or key.
use super::*;
use crate::{config::native as file, proxy};
use axum::body::Bytes;
use data_encoding::BASE64;

const BLOCK: u64 = 1024 * 1024;

pub(super) async fn capture(relay: &Relay, meter: &Meter, req: Request) -> Http<Response> {
    if req.method() != Method::POST {
        return Err(MISS);
    }
    let body = timeout(Duration::from_secs(5), to_bytes(req.into_body(), 512))
        .await
        .map_err(|_| BAD)?
        .map_err(|_| BAD)?;
    let token: Value = serde_json::from_slice(&body).map_err(|_| BAD)?;
    let info = meter.shares(&json!({"op":"capture","action":string(&token,"action")?,"ticket":string(&token,"ticket")?})).await?;
    let peer = relay
        .wait_for_named_publisher(string(&info, "owner_key")?, string(&info, "device")?)
        .await
        .ok_or(OFF)?;
    let file = native(
        &peer,
        &json!({"op":"download","path":string(&info,"path")?}),
        None,
    )
    .await?;
    if file.status() != StatusCode::OK {
        return Err(MISS);
    }
    let length = file
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(OFF)?;
    if length > 32 * BLOCK {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Response::builder()
        .header(header::CONTENT_LENGTH, length)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header("x-ssmcp-capture", "1")
        .body(file.into_body())
        .map_err(|_| OFF)
}

async fn part(meter: &Meter, check: &Value, start: u64, end: u64) -> Http<Bytes> {
    let mut q = check.clone();
    q["op"] = json!("snapshot");
    q["block"] = json!(start / BLOCK);
    let reply = meter.shares(&q).await?;
    let data = BASE64
        .decode(string(&reply, "data")?.as_bytes())
        .map_err(|_| OFF)?;
    let offset = (start % BLOCK) as usize;
    let stop = offset + (end - start).min(BLOCK - start % BLOCK) as usize;
    if stop > data.len() || stop <= offset {
        return Err(OFF);
    }
    Ok(Bytes::from(data).slice(offset..stop))
}

pub(super) async fn download(
    meter: &Meter,
    check: Value,
    size: u64,
    name: &str,
    head: bool,
    range: Option<HeaderValue>,
) -> Http<Response> {
    let mut response = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename*=UTF-8''{}", encode(name)),
        );
    let (start, end) = if let Some(range) = range {
        let Some((first, last)) = range.to_str().ok().and_then(|v| proxy::byte_range(v, size))
        else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .map_err(|_| OFF);
        };
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {first}-{last}/{size}"),
        );
        (first, last + 1)
    } else {
        (0, size)
    };
    let body = if head || end == start {
        Body::empty()
    } else {
        let chunks = stream::try_unfold(
            (meter.clone(), check.clone(), start),
            move |(m, q, pos)| async move {
                if pos >= end {
                    return Ok::<_, io::Error>(None);
                }
                let bytes = part(&m, &q, pos, end)
                    .await
                    .map_err(|_| io::Error::other("snapshot unavailable"))?;
                let next = pos + bytes.len() as u64;
                Ok(Some((bytes, (m, q, next))))
            },
        );
        checked_body(meter, check, Body::from_stream(chunks)).await?
    };
    response
        .header(header::CONTENT_LENGTH, end - start)
        .body(body)
        .map_err(|_| OFF)
}

pub(super) async fn named(
    meter: &Meter,
    mut check: Value,
    size: u64,
    mut op: Value,
) -> Http<Response> {
    let path = string(&op, "path")?.to_owned();
    let output = match string(&op, "op")? {
        "stat" => {
            output(json!({"path":path,"kind":"file","mode":"0400","size":size,"snapshot":true}))
        }
        "read" => {
            op.as_object_mut().ok_or(BAD)?.remove("op");
            let query: proxy::ReadFile = serde_json::from_value(op).map_err(|_| BAD)?;
            if query.range().is_none() && size > file::FILE_LIMIT as u64 {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let (offset, limit) = query.range().unwrap_or((0, file::FILE_LIMIT));
            if offset > size || !(1..=file::FILE_LIMIT).contains(&limit) {
                return Err(BAD);
            }
            let end = size.min(offset + limit as u64);
            let mut bytes = Vec::with_capacity((end - offset) as usize);
            while offset + (bytes.len() as u64) < end {
                let chunk = part(meter, &check, offset + bytes.len() as u64, end).await?;
                bytes.extend_from_slice(&chunk);
            }
            proxy::render_read(
                &path,
                query,
                file::ReadChunk {
                    bytes,
                    offset,
                    size,
                },
            )
            .map_err(|_| BAD)?
        }
        _ => return Err(MISS),
    }
    .to_string();
    check["bytes"] = json!(output.len());
    meter.shares(&check).await?;
    Ok(([(header::CONTENT_TYPE, "application/json")], output).into_response())
}
