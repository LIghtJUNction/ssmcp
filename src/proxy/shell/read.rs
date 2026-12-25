//! Bounded text and base64 read query parsing and UTF-8-safe response rendering.
use crate::{Result, config::native};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadFile {
    pub(in crate::proxy) path: String,
    #[serde(default)]
    encoding: ReadEncoding,
    offset: Option<u64>,
    limit: Option<usize>,
}

impl ReadFile {
    pub(super) fn plain(path: &str) -> Self {
        Self {
            path: path.into(),
            encoding: ReadEncoding::Text,
            offset: None,
            limit: None,
        }
    }

    pub(crate) fn range(&self) -> Option<(u64, usize)> {
        (self.offset.is_some() || self.limit.is_some()).then(|| {
            (
                self.offset.unwrap_or(0),
                self.limit.unwrap_or(native::FILE_LIMIT),
            )
        })
    }

    #[cfg(test)]
    pub(super) fn slice(&self, bytes: &[u8]) -> Result<native::ReadChunk> {
        Ok(match self.range() {
            Some((offset, limit)) => native::read_range(
                std::io::Cursor::new(bytes),
                bytes.len() as u64,
                offset,
                limit,
            )?,
            None => whole_chunk(bytes.to_vec()),
        })
    }
}

#[cfg(test)]
pub(super) fn whole_chunk(bytes: Vec<u8>) -> native::ReadChunk {
    native::ReadChunk {
        size: bytes.len() as u64,
        bytes,
        offset: 0,
    }
}

#[cfg(test)]
pub(crate) fn read_text_file(path: &str, args: Option<&Value>, text: &str) -> Result<Value> {
    let query = match args {
        Some(args) => ReadFile::deserialize(args)?,
        None => ReadFile::plain(path),
    };
    let chunk = query.slice(text.as_bytes())?;
    render_read(path, query, chunk)
}

pub(crate) fn render_read(
    path: &str,
    query: ReadFile,
    mut chunk: native::ReadChunk,
) -> Result<Value> {
    let ranged = query.range().is_some();
    if matches!(query.encoding, ReadEncoding::Text)
        && let Err(error) = std::str::from_utf8(&chunk.bytes)
    {
        if ranged
            && error.error_len().is_none()
            && chunk.offset + (chunk.bytes.len() as u64) < chunk.size
        {
            // Leave an incomplete final code point for the next byte offset.
            chunk.bytes.truncate(error.valid_up_to());
            if chunk.bytes.is_empty() {
                return Err("limit is too small for the next UTF-8 character; increase it".into());
            }
        } else {
            return Err(
                "not UTF-8 or offset is inside a character; use next_offset or base64 encoding"
                    .into(),
            );
        }
    }
    let next_offset = chunk.offset + chunk.bytes.len() as u64;
    let (field, content) = match query.encoding {
        ReadEncoding::Text => ("text", String::from_utf8(chunk.bytes)?),
        ReadEncoding::Base64 => ("base64", data_encoding::BASE64.encode(&chunk.bytes)),
    };
    let mut structured = json!({"path": path});
    structured[field] = json!(content);
    if ranged {
        structured["offset"] = json!(chunk.offset);
        structured["next_offset"] = json!(next_offset);
        structured["size"] = json!(chunk.size);
        structured["eof"] = json!(next_offset == chunk.size);
    }
    Ok(json!({
        "content": [{"type": "text", "text": content}],
        "structuredContent": structured
    }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum ReadEncoding {
    #[default]
    Text,
    Base64,
}
