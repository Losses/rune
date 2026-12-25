//! RFC 2104 HMAC-SHA256 authentication primitives built on the existing `sha2` crate.
//!
//! Avoids adding any external dependency to `Cargo.lock` while supporting constant-time
//! verification and 256-bit random keys/nonces for the loopback WebSocket handshake.

use rand::RngExt;
use sha2::{Digest, Sha256};

const BLOCK_SIZE: usize = 64;
const DIGEST_SIZE: usize = 32;

/// Computes RFC 2104 HMAC-SHA256 over `message` using `key`.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; DIGEST_SIZE] {
    let mut padded_key = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        padded_key[..DIGEST_SIZE].copy_from_slice(&hashed);
    } else {
        padded_key[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= padded_key[i];
        opad[i] ^= padded_key[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let outer_digest = outer.finalize();

    let mut out = [0u8; DIGEST_SIZE];
    out.copy_from_slice(&outer_digest);
    out
}

/// Compares two byte slices in constant time with respect to their contents.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates a fresh 256-bit random secret or nonce.
pub(crate) fn random_key_256() -> [u8; 32] {
    let mut key = [0u8; 32];
    rand::rng().fill(&mut key);
    key
}

/// Encodes `bytes` as lowercase hexadecimal.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decodes a hexadecimal string into raw bytes, returning `None` on invalid input.
pub(crate) fn hex_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Computes the expected server proof binding `port` and `server_nonce` to `key`.
pub(crate) fn server_proof_hex(key: &[u8], port: u16, server_nonce: &str) -> String {
    let msg = format!("server:{port}:{server_nonce}");
    hex_encode(&hmac_sha256(key, msg.as_bytes()))
}

/// Computes the expected client proof binding `port` and `server_nonce` to `key`.
pub(crate) fn client_proof_hex(key: &[u8], port: u16, server_nonce: &str) -> String {
    let msg = format!("client:{port}:{server_nonce}");
    hex_encode(&hmac_sha256(key, msg.as_bytes()))
}

/// Verifies a hex-encoded HMAC proof in constant time.
pub(crate) fn verify_hex_proof(expected_hex: &str, actual_hex: &str) -> bool {
    let (Some(expected), Some(actual)) = (hex_decode(expected_hex), hex_decode(actual_hex)) else {
        return false;
    };
    constant_time_eq(&expected, &actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_test_case_1() {
        let key = [0x0bu8; 20];
        let data = b"Hi There";
        let mac = hmac_sha256(&key, data);
        assert_eq!(
            hex_encode(&mac),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn rfc4231_test_case_2() {
        let key = b"Jefe";
        let data = b"what do ya want for nothing?";
        let mac = hmac_sha256(key, data);
        assert_eq!(
            hex_encode(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn rfc4231_test_case_3() {
        let key = [0xaau8; 20];
        let data = [0xddu8; 50];
        let mac = hmac_sha256(&key, &data);
        assert_eq!(
            hex_encode(&mac),
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe"
        );
    }

    #[test]
    fn rfc4231_long_key_hashes_down_to_digest_size() {
        // Test Case 6 from RFC 4231 (131-byte key > 64-byte SHA-256 block size).
        let key = [0xaau8; 131];
        let data = b"Test Using Larger Than Block-Size Key - Hash Key First";
        let mac = hmac_sha256(&key, data);
        assert_eq!(
            hex_encode(&mac),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn constant_time_and_proof_helpers_work() {
        let key = random_key_256();
        let nonce = hex_encode(&random_key_256());
        let sp = server_proof_hex(&key, 45678, &nonce);
        let cp = client_proof_hex(&key, 45678, &nonce);
        assert_ne!(sp, cp);
        assert!(verify_hex_proof(&sp, &sp.to_uppercase()));
        assert!(!verify_hex_proof(&sp, &cp));
        assert!(!verify_hex_proof(&sp, "not-hex"));
        assert!(!constant_time_eq(&[1, 2], &[1, 2, 3]));
    }
}
