//! Framing for negotiated file channels only. Each WebSocket message is an
//! independent block. Empty still means FIN, 0 prefixes literal bytes, and 1
//! precedes a big-endian u16 original length and a raw LZ4 block.
use super::{CHUNK_SIZE, START};
use crate::Result;
use lz4_flex::block;

pub(super) const HEADER: &str = "x-ssmcp-transfer-codec";
pub(super) const OFFER: &str = "lz4-block-v1";
pub(super) const FRAME_SIZE_HEADER: &str = "x-ssmcp-frame-size";
pub(super) const FRAME_SIZE_64K: &str = "65536";
pub(super) const LZ4_START: &str = "ssmcp-connect-lz4-v1";
const MIN_BLOCK: usize = 1024;
const MAX_BLOCK: usize = CHUNK_SIZE - 1;
const INITIAL_SKIP: u8 = 7;
const MAX_SKIP_SHIFT: u8 = 3;

fn incompressible_skip(streak: u8) -> u8 {
    ((INITIAL_SKIP + 1) << streak.min(MAX_SKIP_SHIFT)) - 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Raw,
    Lz4,
    Raw64k,
    Lz4_64k,
}

impl Codec {
    pub(super) fn from_start_message(message: &str) -> Option<Self> {
        match message {
            super::START => Some(Self::Raw),
            LZ4_START => Some(Self::Lz4),
            "ssmcp-connect-64k-v1" => Some(Self::Raw64k),
            "ssmcp-connect-64k-lz4-v1" => Some(Self::Lz4_64k),
            _ => None,
        }
    }

    pub(super) fn is_lz4(self) -> bool {
        matches!(self, Self::Lz4 | Self::Lz4_64k)
    }

    pub(super) fn chunk_size(self) -> usize {
        match self {
            Self::Raw | Self::Lz4 => super::CHUNK_SIZE,
            Self::Raw64k | Self::Lz4_64k => super::LARGE_CHUNK_SIZE,
        }
    }

    pub(super) fn with_64k(self, allow_64k: bool) -> Self {
        if !allow_64k {
            return self;
        }
        match self {
            Self::Raw => Self::Raw64k,
            Self::Lz4 => Self::Lz4_64k,
            other => other,
        }
    }

    pub(super) fn start(self) -> &'static str {
        match self {
            Self::Raw => START,
            Self::Lz4 => LZ4_START,
            Self::Raw64k => "ssmcp-connect-64k-v1",
            Self::Lz4_64k => "ssmcp-connect-64k-lz4-v1",
        }
    }

    pub(super) fn capacity(self) -> usize {
        match self {
            Self::Raw => CHUNK_SIZE,
            Self::Lz4 => MAX_BLOCK,
            Self::Raw64k => super::LARGE_CHUNK_SIZE,
            Self::Lz4_64k => super::LARGE_CHUNK_SIZE - 1,
        }
    }

    #[cfg(test)]
    pub(super) fn decode<'a>(self, frame: &'a [u8], scratch: &'a mut Vec<u8>) -> Result<&'a [u8]> {
        self.decode_with_limit(frame, scratch, MAX_BLOCK)
    }

    pub(super) fn decode_with_limit<'a>(
        self,
        frame: &'a [u8],
        scratch: &'a mut Vec<u8>,
        limit: usize,
    ) -> Result<&'a [u8]> {
        if !self.is_lz4() {
            return Ok(frame);
        }
        match frame {
            [0, bytes @ ..] if !bytes.is_empty() && bytes.len() <= limit => Ok(bytes),
            [1, hi, lo, bytes @ ..] => {
                let len = u16::from_be_bytes([*hi, *lo]) as usize;
                if len > limit || bytes.len() + 3 >= len {
                    return Err("invalid transfer block length".into());
                }
                scratch.resize(len, 0);
                if block::decompress_into(bytes, scratch)? != len {
                    return Err("incomplete transfer block".into());
                }
                Ok(scratch)
            }
            _ => Err("invalid transfer block".into()),
        }
    }
}

#[derive(Default)]
pub(super) struct Encoder {
    #[cfg(any(test, target_arch = "wasm32"))]
    scratch: Vec<u8>,
    skip: u8,
    incompressible_streak: u8,
}

impl Encoder {
    fn compress_into(&mut self, bytes: &[u8], out: &mut [u8]) -> Result<Option<usize>> {
        debug_assert!(bytes.len() <= super::LARGE_CHUNK_SIZE - 1);
        if bytes.len() < MIN_BLOCK {
            self.skip = 0;
            self.incompressible_streak = 0;
        } else if self.skip == 0 {
            let size = block::compress_into(bytes, &mut out[3..])? + 3;
            // Require at least 5% savings including the compressed header.
            if size * 100 <= bytes.len() * 95 {
                self.incompressible_streak = 0;
                out[0] = 1;
                out[1..3].copy_from_slice(&(bytes.len() as u16).to_be_bytes());
                return Ok(Some(size));
            }
            // Already compressed media backs off probes exponentially (7 -> 15 -> 31 -> 63).
            self.skip = incompressible_skip(self.incompressible_streak);
            self.incompressible_streak = self
                .incompressible_streak
                .saturating_add(1)
                .min(MAX_SKIP_SHIFT);
        } else {
            self.skip -= 1;
        }
        Ok(None)
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn compress(&mut self, bytes: &[u8]) -> Result<Option<&[u8]>> {
        let mut scratch = std::mem::take(&mut self.scratch);
        if bytes.len() >= MIN_BLOCK && self.skip == 0 {
            scratch.resize(block::get_maximum_output_size(bytes.len()) + 3, 0);
        }
        let result = self.compress_into(bytes, &mut scratch)?;
        self.scratch = scratch;
        Ok(result.map(|size| &self.scratch[..size]))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn compress_bytes(
        &mut self,
        bytes: &[u8],
        out: &mut tokio_util::bytes::BytesMut,
    ) -> Result<Option<tokio_util::bytes::Bytes>> {
        if bytes.len() >= MIN_BLOCK && self.skip == 0 {
            out.clear();
            out.resize(block::get_maximum_output_size(bytes.len()) + 3, 0);
        }
        Ok(self.compress_into(bytes, out)?.map(|size| {
            out.truncate(size);
            out.split().freeze()
        }))
    }

    // The Worker receiver shares this file and needs an owned, contiguous block.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn encode(&mut self, codec: Codec, bytes: &[u8]) -> Result<Vec<u8>> {
        if !codec.is_lz4() || bytes.is_empty() {
            return Ok(bytes.to_vec());
        }
        if let Some(frame) = self.compress(bytes)? {
            return Ok(frame.to_vec());
        }
        let mut frame = Vec::with_capacity(bytes.len() + 1);
        frame.push(0);
        frame.extend_from_slice(bytes);
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_channels_and_half_close_stay_byte_exact() {
        let mut encoder = Encoder::default();
        let mut scratch = Vec::new();
        for payload in [vec![0; CHUNK_SIZE], vec![1; 2048], Vec::new()] {
            let frame = encoder.encode(Codec::Raw, &payload).unwrap();
            assert_eq!(frame, payload);
            assert_eq!(Codec::Raw.decode(&frame, &mut scratch).unwrap(), payload);
        }
        assert!(encoder.encode(Codec::Lz4, &[]).unwrap().is_empty());
        assert!(encoder.scratch.is_empty());
    }

    #[test]
    fn blocks_switch_between_literal_and_compressed_without_a_dictionary() {
        let mut encoder = Encoder::default();
        let mut scratch = Vec::new();
        let mut seed = 123_u32;
        let noise: Vec<u8> = (0..MAX_BLOCK)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        let text = vec![b'a'; MAX_BLOCK];
        let mut round_trip = |data: &[u8], tag: u8| {
            let frame = encoder.encode(Codec::Lz4, data).unwrap();
            assert!(frame.len() <= CHUNK_SIZE);
            assert_eq!(frame[0], tag);
            if tag == 1 {
                assert!(frame.len() * 100 <= data.len() * 95);
            }
            assert_eq!(Codec::Lz4.decode(&frame, &mut scratch).unwrap(), data);
        };
        round_trip(&text[..MIN_BLOCK - 1], 0);
        round_trip(&text[..MIN_BLOCK], 1);
        round_trip(&noise, 0);
        for _ in 0..7 {
            round_trip(&text, 0);
        }
        round_trip(&text, 1);
        round_trip(&noise, 0);
        round_trip(b"next request", 0);
        round_trip(&text, 1);
    }

    #[test]
    fn rejects_bad_tags_lengths_and_truncated_blocks() {
        let mut scratch = Vec::new();
        for frame in [
            &[0][..],
            &[2, 0],
            &[1, 0],
            &[1, 0xff, 0xff, 0],
            &[1, 0, 0, 0],
        ] {
            assert!(Codec::Lz4.decode(frame, &mut scratch).is_err());
        }
        let mut frame = Encoder::default().encode(Codec::Lz4, &[42; 4096]).unwrap();
        frame[2] = 1;
        assert!(Codec::Lz4.decode(&frame, &mut scratch).is_err());
        frame[2] = 0;
        frame.truncate(frame.len() / 2);
        assert!(Codec::Lz4.decode(&frame, &mut scratch).is_err());
        assert!(scratch.len() <= MAX_BLOCK);
    }

    #[test]
    fn incompressible_streams_back_off_probes_and_reset_on_compressible_data() {
        let mut encoder = Encoder::default();
        let mut scratch = Vec::new();
        let mut seed = 456_u32;
        let noise: Vec<u8> = (0..MAX_BLOCK)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        let text = vec![b'z'; MAX_BLOCK];
        for expected_skip in [7_usize, 15, 31, 63] {
            let probe = encoder.encode(Codec::Lz4, &noise).unwrap();
            assert_eq!(probe[0], 0);
            assert_eq!(Codec::Lz4.decode(&probe, &mut scratch).unwrap(), noise);
            for _ in 0..expected_skip {
                let skipped = encoder.encode(Codec::Lz4, &text).unwrap();
                assert_eq!(skipped[0], 0);
                assert_eq!(Codec::Lz4.decode(&skipped, &mut scratch).unwrap(), text);
            }
        }
        // Next probe sees compressible data and resets the backoff streak to 0.
        let compressed = encoder.encode(Codec::Lz4, &text).unwrap();
        assert_eq!(compressed[0], 1);
        assert_eq!(Codec::Lz4.decode(&compressed, &mut scratch).unwrap(), text);

        // A subsequent incompressible block starts back at the initial 7-block window.
        let probe = encoder.encode(Codec::Lz4, &noise).unwrap();
        assert_eq!(probe[0], 0);
        for _ in 0..7 {
            let skipped = encoder.encode(Codec::Lz4, &text).unwrap();
            assert_eq!(skipped[0], 0);
        }
        let recovered = encoder.encode(Codec::Lz4, &text).unwrap();
        assert_eq!(recovered[0], 1);
        assert_eq!(Codec::Lz4.decode(&recovered, &mut scratch).unwrap(), text);
    }
}
