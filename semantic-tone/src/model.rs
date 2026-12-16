//! Pure-Rust `f32` loader and inference engine for `RNST0001` Semantic Tone student artifacts.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::sha256::sha256_hex;
use crate::simd_kernels::{SimdKernels, global_kernels};

pub const ARTIFACT_MAGIC: &[u8; 8] = b"RNST0001";
pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_TENSORS: usize = 256;
pub const LAYER_NORM_EPS: f32 = 1e-5;
pub const EMBEDDING_NORM_EPS: f32 = 1e-8;

const DEFAULT_MODEL_BYTES: &[u8] = include_bytes!("../weights/semantic_tone_285d_fp16.bin");
const DEFAULT_MODEL_SHA256: &str =
    "fc1346aee9cd736ca2c15635873b49617c2cec250cf28e21a1cfdf6c04db10b2";
static DEFAULT_MODEL: OnceLock<Result<SemanticToneStudentModel, ModelError>> = OnceLock::new();

fn load_embedded_model(
    bytes: &[u8],
    expected_sha256: &str,
) -> Result<SemanticToneStudentModel, ModelError> {
    if is_git_lfs_pointer(bytes) {
        return Err(ModelError::InvalidHeader(
            "Embedded semantic_tone_285d_fp16.bin is an unmaterialized Git LFS pointer".to_owned(),
        ));
    }
    SemanticToneStudentModel::load_from_bytes(bytes, Some(expected_sha256))
}

/// Return the process-wide embedded default `SemanticToneStudentModel` (285-D FP16 artifact).
///
/// Returns an error without panicking if the embedded weights file is an unmaterialized Git LFS
/// pointer (for example in CI checkouts with `lfs: false`) or fails integrity validation.
pub fn default_model() -> Result<&'static SemanticToneStudentModel, &'static ModelError> {
    DEFAULT_MODEL
        .get_or_init(|| load_embedded_model(DEFAULT_MODEL_BYTES, DEFAULT_MODEL_SHA256))
        .as_ref()
}

/// Returns `true` when the embedded default `SemanticToneStudentModel` is materialized and valid.
pub fn is_default_model_available() -> bool {
    default_model().is_ok()
}

#[derive(Debug, Clone)]
pub enum ModelError {
    Io(String),
    InvalidHeader(String),
    ChecksumMismatch { expected: String, actual: String },
    MissingTensor(String),
    ShapeMismatch(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::InvalidHeader(msg) => write!(f, "Invalid RNST0001 header: {msg}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "SHA-256 mismatch: expected {expected}, got {actual}")
            }
            Self::MissingTensor(name) => write!(f, "Missing required tensor: {name}"),
            Self::ShapeMismatch(msg) => write!(f, "Tensor shape mismatch: {msg}"),
        }
    }
}

impl std::error::Error for ModelError {}

#[derive(Debug, Clone)]
struct Tensor {
    shape: Vec<usize>,
    data: Vec<f32>,
}

/// Multi-task prediction output from `SemanticToneStudentModel`.
#[derive(Debug, Clone)]
pub struct StudentPrediction {
    /// 6 bounded continuous Tone axes in `[0, 1]`.
    pub tones: Vec<f32>,
    /// 13 raw Semantic Tone channel logits.
    pub channel_logits: Vec<f32>,
    /// 13 temperature-calibrated Semantic Tone channel probabilities in `(0, 1)`.
    pub channel_probs: Vec<f32>,
    /// 59 MTG mood/theme tag logits.
    pub mtg_tag_logits: Vec<f32>,
    /// 64 genre tag logits.
    pub genre_logits: Vec<f32>,
    /// 32 instrument tag logits.
    pub instrument_logits: Vec<f32>,
    /// Concatenated 155 tag logits (`mtg + genre + instrument`).
    pub all_tag_logits: Vec<f32>,
    /// L2-normalized semantic embedding (`D=64` or `128`).
    pub embedding: Vec<f32>,
}

/// Pure-Rust Semantic Tone `SemanticToneStudentMLP` inference model.
#[derive(Debug, Clone)]
pub struct SemanticToneStudentModel {
    pub input_dim: usize,
    pub hidden_dim_1: usize,
    pub hidden_dim_2: usize,
    pub embedding_dim: usize,
    pub sha256: String,
    input_mean: Vec<f32>,
    input_std: Vec<f32>,
    fc1_w: Vec<f32>,
    fc1_b: Vec<f32>,
    ln1_w: Vec<f32>,
    ln1_b: Vec<f32>,
    fc2_w: Vec<f32>,
    fc2_b: Vec<f32>,
    ln2_w: Vec<f32>,
    ln2_b: Vec<f32>,
    tone_w: Vec<f32>,
    tone_b: Vec<f32>,
    channel_w: Vec<f32>,
    channel_b: Vec<f32>,
    channel_temps: Vec<f32>,
    mtg_w: Vec<f32>,
    mtg_b: Vec<f32>,
    genre_w: Vec<f32>,
    genre_b: Vec<f32>,
    inst_w: Vec<f32>,
    inst_b: Vec<f32>,
    emb_w: Vec<f32>,
    emb_b: Vec<f32>,
}

/// Reusable scratch buffers for `SemanticToneStudentModel` inference across tracks.
#[derive(Debug, Default, Clone)]
pub struct StudentInferenceScratch {
    z: Vec<f32>,
    sanitize: Vec<f32>,
    h1: Vec<f32>,
    h2: Vec<f32>,
}

impl StudentInferenceScratch {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SemanticToneStudentModel {
    /// Load a `RNST0001` `.bin` file, verifying SHA-256 against its sibling `.meta.json` if present.
    ///
    /// When `verify_checksum` is `true` and a sibling `.meta.json` exists, a missing or invalid
    /// 64-hex `sha256` field is rejected with `ModelError::InvalidHeader`.
    pub fn load_from_file<P: AsRef<Path>>(
        bin_path: P,
        verify_checksum: bool,
    ) -> Result<Self, ModelError> {
        let path = bin_path.as_ref();
        let bytes = fs::read(path).map_err(|e| ModelError::Io(e.to_string()))?;

        let expected_sha = if verify_checksum {
            let meta_path = meta_path_for(path);
            if meta_path.exists() {
                let meta_text =
                    fs::read_to_string(&meta_path).map_err(|e| ModelError::Io(e.to_string()))?;
                let sha = extract_json_string_field(&meta_text, "sha256").ok_or_else(|| {
                    ModelError::InvalidHeader(
                        "Sidecar .meta.json exists but is missing a string 'sha256' field"
                            .to_owned(),
                    )
                })?;
                if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(ModelError::InvalidHeader(format!(
                        "Sidecar .meta.json contains invalid sha256 digest: '{sha}'"
                    )));
                }
                Some(sha.to_ascii_lowercase())
            } else {
                None
            }
        } else {
            None
        };

        Self::load_from_bytes(&bytes, expected_sha.as_deref())
    }

    /// Parse a `RNST0001` binary buffer in memory with optional SHA-256 verification.
    pub fn load_from_bytes(
        bytes: &[u8],
        expected_sha256: Option<&str>,
    ) -> Result<Self, ModelError> {
        let actual_sha = sha256_hex(bytes);
        if let Some(expected) = expected_sha256
            && actual_sha != expected
        {
            return Err(ModelError::ChecksumMismatch {
                expected: expected.to_owned(),
                actual: actual_sha,
            });
        }

        if bytes.len() < 20 || &bytes[..8] != ARTIFACT_MAGIC {
            return Err(ModelError::InvalidHeader(
                "Missing or invalid RNST0001 magic".to_owned(),
            ));
        }

        let schema_ver = read_u32_le(bytes, 8)?;
        if schema_ver != SCHEMA_VERSION {
            return Err(ModelError::InvalidHeader(format!(
                "Unsupported schema_version={schema_ver}, expected {SCHEMA_VERSION}"
            )));
        }
        let num_tensors = read_u32_le(bytes, 12)? as usize;
        if num_tensors > MAX_TENSORS {
            return Err(ModelError::InvalidHeader(format!(
                "Tensor count {num_tensors} exceeds maximum allowed ({MAX_TENSORS})"
            )));
        }
        let dtype_code = read_u32_le(bytes, 16)?;
        if dtype_code != 0 && dtype_code != 1 {
            return Err(ModelError::InvalidHeader(format!(
                "Unsupported dtype_code={dtype_code}"
            )));
        }

        let mut cursor = 20usize;
        let mut tensors: HashMap<String, Tensor> = HashMap::new();

        for _ in 0..num_tensors {
            let name_len = read_u16_le(bytes, cursor)? as usize;
            cursor += 2;
            if cursor
                .checked_add(name_len)
                .is_none_or(|end| end > bytes.len())
            {
                return Err(ModelError::InvalidHeader(
                    "Truncated tensor name".to_owned(),
                ));
            }
            let name = std::str::from_utf8(&bytes[cursor..cursor + name_len])
                .map_err(|_| ModelError::InvalidHeader("Non-UTF8 tensor name".to_owned()))?
                .to_owned();
            cursor += name_len;

            if cursor >= bytes.len() {
                return Err(ModelError::InvalidHeader(
                    "Truncated tensor ndim".to_owned(),
                ));
            }
            let ndim = bytes[cursor] as usize;
            cursor += 1;
            if ndim > 8 {
                return Err(ModelError::ShapeMismatch(format!(
                    "Tensor {name} ndim={ndim} exceeds limit"
                )));
            }

            let mut shape = Vec::with_capacity(ndim);
            let mut numel: usize = 1;
            for _ in 0..ndim {
                let d = read_u32_le(bytes, cursor)? as usize;
                cursor += 4;
                shape.push(d);
                numel = numel.checked_mul(d).ok_or_else(|| {
                    ModelError::ShapeMismatch(format!("Tensor {name} shape product overflow"))
                })?;
            }

            let offset = usize::try_from(read_u64_le(bytes, cursor)?)
                .map_err(|_| ModelError::InvalidHeader(format!("Tensor {name} offset overflow")))?;
            let byte_len = usize::try_from(read_u64_le(bytes, cursor + 8)?).map_err(|_| {
                ModelError::InvalidHeader(format!("Tensor {name} byte_len overflow"))
            })?;
            cursor += 16;

            if offset
                .checked_add(byte_len)
                .is_none_or(|end| end > bytes.len())
            {
                return Err(ModelError::InvalidHeader(format!(
                    "Tensor {name} payload out of bounds"
                )));
            }
            let payload = &bytes[offset..offset + byte_len];
            let data = decode_payload(payload, dtype_code, numel)?;
            if !data.iter().all(|v| v.is_finite()) {
                return Err(ModelError::InvalidHeader(format!(
                    "Tensor {name} contains non-finite values"
                )));
            }
            tensors.insert(name, Tensor { shape, data });
        }

        let take = |map: &mut HashMap<String, Tensor>, name: &str| -> Result<Tensor, ModelError> {
            map.remove(name)
                .ok_or_else(|| ModelError::MissingTensor(name.to_owned()))
        };

        let input_mean = take(&mut tensors, "input_mean")?;
        let input_std = take(&mut tensors, "input_std")?;
        let fc1_w = take(&mut tensors, "fc1.weight")?;
        let fc1_b = take(&mut tensors, "fc1.bias")?;
        let ln1_w = take(&mut tensors, "ln1.weight")?;
        let ln1_b = take(&mut tensors, "ln1.bias")?;
        let fc2_w = take(&mut tensors, "fc2.weight")?;
        let fc2_b = take(&mut tensors, "fc2.bias")?;
        let ln2_w = take(&mut tensors, "ln2.weight")?;
        let ln2_b = take(&mut tensors, "ln2.bias")?;
        let tone_w = take(&mut tensors, "tone_head.weight")?;
        let tone_b = take(&mut tensors, "tone_head.bias")?;
        let channel_w = take(&mut tensors, "channel_head.weight")?;
        let channel_b = take(&mut tensors, "channel_head.bias")?;
        let channel_temps = take(&mut tensors, "channel_temperatures")?;
        let mtg_w = take(&mut tensors, "mtg_tag_head.weight")?;
        let mtg_b = take(&mut tensors, "mtg_tag_head.bias")?;
        let genre_w = take(&mut tensors, "genre_head.weight")?;
        let genre_b = take(&mut tensors, "genre_head.bias")?;
        let inst_w = take(&mut tensors, "instrument_head.weight")?;
        let inst_b = take(&mut tensors, "instrument_head.bias")?;
        let emb_w = take(&mut tensors, "embedding_head.weight")?;
        let emb_b = take(&mut tensors, "embedding_head.bias")?;

        let input_dim = input_mean.data.len();
        let hidden_dim_1 = fc1_b.data.len();
        let hidden_dim_2 = fc2_b.data.len();
        let embedding_dim = emb_b.data.len();

        if input_dim == 0 || hidden_dim_1 == 0 || hidden_dim_2 == 0 || embedding_dim == 0 {
            return Err(ModelError::ShapeMismatch(
                "Model dimensions must all be non-zero".to_owned(),
            ));
        }
        if input_std.data.len() != input_dim {
            return Err(ModelError::ShapeMismatch(format!(
                "input_std len {} != input_dim {input_dim}",
                input_std.data.len()
            )));
        }
        if fc1_w.shape != [hidden_dim_1, input_dim] || fc2_w.shape != [hidden_dim_2, hidden_dim_1] {
            return Err(ModelError::ShapeMismatch(
                "Trunk fc1/fc2 weight shapes do not match biases/input_dim".to_owned(),
            ));
        }
        if ln1_w.data.len() != hidden_dim_1
            || ln1_b.data.len() != hidden_dim_1
            || ln2_w.data.len() != hidden_dim_2
            || ln2_b.data.len() != hidden_dim_2
        {
            return Err(ModelError::ShapeMismatch(
                "LayerNorm weight/bias lengths do not match hidden dimensions".to_owned(),
            ));
        }
        let check_head = |name: &str, w: &Tensor, b: &Tensor| -> Result<(), ModelError> {
            if b.data.is_empty() || w.shape != [b.data.len(), hidden_dim_2] {
                return Err(ModelError::ShapeMismatch(format!(
                    "Head '{name}' shape {:?} does not match [{}, {hidden_dim_2}]",
                    w.shape,
                    b.data.len()
                )));
            }
            Ok(())
        };
        check_head("tone_head", &tone_w, &tone_b)?;
        check_head("channel_head", &channel_w, &channel_b)?;
        check_head("mtg_tag_head", &mtg_w, &mtg_b)?;
        check_head("genre_head", &genre_w, &genre_b)?;
        check_head("instrument_head", &inst_w, &inst_b)?;
        check_head("embedding_head", &emb_w, &emb_b)?;
        if channel_temps.data.len() != channel_b.data.len()
            || !channel_temps.data.iter().all(|&t| t.is_finite() && t > 0.0)
        {
            return Err(ModelError::ShapeMismatch(
                "channel_temperatures must be positive and match channel_head.bias length"
                    .to_owned(),
            ));
        }

        Ok(Self {
            input_dim,
            hidden_dim_1,
            hidden_dim_2,
            embedding_dim,
            sha256: actual_sha,
            input_mean: input_mean.data,
            input_std: input_std.data,
            fc1_w: fc1_w.data,
            fc1_b: fc1_b.data,
            ln1_w: ln1_w.data,
            ln1_b: ln1_b.data,
            fc2_w: fc2_w.data,
            fc2_b: fc2_b.data,
            ln2_w: ln2_w.data,
            ln2_b: ln2_b.data,
            tone_w: tone_w.data,
            tone_b: tone_b.data,
            channel_w: channel_w.data,
            channel_b: channel_b.data,
            channel_temps: channel_temps.data,
            mtg_w: mtg_w.data,
            mtg_b: mtg_b.data,
            genre_w: genre_w.data,
            genre_b: genre_b.data,
            inst_w: inst_w.data,
            inst_b: inst_b.data,
            emb_w: emb_w.data,
            emb_b: emb_b.data,
        })
    }

    /// Training-set feature means used for z-score standardization and missing-feature imputation.
    pub fn input_mean(&self) -> &[f32] {
        &self.input_mean
    }

    /// Run deterministic `f32` forward pass on a single track vector using `fearless_simd`.
    pub fn predict(&self, features: &[f32]) -> Result<StudentPrediction, ModelError> {
        self.predict_with_kernels(features, global_kernels())
    }

    /// Run deterministic `f32` inference directly from the 61-D Rune `media_analysis` acoustic
    /// vector without re-decoding audio. Unobserved chart dimensions `[61..input_dim]` are
    /// imputed with `input_mean` so they z-score to `0.0`.
    pub fn predict_from_rune_61(
        &self,
        rune_61: &[f32; 61],
    ) -> Result<StudentPrediction, ModelError> {
        if self.input_dim < rune_61.len() {
            return Err(ModelError::ShapeMismatch(format!(
                "Model input_dim {} is smaller than 61-D Rune acoustic vector",
                self.input_dim
            )));
        }
        let mut features = self.input_mean.clone();
        for (dst, &val) in features[..rune_61.len()].iter_mut().zip(rune_61.iter()) {
            if val.is_finite() {
                *dst = val;
            }
        }
        self.predict(&features)
    }

    /// Same as `predict`, using an explicit `SimdKernels` backend (e.g. `SimdKernels::scalar()`).
    pub fn predict_with_kernels(
        &self,
        features: &[f32],
        kernels: &SimdKernels,
    ) -> Result<StudentPrediction, ModelError> {
        let mut scratch = StudentInferenceScratch::default();
        self.predict_with_kernels_with_scratch(features, kernels, &mut scratch)
    }

    /// Same as `predict_with_kernels`, reusing caller-provided intermediate layer buffers.
    pub fn predict_with_kernels_with_scratch(
        &self,
        features: &[f32],
        kernels: &SimdKernels,
        scratch: &mut StudentInferenceScratch,
    ) -> Result<StudentPrediction, ModelError> {
        if features.len() != self.input_dim {
            return Err(ModelError::ShapeMismatch(format!(
                "Expected {} features, got {}",
                self.input_dim,
                features.len()
            )));
        }

        kernels.zscore_f32_into(
            features,
            &self.input_mean,
            &self.input_std,
            1e-12,
            &mut scratch.z,
            &mut scratch.sanitize,
        );

        kernels.matvec_f32_into(
            &scratch.z,
            &self.fc1_w,
            &self.fc1_b,
            self.hidden_dim_1,
            self.input_dim,
            &mut scratch.h1,
        );
        layer_norm_in_place(&mut scratch.h1, &self.ln1_w, &self.ln1_b, LAYER_NORM_EPS);
        silu_in_place(&mut scratch.h1);

        kernels.matvec_f32_into(
            &scratch.h1,
            &self.fc2_w,
            &self.fc2_b,
            self.hidden_dim_2,
            self.hidden_dim_1,
            &mut scratch.h2,
        );
        layer_norm_in_place(&mut scratch.h2, &self.ln2_w, &self.ln2_b, LAYER_NORM_EPS);
        silu_in_place(&mut scratch.h2);

        let mut tones = kernels.matvec_f32(
            &scratch.h2,
            &self.tone_w,
            &self.tone_b,
            self.tone_b.len(),
            self.hidden_dim_2,
        );
        for v in &mut tones {
            *v = sigmoid(*v);
        }

        let channel_logits = kernels.matvec_f32(
            &scratch.h2,
            &self.channel_w,
            &self.channel_b,
            self.channel_b.len(),
            self.hidden_dim_2,
        );
        let channel_probs: Vec<f32> = channel_logits
            .iter()
            .zip(&self.channel_temps)
            .map(|(&l, &t)| sigmoid(l / t))
            .collect();

        let mtg_tag_logits = kernels.matvec_f32(
            &scratch.h2,
            &self.mtg_w,
            &self.mtg_b,
            self.mtg_b.len(),
            self.hidden_dim_2,
        );
        let genre_logits = kernels.matvec_f32(
            &scratch.h2,
            &self.genre_w,
            &self.genre_b,
            self.genre_b.len(),
            self.hidden_dim_2,
        );
        let instrument_logits = kernels.matvec_f32(
            &scratch.h2,
            &self.inst_w,
            &self.inst_b,
            self.inst_b.len(),
            self.hidden_dim_2,
        );

        let mut all_tag_logits =
            Vec::with_capacity(mtg_tag_logits.len() + genre_logits.len() + instrument_logits.len());
        all_tag_logits.extend_from_slice(&mtg_tag_logits);
        all_tag_logits.extend_from_slice(&genre_logits);
        all_tag_logits.extend_from_slice(&instrument_logits);

        let mut embedding = kernels.matvec_f32(
            &scratch.h2,
            &self.emb_w,
            &self.emb_b,
            self.embedding_dim,
            self.hidden_dim_2,
        );
        kernels.l2_normalize_f32(&mut embedding, EMBEDDING_NORM_EPS);

        let pred = StudentPrediction {
            tones,
            channel_logits,
            channel_probs,
            mtg_tag_logits,
            genre_logits,
            instrument_logits,
            all_tag_logits,
            embedding,
        };
        let all_finite = pred.tones.iter().all(|v| v.is_finite())
            && pred.channel_logits.iter().all(|v| v.is_finite())
            && pred.channel_probs.iter().all(|v| v.is_finite())
            && pred.all_tag_logits.iter().all(|v| v.is_finite())
            && pred.embedding.iter().all(|v| v.is_finite());
        if !all_finite {
            return Err(ModelError::InvalidHeader(
                "Model prediction produced non-finite values".to_owned(),
            ));
        }
        Ok(pred)
    }
}

fn layer_norm_in_place(x: &mut [f32], weight: &[f32], bias: &[f32], eps: f32) {
    let n = x.len() as f32;
    let mean = x.iter().copied().sum::<f32>() / n;
    let var = x
        .iter()
        .map(|&v| {
            let d = v - mean;
            d * d
        })
        .sum::<f32>()
        / n;
    let inv_std = 1.0f32 / (var + eps).sqrt();
    for i in 0..x.len() {
        x[i] = (x[i] - mean) * inv_std * weight[i] + bias[i];
    }
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    let xc = x.clamp(-60.0, 60.0);
    1.0f32 / (1.0f32 + (-xc).exp())
}

fn silu_in_place(x: &mut [f32]) {
    for v in x.iter_mut() {
        *v *= sigmoid(*v);
    }
}

fn decode_payload(payload: &[u8], dtype_code: u32, numel: usize) -> Result<Vec<f32>, ModelError> {
    match dtype_code {
        0 => {
            let expected = numel
                .checked_mul(4)
                .ok_or_else(|| ModelError::ShapeMismatch("f32 byte count overflow".to_owned()))?;
            if payload.len() != expected {
                return Err(ModelError::ShapeMismatch(format!(
                    "f32 payload len {} != {expected}",
                    payload.len(),
                )));
            }
            let mut out = Vec::with_capacity(numel);
            for &chunk in payload.as_chunks::<4>().0 {
                out.push(f32::from_le_bytes(chunk));
            }
            Ok(out)
        }
        1 => {
            let expected = numel
                .checked_mul(2)
                .ok_or_else(|| ModelError::ShapeMismatch("f16 byte count overflow".to_owned()))?;
            if payload.len() != expected {
                return Err(ModelError::ShapeMismatch(format!(
                    "f16 payload len {} != {expected}",
                    payload.len(),
                )));
            }
            let mut out = Vec::with_capacity(numel);
            for &chunk in payload.as_chunks::<2>().0 {
                let bits = u16::from_le_bytes(chunk);
                out.push(f16_to_f32(bits));
            }
            Ok(out)
        }
        _ => Err(ModelError::InvalidHeader(format!(
            "Unsupported dtype_code={dtype_code}"
        ))),
    }
}

/// IEEE 754 binary16 -> binary32 conversion (zero dependencies).
pub(crate) fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1f) as u32;
    let frac = (h & 0x03ff) as u32;
    let bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut f = frac;
            let mut e: i32 = -14;
            while (f & 0x0400) == 0 {
                f <<= 1;
                e -= 1;
            }
            f &= 0x03ff;
            sign | (((e + 127) as u32) << 23) | (f << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(bits)
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, ModelError> {
    if off + 2 > bytes.len() {
        return Err(ModelError::InvalidHeader(
            "Unexpected EOF reading u16".to_owned(),
        ));
    }
    Ok(u16::from_le_bytes([bytes[off], bytes[off + 1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, ModelError> {
    if off + 4 > bytes.len() {
        return Err(ModelError::InvalidHeader(
            "Unexpected EOF reading u32".to_owned(),
        ));
    }
    Ok(u32::from_le_bytes([
        bytes[off],
        bytes[off + 1],
        bytes[off + 2],
        bytes[off + 3],
    ]))
}

fn read_u64_le(bytes: &[u8], off: usize) -> Result<u64, ModelError> {
    if off + 8 > bytes.len() {
        return Err(ModelError::InvalidHeader(
            "Unexpected EOF reading u64".to_owned(),
        ));
    }
    Ok(u64::from_le_bytes([
        bytes[off],
        bytes[off + 1],
        bytes[off + 2],
        bytes[off + 3],
        bytes[off + 4],
        bytes[off + 5],
        bytes[off + 6],
        bytes[off + 7],
    ]))
}

fn meta_path_for(bin_path: &Path) -> PathBuf {
    if bin_path.extension().and_then(|s| s.to_str()) == Some("bin") {
        bin_path.with_extension("meta.json")
    } else {
        PathBuf::from(format!("{}.meta.json", bin_path.display()))
    }
}

/// Returns `true` when `bytes` is a Git LFS pointer text file rather than a materialized binary.
pub fn is_git_lfs_pointer(bytes: &[u8]) -> bool {
    bytes.starts_with(b"version https://git-lfs.github.com/spec/v1")
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let after_quote = after_colon.strip_prefix('"')?;
    let end = after_quote.find('"')?;
    Some(after_quote[..end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_git_lfs_pointer_cleanly() {
        let ptr = b"version https://git-lfs.github.com/spec/v1\noid sha256:deadbeef\nsize 875770\n";
        assert!(is_git_lfs_pointer(ptr));
        assert!(!is_git_lfs_pointer(b"RNST0001\x01\x00\x00\x00"));
        let err = load_embedded_model(ptr, DEFAULT_MODEL_SHA256)
            .expect_err("LFS pointer must return an error instead of panicking");
        assert!(matches!(err, ModelError::InvalidHeader(_)));
        assert_eq!(
            is_default_model_available(),
            !is_git_lfs_pointer(DEFAULT_MODEL_BYTES)
        );
    }

    #[test]
    fn default_weights_smoke_skips_git_lfs_pointer() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("weights")
            .join("semantic_tone_285d_fp16.bin");
        if !path.exists() {
            return;
        }
        let bytes = fs::read(&path).expect("read default weights");
        if is_git_lfs_pointer(&bytes) {
            // CI checkouts with `lfs: false` contain the 3-line pointer text; skip gracefully.
            return;
        }
        let model = SemanticToneStudentModel::load_from_file(&path, true)
            .expect("load materialized default FP16 weights");
        assert_eq!(model.input_dim, 285);
        let pred = model
            .predict(&vec![0.0_f32; model.input_dim])
            .expect("predict");
        assert_eq!(pred.tones.len(), 6);
        assert_eq!(pred.channel_probs.len(), 13);
        assert_eq!(pred.embedding.len(), 64);
    }
}
