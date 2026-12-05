//! Transparent storage compression for `sync_candidates.body`.
//!
//! Stored bodies are either the raw canonical candidate bytes (legacy rows
//! and rows that do not shrink) or a self-describing frame: a four-byte magic
//! prefix, a ten-digit zero-padded ASCII uncompressed length, and a raw
//! DEFLATE stream. Canonical bodies are sorted JSON starting with `{`, so the
//! magic can never collide with a raw payload. The ASCII length lets SQL
//! recover the uncompressed size from the first header bytes alone, keeping
//! Count/Hash byte accounting O(1) and bit-identical to uncompressed storage.
//! The wire protocol never sees these frames: every read path decodes before
//! validation, digest checks, or transfer.
use anyhow::{Result, ensure};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use sea_orm::sea_query::Expr;
use std::io::{Read, Write};
use sync::protocol;

/// "RSC\x01": Rune Sync Compressed body, framing version 1.
pub const MAGIC: [u8; 4] = [0x52, 0x53, 0x43, 0x01];
/// Magic plus the fixed-width ASCII uncompressed length.
pub const HEADER_LEN: usize = 14;
/// Bodies at or below this size are stored raw; DEFLATE cannot pay for its
/// header on tiny payloads.
pub const MIN_COMPRESS_BYTES: usize = 128;

/// SQL expression yielding the uncompressed body length for both framings.
/// Only the first header bytes of a compressed row are read.
const UNCOMPRESSED_LEN_SQL: &str = "CASE WHEN substr(body, 1, 4) = X'52534301' \
     THEN CAST(substr(body, 5, 10) AS INTEGER) ELSE length(body) END";

/// Whether a stored body carries the compression frame.
pub fn is_compressed(stored: &[u8]) -> bool {
    stored.len() >= MAGIC.len() && stored[..MAGIC.len()] == MAGIC
}

/// The uncompressed-length expression for header and integrity queries.
pub fn uncompressed_len_expr() -> Expr {
    Expr::cust(UNCOMPRESSED_LEN_SQL)
}

/// SQL predicate matching legacy uncompressed rows worth compressing.
pub fn legacy_scan_expr() -> Expr {
    Expr::cust(
        "substr(body, 1, 4) != X'52534301' AND length(body) > 128 \
         AND length(body) <= 65536",
    )
}

/// Frame `raw` only when the compressed form is strictly smaller; otherwise
/// return the raw bytes untouched. Deterministic for identical input.
pub fn encode(raw: &[u8]) -> Vec<u8> {
    if raw.len() < MIN_COMPRESS_BYTES {
        return raw.to_vec();
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
    if encoder.write_all(raw).is_err() {
        return raw.to_vec();
    }
    let Ok(compressed) = encoder.finish() else {
        return raw.to_vec();
    };
    if HEADER_LEN + compressed.len() >= raw.len() {
        return raw.to_vec();
    }
    let mut framed = Vec::with_capacity(HEADER_LEN + compressed.len());
    framed.extend_from_slice(&MAGIC);
    framed.extend_from_slice(format!("{:010}", raw.len()).as_bytes());
    framed.extend_from_slice(&compressed);
    framed
}

/// Recover the canonical bytes from either framing. Legacy raw bodies pass
/// through unchanged; framed bodies are inflated and checked against their
/// declared length and the candidate size limit.
pub fn decode(stored: &[u8]) -> Result<Vec<u8>> {
    if !is_compressed(stored) {
        return Ok(stored.to_vec());
    }
    ensure!(
        stored.len() > HEADER_LEN,
        "truncated compressed candidate body"
    );
    let digits = &stored[MAGIC.len()..HEADER_LEN];
    ensure!(
        digits.iter().all(u8::is_ascii_digit),
        "invalid compressed candidate header"
    );
    let declared: usize = std::str::from_utf8(digits)?.parse()?;
    ensure!(
        declared > 0 && declared as u64 <= protocol::MAX_CANDIDATE_BYTES,
        "invalid compressed candidate length"
    );
    let mut decoder = DeflateDecoder::new(&stored[HEADER_LEN..]);
    let mut out = Vec::new();
    let read = decoder
        .by_ref()
        .take(declared as u64 + 1)
        .read_to_end(&mut out)?;
    ensure!(
        read == declared && out.len() == declared,
        "compressed candidate length mismatch"
    );
    ensure!(
        decoder.total_in() == (stored.len() - HEADER_LEN) as u64,
        "trailing bytes after compressed candidate"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compressible(len: usize) -> Vec<u8> {
        format!(
            "{{\"text\":\"{}\"}}",
            "the quick brown fox jumps over the lazy dog. ".repeat(len / 45 + 1)
        )
        .into_bytes()
    }

    #[test]
    fn round_trip_and_passthrough() {
        let raw = compressible(4096);
        let framed = encode(&raw);
        assert!(is_compressed(&framed));
        assert!(framed.len() < raw.len());
        assert_eq!(decode(&framed).unwrap(), raw);
        // Raw JSON passes through untouched in both directions.
        assert_eq!(encode(&raw[..64]), raw[..64]);
        assert_eq!(decode(&raw).unwrap(), raw);
        assert!(!is_compressed(&raw));
    }

    #[test]
    fn incompressible_bodies_stay_raw() {
        // xorshift64* output: high entropy with no exploitable redundancy.
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let raw: Vec<u8> = (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        let stored = encode(&raw);
        assert_eq!(stored, raw);
    }

    #[test]
    fn magic_never_collides_with_canonical_json() {
        assert_ne!(MAGIC[0], b'{');
        let raw = compressible(2048);
        assert!(!is_compressed(&raw));
    }

    #[test]
    fn corrupt_frames_are_rejected() {
        let raw = compressible(2048);
        let framed = encode(&raw);
        assert!(decode(&framed[..HEADER_LEN]).is_err());
        assert!(decode(&framed[..framed.len() - 1]).is_err());
        let mut bad_digits = framed.clone();
        bad_digits[4] = b'x';
        assert!(decode(&bad_digits).is_err());
        let mut bad_length = framed.clone();
        bad_length[4..HEADER_LEN].copy_from_slice(b"0000000001");
        assert!(decode(&bad_length).is_err());
        let mut oversized = framed.clone();
        oversized[4..HEADER_LEN].copy_from_slice(b"0000065537");
        assert!(decode(&oversized).is_err());
        let mut trailing = framed.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_err());
    }

    #[test]
    fn encoding_is_deterministic() {
        let raw = compressible(4096);
        assert_eq!(encode(&raw), encode(&raw));
    }
}
