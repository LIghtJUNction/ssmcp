//! Only the owning relay can dispatch these exact-file, pre-authorized actions.
use super::{Proxy, resolve};
use crate::config::native;
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

const HIDDEN: StatusCode = StatusCode::NOT_FOUND;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    ProbeWrite {
        path: String,
    },
    Write {
        path: String,
        text: Option<String>,
        base64: Option<String>,
    },
    Fingerprint {
        path: String,
    },
    Exec {
        path: String,
        sha256: String,
    },
}

enum Ready {
    Value(Value),
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Program(std::fs::File),
}

fn prepare(proxy: &Proxy, action: Action) -> Result<Ready, StatusCode> {
    let path = match &action {
        Action::ProbeWrite { path }
        | Action::Fingerprint { path }
        | Action::Exec { path, .. }
        | Action::Write { path, .. } => path,
    };
    let (mount, tail, cap) = resolve(proxy, path).ok_or(HIDDEN)?;
    let info = mount.info(tail).map_err(|_| HIDDEN)?;
    let name = path.rsplit('/').next().ok_or(HIDDEN)?;
    if info.kind != "file" || proxy.export_slots.is_closed() {
        return Err(HIDDEN);
    }
    if let Action::Exec { sha256, .. } = &action
        && (sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    {
        return Err(BAD);
    }
    if matches!(action, Action::Fingerprint { .. } | Action::Exec { .. }) {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            if !tail.is_empty() || mount.is_directory() || info.mode() & cap & 0o100 == 0 {
                return Err(HIDDEN);
            }
            let (digest, file) = mount.fixed_binary().map_err(|_| HIDDEN)?;
            return match action {
                Action::Fingerprint { .. } => Ok(Ready::Value(
                    json!({"kind":"file","mode":"0100","name":name,"sha256":digest}),
                )),
                Action::Exec { sha256, .. } if sha256 == digest => Ok(Ready::Program(file)),
                _ => Err(HIDDEN),
            };
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        return Err(HIDDEN);
    }
    if !info.exportable || info.mode() & cap & 0o600 != 0o600 {
        return Err(HIDDEN);
    }
    // Only a directly mounted single file has a private source parent.
    if !tail.is_empty() {
        let parent = super::super::filesystem::parent(path);
        // resolve() has already ruled out overlapping child mounts.
        let parent_tail = tail.rsplit_once('/').map_or("", |(parent, _)| parent);
        let ceiling = proxy.mounts.get(parent).map_or(0o777, |m| m.mode());
        let permissions = mount.info(parent_tail).map_err(|_| HIDDEN)?.mode();
        if permissions & ceiling & 0o300 != 0o300 {
            return Err(HIDDEN);
        }
    }
    if let Action::Write { text, base64, .. } = &action {
        let bytes = match (text, base64) {
            (Some(text), None) => text.as_bytes().to_vec(),
            (None, Some(encoded)) => data_encoding::BASE64
                .decode(encoded.as_bytes())
                .map_err(|_| BAD)?,
            _ => return Err(BAD),
        };
        if bytes.len() > native::FILE_LIMIT {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        if proxy.export_slots.is_closed() {
            return Err(StatusCode::GONE);
        }
        mount.replace_shared(tail, &bytes).map_err(|_| HIDDEN)?;
        return Ok(Ready::Value(
            json!({"status":"written","bytes_written":bytes.len()}),
        ));
    }
    Ok(Ready::Value(
        json!({"kind":"file","mode":"0600","name":name,"size":info.size}),
    ))
}

pub(super) async fn run(proxy: &Arc<Proxy>, bytes: &[u8]) -> Result<Value, StatusCode> {
    let action: Action = serde_json::from_slice(bytes).map_err(|_| BAD)?;
    let target = Arc::clone(proxy);
    let ready = tokio::task::spawn_blocking(move || prepare(&target, action))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;
    if proxy.export_slots.is_closed() {
        return Err(StatusCode::GONE);
    }
    match ready {
        Ready::Value(value) => Ok(value),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Ready::Program(file) => {
            let mut result = crate::proxy::cli::call_fixed(file, &proxy.transports.cli_permits)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            if !result["structuredContent"].is_object() {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            Ok(result["structuredContent"].take())
        }
    }
}
