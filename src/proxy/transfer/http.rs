//! HTTP response, header validation, and byte-range parsing helpers for file transfers.
use axum::{
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

pub(super) fn failure(status: StatusCode, message: impl AsRef<str>) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error": message.as_ref()}).to_string(),
    )
        .into_response()
}

pub(in crate::proxy) fn json_response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

pub(super) fn decimal(headers: &HeaderMap, name: &str) -> Result<Option<u64>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let value = value.to_str().map_err(|_| ())?;
    if values.next().is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    value.parse().map(Some).map_err(|_| ())
}

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn valid_id(id: &str) -> bool {
    valid_hex(id, 32)
}

pub(super) fn valid_hash(hash: &str) -> bool {
    valid_hex(hash, 64)
}

pub(crate) fn byte_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let parse = |s: &str| -> Option<u64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    if size == 0 {
        return None;
    }
    if start.is_empty() {
        let count = parse(end)?;
        if count == 0 {
            return None;
        }
        return Some((size.saturating_sub(count), size - 1));
    }
    let start = parse(start)?;
    let end = if end.is_empty() {
        size - 1
    } else {
        parse(end)?.min(size - 1)
    };
    (start <= end && start < size).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn validates_ids_hashes_and_decimal_headers() {
        assert!(valid_id(&"a".repeat(32)));
        assert!(!valid_id(&"A".repeat(32)));
        assert!(!valid_id(&"a".repeat(31)));
        assert!(valid_hash(&"0".repeat(64)));
        assert!(!valid_hash(&"g".repeat(64)));

        let mut headers = HeaderMap::new();
        assert_eq!(decimal(&headers, "x-len"), Ok(None));
        headers.insert("x-len", HeaderValue::from_static("4096"));
        assert_eq!(decimal(&headers, "x-len"), Ok(Some(4096)));
        headers.insert("x-len", HeaderValue::from_static("-1"));
        assert_eq!(decimal(&headers, "x-len"), Err(()));
        headers.insert("x-len", HeaderValue::from_static("10"));
        headers.append("x-len", HeaderValue::from_static("20"));
        assert_eq!(decimal(&headers, "x-len"), Err(()));
    }

    #[test]
    fn parses_bounded_and_suffix_byte_ranges() {
        assert_eq!(byte_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(byte_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(byte_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(byte_range("bytes=-500", 100), Some((0, 99)));
        assert_eq!(byte_range("bytes=50-500", 100), Some((50, 99)));
        assert_eq!(byte_range("bytes=100-105", 100), None);
        assert_eq!(byte_range("bytes=10-5", 100), None);
        assert_eq!(byte_range("bytes=-0", 100), None);
        assert_eq!(byte_range("bytes=0-0", 0), None);
    }
}
