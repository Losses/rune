//! Binary codecs for History daily rollups and 4-byte-aligned Cosmos BLOBs.

use std::fmt::Write;

use anyhow::{Result, anyhow, bail};
use ring::digest::{Context, SHA256};

/// Current rollup schema version tracked in `history_rollup_meta`.
pub const ROLLUP_VERSION: u32 = 1;

const BLOB_FORMAT_VERSION: u8 = 1;
const BLOB_HEADER_BYTES: usize = 4;

/// Size in bytes of a packed Cosmos Structure-of-Arrays track record.
pub const COSMOS_SOA_RECORD_BYTES: usize = 20;

/// Encode 24 hourly play counts as 96 bytes little-endian (`[u32; 24]`).
pub fn encode_hourly_plays(hours: &[u32; 24]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 * 4);
    for &count in hours {
        out.extend_from_slice(&count.to_le_bytes());
    }
    out
}

/// Decode 24 hourly play counts from a little-endian BLOB.
pub fn decode_hourly_plays(blob: &[u8]) -> [u32; 24] {
    let mut out = [0_u32; 24];
    let (chunks, _) = blob.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().take(24).enumerate() {
        out[idx] = u32::from_le_bytes(*chunk);
    }
    out
}

/// Encode 7 `(plays, completed)` source context pairs as 56 bytes little-endian.
pub fn encode_source_counts(counts: &[(u32, u32); 7]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 * 8);
    for &(plays, completed) in counts {
        out.extend_from_slice(&plays.to_le_bytes());
        out.extend_from_slice(&completed.to_le_bytes());
    }
    out
}

/// Decode 7 `(plays, completed)` source context pairs from a little-endian BLOB.
pub fn decode_source_counts(blob: &[u8]) -> [(u32, u32); 7] {
    let mut out = [(0_u32, 0_u32); 7];
    let (chunks, _) = blob.as_chunks::<8>();
    for (idx, chunk) in chunks.iter().take(7).enumerate() {
        let plays = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let completed = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        out[idx] = (plays, completed);
    }
    out
}

fn write_blob_header(out: &mut Vec<u8>, flags: u8, count_or_dim: u16) {
    out.push(BLOB_FORMAT_VERSION);
    out.push(flags);
    out.extend_from_slice(&count_or_dim.to_le_bytes());
}

fn read_blob_header(blob: &[u8]) -> Result<(u8, u8, u16)> {
    if blob.len() < BLOB_HEADER_BYTES {
        bail!(
            "cosmos blob shorter than 4-byte header: {} bytes",
            blob.len()
        );
    }
    if !blob.len().is_multiple_of(4) {
        bail!("cosmos blob length {} is not 4-byte aligned", blob.len());
    }
    let ver = blob[0];
    if ver != BLOB_FORMAT_VERSION {
        bail!("unsupported cosmos blob version: {ver}");
    }
    let flags = blob[1];
    let count_or_dim = u16::from_le_bytes([blob[2], blob[3]]);
    Ok((ver, flags, count_or_dim))
}

/// Maximum representable finite magnitude in IEEE 754 binary16 (`f16`).
const F16_MAX_FINITE: f32 = 65504.0;

fn checked_blob_len(count: u16, elem_bytes: usize, extra_bytes: usize) -> Result<usize> {
    usize::from(count)
        .checked_mul(elem_bytes)
        .and_then(|n| n.checked_add(BLOB_HEADER_BYTES))
        .and_then(|n| n.checked_add(extra_bytes))
        .ok_or_else(|| anyhow!("cosmos blob length overflow"))
}

fn require_finite_f32(value: f32, field: &str) -> Result<f32> {
    if !value.is_finite() {
        bail!("non-finite f32 value in {field}");
    }
    Ok(value)
}

/// Encode multi-lens 3D coordinates into a 4-byte-aligned BLOB.
///
/// Layout:
/// - Header (4 B): `[ver: u8, flags: u8, count: u16 LE]`
/// - Per entry (16 B): `[lens_id: u8, pad: [u8; 3], x: f32 LE, y: f32 LE, z: f32 LE]`
pub fn encode_coords_blob(lenses: &[(u8, [f32; 3])]) -> Result<Vec<u8>> {
    let count =
        u16::try_from(lenses.len()).map_err(|_| anyhow!("coords lens count exceeds u16::MAX"))?;
    let total_bytes = checked_blob_len(count, 16, 0)?;
    let mut out = Vec::with_capacity(total_bytes);
    write_blob_header(&mut out, 0, count);
    for &(lens_id, xyz) in lenses {
        out.push(lens_id);
        out.extend_from_slice(&[0_u8; 3]);
        for coord in xyz {
            let coord = require_finite_f32(coord, "coords_blob")?;
            out.extend_from_slice(&coord.to_le_bytes());
        }
    }
    Ok(out)
}

/// Decode multi-lens 3D coordinates from a 4-byte-aligned BLOB.
pub fn decode_coords_blob(blob: &[u8]) -> Result<Vec<(u8, [f32; 3])>> {
    let (_, _, count) = read_blob_header(blob)?;
    let expected = checked_blob_len(count, 16, 0)?;
    if blob.len() != expected {
        bail!(
            "coords_blob length mismatch: expected {expected} bytes, got {}",
            blob.len()
        );
    }
    let mut out = Vec::with_capacity(usize::from(count));
    let (chunks, _) = blob[BLOB_HEADER_BYTES..expected].as_chunks::<16>();
    for chunk in chunks {
        let lens_id = chunk[0];
        let x = require_finite_f32(
            f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            "coords_blob.x",
        )?;
        let y = require_finite_f32(
            f32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            "coords_blob.y",
        )?;
        let z = require_finite_f32(
            f32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]),
            "coords_blob.z",
        )?;
        out.push((lens_id, [x, y, z]));
    }
    Ok(out)
}

/// Encode sparse SAE top atoms into a 4-byte-aligned BLOB.
///
/// Layout:
/// - Header (4 B): `[ver: u8, flags: u8, count: u16 LE]`
/// - Per entry (8 B): `[atom_id: u16 LE, pad: u16 LE, activation: f32 LE]`
pub fn encode_sae_top_atoms_blob(atoms: &[(u16, f32)]) -> Result<Vec<u8>> {
    let count =
        u16::try_from(atoms.len()).map_err(|_| anyhow!("sae top atoms count exceeds u16::MAX"))?;
    let total_bytes = checked_blob_len(count, 8, 0)?;
    let mut out = Vec::with_capacity(total_bytes);
    write_blob_header(&mut out, 0, count);
    for &(atom_id, weight) in atoms {
        let weight = require_finite_f32(weight, "sae_top_atoms_blob")?;
        out.extend_from_slice(&atom_id.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&weight.to_le_bytes());
    }
    Ok(out)
}

/// Decode sparse SAE top atoms from a 4-byte-aligned BLOB.
pub fn decode_sae_top_atoms_blob(blob: &[u8]) -> Result<Vec<(u16, f32)>> {
    let (_, _, count) = read_blob_header(blob)?;
    let expected = checked_blob_len(count, 8, 0)?;
    if blob.len() != expected {
        bail!(
            "sae_top_atoms_blob length mismatch: expected {expected} bytes, got {}",
            blob.len()
        );
    }
    let mut out = Vec::with_capacity(usize::from(count));
    let (chunks, _) = blob[BLOB_HEADER_BYTES..expected].as_chunks::<8>();
    for chunk in chunks {
        let atom_id = u16::from_le_bytes([chunk[0], chunk[1]]);
        let weight = require_finite_f32(
            f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            "sae_top_atoms_blob.weight",
        )?;
        out.push((atom_id, weight));
    }
    Ok(out)
}

/// Convert an IEEE 754 `f32` to IEEE 754 binary16 (`f16`) bits with round-to-nearest-even.
pub fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;

    if exp == 0xFF {
        if frac == 0 {
            return sign | 0x7C00;
        }
        let payload = (frac >> 13) as u16;
        return sign | 0x7C00 | payload.max(1);
    }

    let unbiased = exp - 127;
    if unbiased > 15 {
        return sign | 0x7C00;
    }
    if unbiased >= -14 {
        let h_exp = ((unbiased + 15) as u16) << 10;
        let shifted = frac >> 13;
        let round_bit = (frac >> 12) & 1;
        let sticky = frac & 0x0FFF;
        let round_up = round_bit == 1 && (sticky != 0 || (shifted & 1) == 1);
        let mant = shifted + u32::from(round_up);
        if mant == 0x0400 {
            return sign | (h_exp + 0x0400);
        }
        return sign | h_exp | (mant as u16);
    }
    if unbiased >= -24 {
        let full_mant = 0x0080_0000 | frac;
        let shift = (-14 - unbiased) as u32;
        let total_shift = 13 + shift;
        let shifted = full_mant >> total_shift;
        let half_lsb = 1_u32 << (total_shift - 1);
        let remainder = full_mant & ((1_u32 << total_shift) - 1);
        let round_up = remainder > half_lsb || (remainder == half_lsb && (shifted & 1) == 1);
        let mant = shifted + u32::from(round_up);
        return sign | (mant as u16);
    }
    sign
}

/// Convert IEEE 754 binary16 (`f16`) bits back to `f32`.
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1F);
    let frac = u32::from(bits & 0x03FF);

    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        let mut m = frac;
        let mut e = -14_i32;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        let f_exp = ((e + 127) as u32) << 23;
        return f32::from_bits(sign | f_exp | (m << 13));
    }
    if exp == 0x1F {
        if frac == 0 {
            return f32::from_bits(sign | 0x7F80_0000);
        }
        return f32::from_bits(sign | 0x7FC0_0000 | (frac << 13));
    }
    let f_exp = (exp + 112) << 23;
    f32::from_bits(sign | f_exp | (frac << 13))
}

/// Encode dense SAE concept scores as IEEE 754 `f16` LE in a 4-byte-aligned BLOB.
///
/// Layout:
/// - Header (4 B): `[ver: u8, flags: u8, dim: u16 LE]`
/// - Body: `dim` x `u16 LE` + 2 zero padding bytes if `dim` is odd.
pub fn encode_sae_concepts_blob(concepts: &[f32]) -> Result<Vec<u8>> {
    let dim =
        u16::try_from(concepts.len()).map_err(|_| anyhow!("sae concepts dim exceeds u16::MAX"))?;
    let pad_bytes = if dim % 2 == 1 { 2 } else { 0 };
    let total_bytes = checked_blob_len(dim, 2, pad_bytes)?;
    let mut out = Vec::with_capacity(total_bytes);
    write_blob_header(&mut out, 0, dim);
    for &val in concepts {
        let val = require_finite_f32(val, "sae_concepts_blob")?;
        let clamped = val.clamp(-F16_MAX_FINITE, F16_MAX_FINITE);
        out.extend_from_slice(&f32_to_f16(clamped).to_le_bytes());
    }
    if pad_bytes == 2 {
        out.extend_from_slice(&0_u16.to_le_bytes());
    }
    Ok(out)
}

/// Decode dense SAE concept scores from a 4-byte-aligned `f16` BLOB.
pub fn decode_sae_concepts_blob(blob: &[u8]) -> Result<Vec<f32>> {
    let (_, _, dim) = read_blob_header(blob)?;
    let pad_bytes = if dim % 2 == 1 { 2 } else { 0 };
    let padded_len = checked_blob_len(dim, 2, pad_bytes)?;
    if blob.len() != padded_len {
        bail!(
            "sae_concepts_blob length mismatch: expected {padded_len} bytes, got {}",
            blob.len()
        );
    }
    let byte_len = usize::from(dim) * 2;
    let mut out = Vec::with_capacity(usize::from(dim));
    let (chunks, _) = blob[BLOB_HEADER_BYTES..BLOB_HEADER_BYTES + byte_len].as_chunks::<2>();
    for chunk in chunks {
        let bits = u16::from_le_bytes(*chunk);
        let value = require_finite_f32(f16_to_f32(bits), "sae_concepts_blob")?;
        out.push(value);
    }
    Ok(out)
}

/// Encode k-NN neighbors `(file_id, sim_q16)` into a 4-byte-aligned BLOB.
///
/// Layout:
/// - Header (4 B): `[ver: u8, flags: u8, count: u16 LE]`
/// - Per entry (8 B): `[file_id: u32 LE, sim_q16: u16 LE, pad: u16 LE]`
pub fn encode_neighbors_blob(neighbors: &[(u32, u16)]) -> Result<Vec<u8>> {
    let count =
        u16::try_from(neighbors.len()).map_err(|_| anyhow!("neighbors count exceeds u16::MAX"))?;
    let total_bytes = checked_blob_len(count, 8, 0)?;
    let mut out = Vec::with_capacity(total_bytes);
    write_blob_header(&mut out, 0, count);
    for &(file_id, sim_q16) in neighbors {
        out.extend_from_slice(&file_id.to_le_bytes());
        out.extend_from_slice(&sim_q16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
    }
    Ok(out)
}

/// Decode k-NN neighbors `(file_id, sim_q16)` from a 4-byte-aligned BLOB.
pub fn decode_neighbors_blob(blob: &[u8]) -> Result<Vec<(u32, u16)>> {
    let (_, _, count) = read_blob_header(blob)?;
    let expected = checked_blob_len(count, 8, 0)?;
    if blob.len() != expected {
        bail!(
            "neighbors_blob length mismatch: expected {expected} bytes, got {}",
            blob.len()
        );
    }
    let mut out = Vec::with_capacity(usize::from(count));
    let (chunks, _) = blob[BLOB_HEADER_BYTES..expected].as_chunks::<8>();
    for chunk in chunks {
        let file_id = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let sim_q16 = u16::from_le_bytes([chunk[4], chunk[5]]);
        out.push((file_id, sim_q16));
    }
    Ok(out)
}

/// Compute a deterministic SHA-256 pipeline fingerprint over the 5 model/projection artifacts.
pub fn compute_pipeline_sha256(
    model: &str,
    projector: &str,
    sae: &str,
    concepts: &str,
    vocab: &str,
) -> String {
    let mut ctx = Context::new(&SHA256);
    for part in [model, projector, sae, concepts, vocab] {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    let digest = ctx.finish();
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Single node in the packed 20-byte Cosmos SoA buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CosmosSoaNode {
    pub file_id: u32,
    pub sector_id: u8,
    pub coords: [f32; 3],
    pub flags: u8,
    pub play_weight: u16,
}

/// Encode Cosmos nodes into a compact 20-byte-per-track buffer.
///
/// Record layout (20 B, naturally aligned):
/// - `0..4`: `file_id: u32 LE`
/// - `4..16`: `coords: [f32; 3]` LE
/// - `16`: `sector_id: u8`
/// - `17`: `flags: u8`
/// - `18..20`: `play_weight: u16 LE`
pub fn encode_cosmos_soa_20b(nodes: &[CosmosSoaNode]) -> Vec<u8> {
    let cap = nodes.len().saturating_mul(COSMOS_SOA_RECORD_BYTES);
    let mut out = Vec::with_capacity(cap);
    for node in nodes {
        out.extend_from_slice(&node.file_id.to_le_bytes());
        for coord in node.coords {
            let safe = if coord.is_finite() { coord } else { 0.0 };
            out.extend_from_slice(&safe.to_le_bytes());
        }
        out.push(node.sector_id);
        out.push(node.flags);
        out.extend_from_slice(&node.play_weight.to_le_bytes());
    }
    out
}

/// Decode a packed 20-byte-per-track Cosmos buffer.
pub fn decode_cosmos_soa_20b(bytes: &[u8]) -> Result<Vec<CosmosSoaNode>> {
    if !bytes.len().is_multiple_of(COSMOS_SOA_RECORD_BYTES) {
        bail!(
            "packed cosmos SoA buffer length {} is not a multiple of {COSMOS_SOA_RECORD_BYTES}",
            bytes.len()
        );
    }
    let mut out = Vec::with_capacity(bytes.len() / COSMOS_SOA_RECORD_BYTES);
    let (chunks, _) = bytes.as_chunks::<COSMOS_SOA_RECORD_BYTES>();
    for chunk in chunks {
        let file_id = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let x = require_finite_f32(
            f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            "cosmos_soa.x",
        )?;
        let y = require_finite_f32(
            f32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            "cosmos_soa.y",
        )?;
        let z = require_finite_f32(
            f32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]),
            "cosmos_soa.z",
        )?;
        let sector_id = chunk[16];
        let flags = chunk[17];
        let play_weight = u16::from_le_bytes([chunk[18], chunk[19]]);
        out.push(CosmosSoaNode {
            file_id,
            sector_id,
            coords: [x, y, z],
            flags,
            play_weight,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_blobs_tolerate_empty_truncated_and_trailing_bytes() {
        assert_eq!(decode_hourly_plays(&[]), [0_u32; 24]);
        assert_eq!(decode_hourly_plays(&[1]), [0_u32; 24]);
        assert_eq!(decode_hourly_plays(&[7, 0, 0, 0, 0xFF]), {
            let mut expected = [0_u32; 24];
            expected[0] = 7;
            expected
        });
        let mut oversized_hourly = encode_hourly_plays(&[3_u32; 24]);
        oversized_hourly.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF, 0x42]);
        assert_eq!(decode_hourly_plays(&oversized_hourly), [3_u32; 24]);

        assert_eq!(decode_source_counts(&[]), [(0_u32, 0_u32); 7]);
        assert_eq!(decode_source_counts(&[1, 2, 3]), [(0_u32, 0_u32); 7]);
        let mut oversized_sources = encode_source_counts(&[(5, 2); 7]);
        oversized_sources.extend_from_slice(&[0xAA; 11]);
        assert_eq!(decode_source_counts(&oversized_sources), [(5, 2); 7]);
    }

    #[test]
    fn cosmos_decoders_reject_adversarial_headers_truncation_oom_and_trailing_garbage() {
        let adversarial: Vec<Vec<u8>> = vec![
            vec![],
            vec![1],
            vec![1, 0, 0],
            vec![2, 0, 0, 0],                   // unknown version 2
            vec![0, 0, 0, 0],                   // unknown version 0
            vec![1, 0, 0xFF, 0xFF],             // u16::MAX count with 0 body bytes (OOM guard)
            vec![1, 0, 0xFF, 0xFF, 0, 0, 0, 0], // u16::MAX count with 4 body bytes
            vec![1, 0, 1, 0],                   // count=1 truncated
            vec![1, 0, 0, 0, 0, 0, 0, 0],       // count=0 with 4 bytes trailing garbage
            vec![1, 0, 0, 0, 0],                // unaligned 5 bytes
        ];

        for payload in &adversarial {
            assert!(
                decode_coords_blob(payload).is_err(),
                "coords_blob should reject {payload:?}"
            );
            assert!(
                decode_sae_top_atoms_blob(payload).is_err(),
                "sae_top_atoms_blob should reject {payload:?}"
            );
            assert!(
                decode_sae_concepts_blob(payload).is_err(),
                "sae_concepts_blob should reject {payload:?}"
            );
            assert!(
                decode_neighbors_blob(payload).is_err(),
                "neighbors_blob should reject {payload:?}"
            );
        }

        // Valid empty header (count=0) must decode to empty Vec.
        let empty_v1 = [1_u8, 0, 0, 0];
        assert!(decode_coords_blob(&empty_v1).unwrap().is_empty());
        assert!(decode_sae_top_atoms_blob(&empty_v1).unwrap().is_empty());
        assert!(decode_sae_concepts_blob(&empty_v1).unwrap().is_empty());
        assert!(decode_neighbors_blob(&empty_v1).unwrap().is_empty());
    }

    #[test]
    fn cosmos_codecs_reject_non_finite_f32_and_f16_values() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(encode_coords_blob(&[(0, [bad, 0.0, 0.0])]).is_err());
            assert!(encode_coords_blob(&[(0, [0.0, bad, 0.0])]).is_err());
            assert!(encode_coords_blob(&[(0, [0.0, 0.0, bad])]).is_err());
            assert!(encode_sae_top_atoms_blob(&[(1, bad)]).is_err());
            assert!(encode_sae_concepts_blob(&[0.5, bad]).is_err());

            // Craft raw BLOBs containing non-finite f32 bits directly.
            let mut raw_coords = vec![1_u8, 0, 1, 0, 0, 0, 0, 0];
            raw_coords.extend_from_slice(&bad.to_le_bytes());
            raw_coords.extend_from_slice(&0.0_f32.to_le_bytes());
            raw_coords.extend_from_slice(&0.0_f32.to_le_bytes());
            assert!(decode_coords_blob(&raw_coords).is_err());

            let mut raw_atoms = vec![1_u8, 0, 1, 0, 1, 0, 0, 0];
            raw_atoms.extend_from_slice(&bad.to_le_bytes());
            assert!(decode_sae_top_atoms_blob(&raw_atoms).is_err());

            // Craft raw SoA 20B record with non-finite coord.
            let mut raw_soa = Vec::with_capacity(COSMOS_SOA_RECORD_BYTES);
            raw_soa.extend_from_slice(&1_u32.to_le_bytes());
            raw_soa.extend_from_slice(&bad.to_le_bytes());
            raw_soa.extend_from_slice(&0.0_f32.to_le_bytes());
            raw_soa.extend_from_slice(&0.0_f32.to_le_bytes());
            raw_soa.extend_from_slice(&[0, 1, 1, 0]);
            assert!(decode_cosmos_soa_20b(&raw_soa).is_err());

            // encode_cosmos_soa_20b must sanitize non-finite coords to 0.0.
            let packed = encode_cosmos_soa_20b(&[CosmosSoaNode {
                file_id: 42,
                sector_id: 2,
                coords: [bad, 1.0, -1.0],
                flags: 1,
                play_weight: 5,
            }]);
            let decoded = decode_cosmos_soa_20b(&packed).unwrap();
            assert_eq!(decoded[0].coords, [0.0, 1.0, -1.0]);
        }

        // Raw f16 NaN (0x7E00), +Inf (0x7C00), -Inf (0xFC00) in sae_concepts_blob.
        for bad_f16 in [0x7E00_u16, 0x7C00, 0xFC00, 0x7FFF, 0xFFFF] {
            let mut raw = vec![1_u8, 0, 1, 0];
            raw.extend_from_slice(&bad_f16.to_le_bytes());
            raw.extend_from_slice(&0_u16.to_le_bytes());
            assert!(
                decode_sae_concepts_blob(&raw).is_err(),
                "f16 bits {bad_f16:#06x} should be rejected"
            );
        }

        // Large finite f32 must clamp to finite f16 instead of overflowing to f16 Inf.
        let encoded = encode_sae_concepts_blob(&[1e20_f32, -1e20_f32]).unwrap();
        let decoded = decode_sae_concepts_blob(&encoded).unwrap();
        assert_eq!(decoded, vec![65504.0_f32, -65504.0_f32]);
    }
}
