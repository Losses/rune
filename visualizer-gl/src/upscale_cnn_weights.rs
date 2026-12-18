//! Embedded per-scene FP16 weights for the 2-layer luma-residual `SceneCnn`
//! 2x upscaler (`RCNN` v1 binary format, 824 bytes per `(scene, tier)` blob).

use visualizer::DeviceTier;

/// Magic bytes identifying a Rune CNN weight blob.
pub const RCNN_MAGIC: &[u8; 4] = b"RCNN";
/// Supported binary format version.
pub const RCNN_VERSION: u16 = 1;
/// Header flag bit indicating IEEE-754 little-endian FP16 weights.
pub const RCNN_FLAG_FP16: u16 = 1;
/// Number of parameters in `conv0`: `4 * 3 * 3 * 3 + 4 = 112`.
pub const RCNN_CONV0_COUNT: u16 = 112;
/// Number of parameters in `conv1`: `4 * 8 * 3 * 3 + 4 = 292`.
pub const RCNN_CONV1_COUNT: u16 = 292;
/// Total FP16 parameter count (`112 + 292 = 404`).
pub const RCNN_TOTAL_PARAMS: usize = (RCNN_CONV0_COUNT as usize) + (RCNN_CONV1_COUNT as usize);
/// Byte size of the `RCNN` v1 header (`<4sHHHHI`).
pub const RCNN_HEADER_BYTES: usize = 16;
/// Exact byte size of a valid `RCNN` v1 FP16 weight file (`16 + 404 * 2 = 824`).
pub const RCNN_FILE_BYTES: usize = RCNN_HEADER_BYTES + RCNN_TOTAL_PARAMS * 2;

const ARMILLARY_T0: &[u8] = include_bytes!("../assets/upscale_cnn/armillary_t0.bin");
const ARMILLARY_T1: &[u8] = include_bytes!("../assets/upscale_cnn/armillary_t1.bin");
const ARMILLARY_HIGH: &[u8] = include_bytes!("../assets/upscale_cnn/armillary_high.bin");

const BELLAMY_T0: &[u8] = include_bytes!("../assets/upscale_cnn/bellamy_t0.bin");
const BELLAMY_T1: &[u8] = include_bytes!("../assets/upscale_cnn/bellamy_t1.bin");
const BELLAMY_HIGH: &[u8] = include_bytes!("../assets/upscale_cnn/bellamy_high.bin");

const CRT_WALL_T0: &[u8] = include_bytes!("../assets/upscale_cnn/crt-wall_t0.bin");
const CRT_WALL_T1: &[u8] = include_bytes!("../assets/upscale_cnn/crt-wall_t1.bin");

const EMOJI_TUNNEL_T0: &[u8] = include_bytes!("../assets/upscale_cnn/emoji-tunnel_t0.bin");
const EMOJI_TUNNEL_T1: &[u8] = include_bytes!("../assets/upscale_cnn/emoji-tunnel_t1.bin");
const EMOJI_TUNNEL_HIGH: &[u8] = include_bytes!("../assets/upscale_cnn/emoji-tunnel_high.bin");

const GROWTH_T0: &[u8] = include_bytes!("../assets/upscale_cnn/growth_t0.bin");
const GROWTH_T1: &[u8] = include_bytes!("../assets/upscale_cnn/growth_t1.bin");
const GROWTH_HIGH: &[u8] = include_bytes!("../assets/upscale_cnn/growth_high.bin");

const NEON_STREET_T0: &[u8] = include_bytes!("../assets/upscale_cnn/neon-street_t0.bin");
const NEON_STREET_T1: &[u8] = include_bytes!("../assets/upscale_cnn/neon-street_t1.bin");

const TORII_SEA_T0: &[u8] = include_bytes!("../assets/upscale_cnn/torii-sea_t0.bin");
const TORII_SEA_T1: &[u8] = include_bytes!("../assets/upscale_cnn/torii-sea_t1.bin");
const TORII_SEA_HIGH: &[u8] = include_bytes!("../assets/upscale_cnn/torii-sea_high.bin");

/// Decoded `SceneCnn` weights packed directly for `glUniform4fv` upload.
///
/// Layout matches `scene_cnn_conv0.frag` and `scene_cnn_conv1.frag`:
/// - `conv0_weights`: 27 `vec4` entries (`108` floats), indexed by `(ky * 3 + kx) * 3 + in_ch`,
///   each `vec4` containing `[out0, out1, out2, out3]`.
/// - `conv0_bias`: 4 floats (`uB0`).
/// - `conv1_weights`: 72 `vec4` entries (`288` floats), indexed by `(ky * 3 + kx) * 8 + in_ch`,
///   each `vec4` containing `[out0, out1, out2, out3]`.
/// - `conv1_bias`: 4 floats (`uB1`).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneCnnWeights {
    pub conv0_weights: [f32; 108],
    pub conv0_bias: [f32; 4],
    pub conv1_weights: [f32; 288],
    pub conv1_bias: [f32; 4],
}

/// Convert an IEEE-754 binary16 bit pattern to `f32`.
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1F);
    let frac = u32::from(bits & 0x03FF);

    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            // Subnormal half-precision float: normalize mantissa.
            let mut m = frac;
            let mut e: i32 = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 0x1F {
        // Inf or NaN.
        let nan_payload = if frac != 0 {
            (frac << 13) | 0x0040_0000
        } else {
            0
        };
        sign | 0x7F80_0000 | nan_payload
    } else {
        // Normal half-precision float.
        sign | ((exp + (127 - 15)) << 23) | (frac << 13)
    };

    f32::from_bits(f32_bits)
}

/// Decode and validate an 824-byte `RCNN` v1 FP16 weight blob into GPU-ready
/// uniform arrays.
pub fn decode_rcnn_weights(bytes: &[u8]) -> Result<SceneCnnWeights, String> {
    if bytes.len() != RCNN_FILE_BYTES {
        return Err(format!(
            "Invalid RCNN weight size: expected {RCNN_FILE_BYTES} bytes, got {}",
            bytes.len()
        ));
    }
    if &bytes[0..4] != RCNN_MAGIC {
        return Err(format!("Invalid RCNN magic: {:?}", &bytes[0..4]));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    let conv0_count = u16::from_le_bytes([bytes[8], bytes[9]]);
    let conv1_count = u16::from_le_bytes([bytes[10], bytes[11]]);
    let reserved = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);

    if version != RCNN_VERSION {
        return Err(format!("Unsupported RCNN version: {version}"));
    }
    if (flags & RCNN_FLAG_FP16) == 0 {
        return Err(format!("Expected FP16 flag in RCNN header, got {flags:#x}"));
    }
    if conv0_count != RCNN_CONV0_COUNT || conv1_count != RCNN_CONV1_COUNT || reserved != 0 {
        return Err(format!(
            "Unexpected RCNN header counts: conv0={conv0_count}, conv1={conv1_count}, reserved={reserved}"
        ));
    }

    let mut raw = [0.0f32; RCNN_TOTAL_PARAMS];
    for (i, slot) in raw.iter_mut().enumerate() {
        let off = RCNN_HEADER_BYTES + i * 2;
        let bits = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        let val = f16_to_f32(bits);
        if !val.is_finite() {
            return Err(format!("Non-finite FP16 weight at index {i}: {val}"));
        }
        *slot = val;
    }

    // PyTorch Conv2d layout: [out, in, ky, kx] in row-major order.
    // Pack into GLSL uniform vec4 layout: [(ky * 3 + kx) * in_ch + c][out].
    let mut conv0_weights = [0.0f32; 108];
    for out_c in 0..4usize {
        for in_c in 0..3usize {
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let src_idx = ((out_c * 3 + in_c) * 3 + ky) * 3 + kx;
                    let tap = ky * 3 + kx;
                    let dst_idx = (tap * 3 + in_c) * 4 + out_c;
                    conv0_weights[dst_idx] = raw[src_idx];
                }
            }
        }
    }

    let mut conv0_bias = [0.0f32; 4];
    conv0_bias.copy_from_slice(&raw[108..112]);

    let conv1_base = RCNN_CONV0_COUNT as usize;
    let mut conv1_weights = [0.0f32; 288];
    for out_c in 0..4usize {
        for in_c in 0..8usize {
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let src_idx = conv1_base + ((out_c * 8 + in_c) * 3 + ky) * 3 + kx;
                    let tap = ky * 3 + kx;
                    let dst_idx = (tap * 8 + in_c) * 4 + out_c;
                    conv1_weights[dst_idx] = raw[src_idx];
                }
            }
        }
    }

    let mut conv1_bias = [0.0f32; 4];
    conv1_bias.copy_from_slice(&raw[conv1_base + 288..conv1_base + 292]);

    Ok(SceneCnnWeights {
        conv0_weights,
        conv0_bias,
        conv1_weights,
        conv1_bias,
    })
}

/// Return the raw embedded `RCNN` weight blob for `(scene_slug, tier)`, if one
/// exists.
pub fn embedded_scene_cnn_bytes(scene_slug: &str, tier: DeviceTier) -> Option<&'static [u8]> {
    match (scene_slug, tier) {
        ("armillary", DeviceTier::T0) => Some(ARMILLARY_T0),
        ("armillary", DeviceTier::T1) => Some(ARMILLARY_T1),
        ("armillary", DeviceTier::T2 | DeviceTier::T3) => Some(ARMILLARY_HIGH),

        ("bellamy", DeviceTier::T0) => Some(BELLAMY_T0),
        ("bellamy", DeviceTier::T1) => Some(BELLAMY_T1),
        ("bellamy", DeviceTier::T2 | DeviceTier::T3) => Some(BELLAMY_HIGH),

        ("crt-wall", DeviceTier::T0) => Some(CRT_WALL_T0),
        ("crt-wall", DeviceTier::T1) => Some(CRT_WALL_T1),
        ("crt-wall", DeviceTier::T2 | DeviceTier::T3) => None,

        ("emoji-tunnel", DeviceTier::T0) => Some(EMOJI_TUNNEL_T0),
        ("emoji-tunnel", DeviceTier::T1) => Some(EMOJI_TUNNEL_T1),
        ("emoji-tunnel", DeviceTier::T2 | DeviceTier::T3) => Some(EMOJI_TUNNEL_HIGH),

        ("growth", DeviceTier::T0) => Some(GROWTH_T0),
        ("growth", DeviceTier::T1) => Some(GROWTH_T1),
        ("growth", DeviceTier::T2 | DeviceTier::T3) => Some(GROWTH_HIGH),

        ("neon-street", DeviceTier::T0) => Some(NEON_STREET_T0),
        ("neon-street", DeviceTier::T1) => Some(NEON_STREET_T1),
        ("neon-street", DeviceTier::T2 | DeviceTier::T3) => None,

        ("torii-sea", DeviceTier::T0) => Some(TORII_SEA_T0),
        ("torii-sea", DeviceTier::T1) => Some(TORII_SEA_T1),
        ("torii-sea", DeviceTier::T2 | DeviceTier::T3) => Some(TORII_SEA_HIGH),

        _ => None,
    }
}

/// Load and decode the embedded `SceneCnn` weights for `(scene_slug, tier)`.
///
/// Returns `None` for pixel-art scenes (`paperclip`, `meadow`), unknown scenes,
/// and pruned non-winning `(crt-wall, T2/T3)` and `(neon-street, T2/T3)`.
pub fn load_scene_cnn_weights(scene_slug: &str, tier: DeviceTier) -> Option<SceneCnnWeights> {
    let bytes = embedded_scene_cnn_bytes(scene_slug, tier)?;
    decode_rcnn_weights(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_decoder_handles_special_and_normal_values() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x8000).to_bits(), (-0.0f32).to_bits());
        assert_eq!(f16_to_f32(0x3C00), 1.0);
        assert_eq!(f16_to_f32(0xBC00), -1.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0x4000), 2.0);
        // Smallest positive subnormal: 2^-24
        assert!((f16_to_f32(0x0001) - 2.0f32.powi(-24)).abs() < 1e-12);
        // Largest subnormal: (1023/1024) * 2^-14
        let expected_max_sub = (1023.0 / 1024.0) * 2.0f32.powi(-14);
        assert!((f16_to_f32(0x03FF) - expected_max_sub).abs() < 1e-12);
        assert!(f16_to_f32(0x7C00).is_infinite() && f16_to_f32(0x7C00).is_sign_positive());
        assert!(f16_to_f32(0xFC00).is_infinite() && f16_to_f32(0xFC00).is_sign_negative());
        assert!(f16_to_f32(0x7E00).is_nan());
    }

    #[test]
    fn all_19_embedded_blobs_decode_cleanly_with_finite_weights() {
        let cases: &[(&str, DeviceTier, bool)] = &[
            ("armillary", DeviceTier::T0, true),
            ("armillary", DeviceTier::T1, true),
            ("armillary", DeviceTier::T2, true),
            ("armillary", DeviceTier::T3, true),
            ("bellamy", DeviceTier::T0, true),
            ("bellamy", DeviceTier::T1, true),
            ("bellamy", DeviceTier::T2, true),
            ("bellamy", DeviceTier::T3, true),
            ("crt-wall", DeviceTier::T0, true),
            ("crt-wall", DeviceTier::T1, true),
            ("crt-wall", DeviceTier::T2, false),
            ("crt-wall", DeviceTier::T3, false),
            ("emoji-tunnel", DeviceTier::T0, true),
            ("emoji-tunnel", DeviceTier::T1, true),
            ("emoji-tunnel", DeviceTier::T2, true),
            ("emoji-tunnel", DeviceTier::T3, true),
            ("growth", DeviceTier::T0, true),
            ("growth", DeviceTier::T1, true),
            ("growth", DeviceTier::T2, true),
            ("growth", DeviceTier::T3, true),
            ("neon-street", DeviceTier::T0, true),
            ("neon-street", DeviceTier::T1, true),
            ("neon-street", DeviceTier::T2, false),
            ("neon-street", DeviceTier::T3, false),
            ("torii-sea", DeviceTier::T0, true),
            ("torii-sea", DeviceTier::T1, true),
            ("torii-sea", DeviceTier::T2, true),
            ("torii-sea", DeviceTier::T3, true),
            ("paperclip", DeviceTier::T0, false),
            ("paperclip", DeviceTier::T1, false),
            ("meadow", DeviceTier::T0, false),
            ("meadow", DeviceTier::T1, false),
        ];

        let mut unique_blobs = 0usize;
        for &(scene, tier, expected) in cases {
            let raw = embedded_scene_cnn_bytes(scene, tier);
            assert_eq!(
                raw.is_some(),
                expected,
                "Unexpected weight availability for ({scene}, {tier:?})"
            );
            if let Some(bytes) = raw {
                assert_eq!(bytes.len(), RCNN_FILE_BYTES);
                if tier != DeviceTier::T3 {
                    unique_blobs += 1;
                }
                let decoded = decode_rcnn_weights(bytes)
                    .unwrap_or_else(|e| panic!("Decode failed for ({scene}, {tier:?}): {e}"));
                assert_eq!(decoded.conv0_weights.len(), 108);
                assert_eq!(decoded.conv0_bias.len(), 4);
                assert_eq!(decoded.conv1_weights.len(), 288);
                assert_eq!(decoded.conv1_bias.len(), 4);
                assert!(decoded.conv0_weights.iter().all(|v| v.is_finite()));
                assert!(decoded.conv0_bias.iter().all(|v| v.is_finite()));
                assert!(decoded.conv1_weights.iter().all(|v| v.is_finite()));
                assert!(decoded.conv1_bias.iter().all(|v| v.is_finite()));
                assert!(
                    decoded.conv0_weights.iter().any(|&v| v != 0.0),
                    "conv0 weights unexpectedly all zero for ({scene}, {tier:?})"
                );
                assert!(
                    decoded.conv1_weights.iter().any(|&v| v != 0.0),
                    "conv1 weights unexpectedly all zero for ({scene}, {tier:?})"
                );
                assert!(load_scene_cnn_weights(scene, tier).is_some());
            } else {
                assert!(load_scene_cnn_weights(scene, tier).is_none());
            }
        }
        assert_eq!(unique_blobs, 19);
    }

    #[test]
    fn decode_rejects_corrupt_header_and_size() {
        assert!(decode_rcnn_weights(&[0u8; 10]).is_err());
        let mut bad = ARMILLARY_T0.to_vec();
        bad[0] = b'X';
        assert!(decode_rcnn_weights(&bad).is_err());
        let mut bad_ver = ARMILLARY_T0.to_vec();
        bad_ver[4] = 2;
        assert!(decode_rcnn_weights(&bad_ver).is_err());
    }
}
