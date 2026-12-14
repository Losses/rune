//! Zero-dependency pure-Rust `BatchTopK` / `JumpReLU` Sparse Autoencoder runtime, concept steering,
//! minimal `.safetensors` FP16/FP32 parser, and `RNPJ0001` CLAP projector loader.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::from_utf8;

use crate::model::{EMBEDDING_NORM_EPS, LAYER_NORM_EPS, f16_to_f32};
use crate::sha256::sha256_hex;
use crate::simd_kernels::{SimdKernels, global_kernels};

/// Binary magic header for `285-D -> 512-D CLAP` projectors (`RNPJ0001`).
pub const PROJECTOR_MAGIC: &[u8; 8] = b"RNPJ0001";
pub const PROJECTOR_SCHEMA_VERSION: u32 = 1;
/// Maximum allowed JSON nesting depth when parsing `.safetensors` headers.
pub const MAX_JSON_DEPTH: usize = 64;
/// Maximum total decoded f32 elements across all tensors in a `.safetensors` archive (~256 MB).
pub const MAX_SAFETENSORS_TOTAL_ELEMS: usize = 64_000_000;

#[derive(Debug, Clone)]
pub enum SaeError {
    Io(String),
    InvalidFormat(String),
    ChecksumMismatch { expected: String, actual: String },
    MissingTensor(String),
    ShapeMismatch(String),
    IndexOutOfBounds(String),
}

impl fmt::Display for SaeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::InvalidFormat(msg) => write!(f, "Invalid SAE/projector format: {msg}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "SHA-256 mismatch: expected {expected}, got {actual}")
            }
            Self::MissingTensor(name) => write!(f, "Missing required tensor: {name}"),
            Self::ShapeMismatch(msg) => write!(f, "Shape mismatch: {msg}"),
            Self::IndexOutOfBounds(msg) => write!(f, "Index out of bounds: {msg}"),
        }
    }
}

impl Error for SaeError {}

/// Parsed tensor from a `.safetensors` or `RNPJ0001` file, decoded to `f32`.
#[derive(Debug, Clone)]
pub struct ParsedTensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

/// Parsed `.safetensors` archive containing decoded `f32` tensors and `__metadata__`.
#[derive(Debug, Clone)]
pub struct SafetensorsArchive {
    pub tensors: HashMap<String, ParsedTensor>,
    pub metadata: HashMap<String, String>,
}

/// Output of `BatchTopKSae::forward_topk` / `forward_jumprelu`.
#[derive(Debug, Clone)]
pub struct SaeOutput {
    /// Reconstructed unit-norm embedding (`act_size`).
    pub x_hat: Vec<f32>,
    /// Active `(atom_idx, activation)` pairs sorted descending by activation.
    pub active_atoms: Vec<(usize, f32)>,
    /// Preprocessed (mean-centered & L2-normalized) input embedding (`act_size`).
    pub x_norm: Vec<f32>,
}

/// Output of `BatchTopKSae::steer_sparse_concepts` / `steer_with_concept_vec`.
#[derive(Debug, Clone)]
pub struct SaeSteerOutput {
    /// Steered unit-norm embedding (`act_size`).
    pub steered_embedding: Vec<f32>,
    /// Resulting active `(atom_idx, activation)` pairs sorted descending by activation.
    pub active_atoms: Vec<(usize, f32)>,
}

/// Pure-Rust `BatchTopK / JumpReLU` Sparse Autoencoder (`512 -> 4096 -> 512`).
#[derive(Debug, Clone)]
pub struct BatchTopKSae {
    act_size: usize,
    dict_size: usize,
    pub top_k: usize,
    pub running_threshold: f32,
    pub run_id: String,
    pub encoder_name: String,
    /// Transposed encoder weights `[dict_size, act_size]` for contiguous dot products.
    w_enc_t: Vec<f32>,
    /// Encoder bias `[dict_size]`.
    b_enc: Vec<f32>,
    /// Decoder dictionary atoms `[dict_size, act_size]`, row-major.
    w_dec: Vec<f32>,
    /// Decoder bias `[act_size]`.
    b_dec: Vec<f32>,
}

impl BatchTopKSae {
    /// Input / output embedding dimension (e.g. `512`).
    pub fn act_size(&self) -> usize {
        self.act_size
    }

    /// Sparse dictionary atom count (e.g. `4096`).
    pub fn dict_size(&self) -> usize {
        self.dict_size
    }

    /// Load a `BatchTopK` SAE directly from a `.safetensors` file (FP16 or FP32).
    pub fn load_from_safetensors<P: AsRef<Path>>(path: P) -> Result<Self, SaeError> {
        let bytes = fs::read(path.as_ref()).map_err(|e| SaeError::Io(e.to_string()))?;
        Self::from_safetensors_bytes(&bytes)
    }

    /// Parse a `BatchTopK` SAE from in-memory `.safetensors` bytes (FP16 or FP32).
    pub fn from_safetensors_bytes(bytes: &[u8]) -> Result<Self, SaeError> {
        let SafetensorsArchive { tensors, metadata } = parse_safetensors(bytes)?;

        let w_enc = tensors
            .get("W_enc")
            .ok_or_else(|| SaeError::MissingTensor("W_enc".to_owned()))?;
        let b_enc = tensors
            .get("b_enc")
            .ok_or_else(|| SaeError::MissingTensor("b_enc".to_owned()))?;
        let w_dec = tensors
            .get("W_dec")
            .ok_or_else(|| SaeError::MissingTensor("W_dec".to_owned()))?;
        let b_dec = tensors
            .get("b_dec")
            .ok_or_else(|| SaeError::MissingTensor("b_dec".to_owned()))?;
        let thr_tensor = tensors
            .get("running_threshold")
            .ok_or_else(|| SaeError::MissingTensor("running_threshold".to_owned()))?;

        if w_enc.shape.len() != 2 {
            return Err(SaeError::ShapeMismatch(format!(
                "W_enc must be 2-D [act_size, dict_size], got {:?}",
                w_enc.shape
            )));
        }
        let act_size = w_enc.shape[0];
        let dict_size = w_enc.shape[1];

        if b_enc.data.len() != dict_size {
            return Err(SaeError::ShapeMismatch(format!(
                "b_enc len {} != dict_size {dict_size}",
                b_enc.data.len()
            )));
        }
        if w_dec.shape != [dict_size, act_size] {
            return Err(SaeError::ShapeMismatch(format!(
                "W_dec shape {:?} != [{dict_size}, {act_size}]",
                w_dec.shape
            )));
        }
        if b_dec.data.len() != act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "b_dec len {} != act_size {act_size}",
                b_dec.data.len()
            )));
        }
        if thr_tensor.data.is_empty() {
            return Err(SaeError::ShapeMismatch(
                "running_threshold tensor is empty".to_owned(),
            ));
        }

        // Transpose W_enc [act_size, dict_size] -> w_enc_t [dict_size, act_size] once on load.
        let mut w_enc_t = vec![0.0_f32; dict_size * act_size];
        for i in 0..act_size {
            let src_row = &w_enc.data[i * dict_size..(i + 1) * dict_size];
            for (j, &val) in src_row.iter().enumerate() {
                w_enc_t[j * act_size + i] = val;
            }
        }

        let top_k = metadata
            .get("top_k")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(10);
        let run_id = metadata.get("run_id").cloned().unwrap_or_default();
        let encoder_name = metadata.get("encoder_name").cloned().unwrap_or_default();

        Ok(Self {
            act_size,
            dict_size,
            top_k,
            running_threshold: thr_tensor.data[0],
            run_id,
            encoder_name,
            w_enc_t,
            b_enc: b_enc.data.clone(),
            w_dec: w_dec.data.clone(),
            b_dec: b_dec.data.clone(),
        })
    }

    /// Mean-center and L2 unit-normalize an input CLAP embedding (`eps = 1e-8`).
    pub fn preprocess(x_raw: &[f32]) -> Vec<f32> {
        Self::preprocess_with_kernels(x_raw, global_kernels())
    }

    /// Same as `preprocess`, using an explicit `SimdKernels` backend.
    pub fn preprocess_with_kernels(x_raw: &[f32], kernels: &SimdKernels) -> Vec<f32> {
        if x_raw.is_empty() {
            return Vec::new();
        }
        let mean = x_raw.iter().copied().sum::<f32>() / (x_raw.len() as f32);
        let mut out: Vec<f32> = x_raw.iter().map(|&v| v - mean).collect();
        kernels.l2_normalize_f32(&mut out, EMBEDDING_NORM_EPS);
        out
    }

    /// Compute pre-activations `(x_norm - b_dec) @ W_enc + b_enc` (`[dict_size]`) via `SimdKernels`.
    fn pre_activations_with_kernels(
        &self,
        x_norm: &[f32],
        kernels: &SimdKernels,
    ) -> Result<Vec<f32>, SaeError> {
        if x_norm.len() != self.act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected input length {}, got {}",
                self.act_size,
                x_norm.len()
            )));
        }
        let shifted: Vec<f32> = x_norm
            .iter()
            .zip(self.b_dec.iter())
            .map(|(&x, &b)| x - b)
            .collect();
        Ok(kernels.matvec_f32(
            &shifted,
            &self.w_enc_t,
            &self.b_enc,
            self.dict_size,
            self.act_size,
        ))
    }

    /// Encode `x_raw` using `TopK(ReLU(pre), k)`. Returns active `(atom_idx, activation)` pairs
    /// sorted descending by activation.
    pub fn encode_topk(
        &self,
        x_raw: &[f32],
        k: Option<usize>,
    ) -> Result<Vec<(usize, f32)>, SaeError> {
        self.encode_topk_with_kernels(x_raw, k, global_kernels())
    }

    /// Same as `encode_topk`, using an explicit `SimdKernels` backend.
    pub fn encode_topk_with_kernels(
        &self,
        x_raw: &[f32],
        k: Option<usize>,
        kernels: &SimdKernels,
    ) -> Result<Vec<(usize, f32)>, SaeError> {
        if x_raw.len() != self.act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected input length {}, got {}",
                self.act_size,
                x_raw.len()
            )));
        }
        let x_norm = Self::preprocess_with_kernels(x_raw, kernels);
        self.encode_topk_preprocessed(&x_norm, k, kernels)
    }

    fn encode_topk_preprocessed(
        &self,
        x_norm: &[f32],
        k: Option<usize>,
        kernels: &SimdKernels,
    ) -> Result<Vec<(usize, f32)>, SaeError> {
        let pre = self.pre_activations_with_kernels(x_norm, kernels)?;
        let k_eff = k.unwrap_or(self.top_k).min(self.dict_size);
        if k_eff == 0 {
            return Ok(Vec::new());
        }

        let mut positive: Vec<(usize, f32)> = pre
            .into_iter()
            .enumerate()
            .filter_map(|(idx, val)| if val > 0.0 { Some((idx, val)) } else { None })
            .collect();

        if positive.len() > k_eff {
            positive.select_nth_unstable_by(k_eff, |a, b| compare_atom_desc(*a, *b));
            positive.truncate(k_eff);
        }
        positive.sort_by(|a, b| compare_atom_desc(*a, *b));
        Ok(positive)
    }

    /// Encode `x_raw` using inference `JumpReLU(pre, threshold)`. Returns active
    /// `(atom_idx, activation)` pairs sorted descending by activation.
    pub fn encode_jumprelu(
        &self,
        x_raw: &[f32],
        threshold: Option<f32>,
    ) -> Result<Vec<(usize, f32)>, SaeError> {
        if x_raw.len() != self.act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected input length {}, got {}",
                self.act_size,
                x_raw.len()
            )));
        }
        let x_norm = Self::preprocess(x_raw);
        self.encode_jumprelu_preprocessed(&x_norm, threshold)
    }

    fn encode_jumprelu_preprocessed(
        &self,
        x_norm: &[f32],
        threshold: Option<f32>,
    ) -> Result<Vec<(usize, f32)>, SaeError> {
        let pre = self.pre_activations_with_kernels(x_norm, global_kernels())?;
        let thr = threshold.unwrap_or(self.running_threshold);
        let mut active: Vec<(usize, f32)> = pre
            .into_iter()
            .enumerate()
            .filter_map(|(idx, val)| if val > thr { Some((idx, val)) } else { None })
            .collect();
        active.sort_by(|a, b| compare_atom_desc(*a, *b));
        Ok(active)
    }

    /// Decode sparse `(atom_idx, activation)` pairs back to a unit-norm `act_size` embedding.
    pub fn decode_sparse(&self, active: &[(usize, f32)]) -> Result<Vec<f32>, SaeError> {
        self.decode_sparse_with_kernels(active, global_kernels())
    }

    /// Same as `decode_sparse`, using an explicit `SimdKernels` backend.
    pub fn decode_sparse_with_kernels(
        &self,
        active: &[(usize, f32)],
        kernels: &SimdKernels,
    ) -> Result<Vec<f32>, SaeError> {
        let mut out = self.b_dec.clone();
        for &(atom_idx, val) in active {
            if atom_idx >= self.dict_size {
                return Err(SaeError::IndexOutOfBounds(format!(
                    "atom_idx {atom_idx} >= dict_size {}",
                    self.dict_size
                )));
            }
            if val == 0.0 {
                continue;
            }
            let row = &self.w_dec[atom_idx * self.act_size..(atom_idx + 1) * self.act_size];
            for (o, &w) in out.iter_mut().zip(row.iter()) {
                *o += val * w;
            }
        }
        kernels.l2_normalize_f32(&mut out, EMBEDDING_NORM_EPS);
        Ok(out)
    }

    /// Full `BatchTopK` forward pass: `preprocess -> encode_topk -> decode_sparse`.
    pub fn forward_topk(&self, x_raw: &[f32], k: Option<usize>) -> Result<SaeOutput, SaeError> {
        self.forward_topk_with_kernels(x_raw, k, global_kernels())
    }

    /// Same as `forward_topk`, using an explicit `SimdKernels` backend.
    pub fn forward_topk_with_kernels(
        &self,
        x_raw: &[f32],
        k: Option<usize>,
        kernels: &SimdKernels,
    ) -> Result<SaeOutput, SaeError> {
        if x_raw.len() != self.act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected input length {}, got {}",
                self.act_size,
                x_raw.len()
            )));
        }
        let x_norm = Self::preprocess_with_kernels(x_raw, kernels);
        let active_atoms = self.encode_topk_preprocessed(&x_norm, k, kernels)?;
        let x_hat = self.decode_sparse_with_kernels(&active_atoms, kernels)?;
        Ok(SaeOutput {
            x_hat,
            active_atoms,
            x_norm,
        })
    }

    /// Full `JumpReLU` forward pass: `preprocess -> encode_jumprelu -> decode_sparse`.
    pub fn forward_jumprelu(
        &self,
        x_raw: &[f32],
        threshold: Option<f32>,
    ) -> Result<SaeOutput, SaeError> {
        if x_raw.len() != self.act_size {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected input length {}, got {}",
                self.act_size,
                x_raw.len()
            )));
        }
        let x_norm = Self::preprocess(x_raw);
        let active_atoms = self.encode_jumprelu_preprocessed(&x_norm, threshold)?;
        let x_hat = self.decode_sparse(&active_atoms)?;
        Ok(SaeOutput {
            x_hat,
            active_atoms,
            x_norm,
        })
    }

    /// Concept Slider Steering: encode `x_raw` via `TopK(k)`, apply `(atom_idx, delta)` edits
    /// with ReLU clamping (`z[i] = max(0, z[i] + delta)`), and decode back to unit-norm space.
    pub fn steer_sparse_concepts(
        &self,
        x_raw: &[f32],
        edits: &[(usize, f32)],
        k: Option<usize>,
    ) -> Result<SaeSteerOutput, SaeError> {
        self.steer_sparse_concepts_with_kernels(x_raw, edits, k, global_kernels())
    }

    /// Same as `steer_sparse_concepts`, using an explicit `SimdKernels` backend.
    pub fn steer_sparse_concepts_with_kernels(
        &self,
        x_raw: &[f32],
        edits: &[(usize, f32)],
        k: Option<usize>,
        kernels: &SimdKernels,
    ) -> Result<SaeSteerOutput, SaeError> {
        let base_atoms = self.encode_topk_with_kernels(x_raw, k, kernels)?;
        self.apply_sparse_edits_and_decode(base_atoms, edits, kernels)
    }

    /// Concept Slider Steering in `JumpReLU` mode: encode `x_raw` via `JumpReLU(threshold)`,
    /// apply `(atom_idx, delta)` edits with ReLU clamping (`z[i] = max(0, z[i] + delta)`),
    /// and decode back to unit-norm space.
    pub fn steer_sparse_concepts_jumprelu(
        &self,
        x_raw: &[f32],
        edits: &[(usize, f32)],
        threshold: Option<f32>,
    ) -> Result<SaeSteerOutput, SaeError> {
        let base_atoms = self.encode_jumprelu(x_raw, threshold)?;
        self.apply_sparse_edits_and_decode(base_atoms, edits, global_kernels())
    }

    fn apply_sparse_edits_and_decode(
        &self,
        base_atoms: Vec<(usize, f32)>,
        edits: &[(usize, f32)],
        kernels: &SimdKernels,
    ) -> Result<SaeSteerOutput, SaeError> {
        let mut z_map: HashMap<usize, f32> = base_atoms.into_iter().collect();

        for &(atom_idx, delta) in edits {
            if atom_idx >= self.dict_size {
                return Err(SaeError::IndexOutOfBounds(format!(
                    "edit atom_idx {atom_idx} >= dict_size {}",
                    self.dict_size
                )));
            }
            let entry = z_map.entry(atom_idx).or_insert(0.0);
            *entry = (*entry + delta).max(0.0);
        }

        let mut active_atoms: Vec<(usize, f32)> =
            z_map.into_iter().filter(|&(_, v)| v > 0.0).collect();
        active_atoms.sort_by(|a, b| compare_atom_desc(*a, *b));
        let steered_embedding = self.decode_sparse_with_kernels(&active_atoms, kernels)?;
        Ok(SaeSteerOutput {
            steered_embedding,
            active_atoms,
        })
    }

    /// Steer `x_raw` along a dense `concept_vec` in SAE sparse concept space:
    /// `z_steered = ReLU(z_x + alpha * z_c)` -> `decode_sparse`.
    pub fn steer_with_concept_vec(
        &self,
        x_raw: &[f32],
        concept_vec: &[f32],
        alpha: f32,
        k: Option<usize>,
    ) -> Result<SaeSteerOutput, SaeError> {
        let z_x = self.encode_topk(x_raw, k)?;
        let z_c = self.encode_topk(concept_vec, k)?;
        let mut z_map: HashMap<usize, f32> = z_x.into_iter().collect();
        for (idx, val) in z_c {
            let entry = z_map.entry(idx).or_insert(0.0);
            *entry = (*entry + alpha * val).max(0.0);
        }
        let mut active_atoms: Vec<(usize, f32)> =
            z_map.into_iter().filter(|&(_, v)| v > 0.0).collect();
        active_atoms.sort_by(|a, b| compare_atom_desc(*a, *b));
        let steered_embedding = self.decode_sparse(&active_atoms)?;
        Ok(SaeSteerOutput {
            steered_embedding,
            active_atoms,
        })
    }
}

/// Lightweight pure-Rust `RNPJ0001` projector mapping DSP features (e.g. `285-D`) into
/// L2 unit-normalized `512-D` CLAP space for direct sparse concept encoding.
#[derive(Debug, Clone)]
pub struct SemanticToneClapProjector {
    input_dim: usize,
    output_dim: usize,
    pub hidden_dim: Option<usize>,
    pub sha256: String,
    input_mean: Vec<f32>,
    input_std: Vec<f32>,
    /// Linear or first MLP layer `[hidden_or_out, input_dim]`.
    w1: Vec<f32>,
    b1: Vec<f32>,
    /// Optional LayerNorm after `w1` (2-layer MLP mode).
    ln1_w: Option<Vec<f32>>,
    ln1_b: Option<Vec<f32>>,
    /// Optional second MLP layer `[output_dim, hidden_dim]`.
    w2: Option<Vec<f32>>,
    b2: Option<Vec<f32>>,
}

impl SemanticToneClapProjector {
    /// Expected input feature dimension (e.g. `285`).
    pub fn input_dim(&self) -> usize {
        self.input_dim
    }

    /// Output embedding dimension (e.g. `512`).
    pub fn output_dim(&self) -> usize {
        self.output_dim
    }

    /// Load a `RNPJ0001` `.bin` file.
    ///
    /// When `verify_checksum` is `true`, the sibling `.meta.json` sidecar must exist and contain a
    /// valid 64-hex `sha256` field matching the binary payload; missing sidecar files or
    /// missing/invalid digests return `Err(SaeError)`.
    pub fn load_from_file<P: AsRef<Path>>(
        bin_path: P,
        verify_checksum: bool,
    ) -> Result<Self, SaeError> {
        let path = bin_path.as_ref();
        let bytes = fs::read(path).map_err(|e| SaeError::Io(e.to_string()))?;

        let expected_sha = if verify_checksum {
            let meta_path = meta_path_for(path);
            let meta_text = fs::read_to_string(&meta_path).map_err(|e| {
                SaeError::Io(format!(
                    "Failed to read sidecar metadata '{}': {e}",
                    meta_path.display()
                ))
            })?;
            Some(parse_meta_sha256_field(&meta_text, "sha256")?)
        } else {
            None
        };

        Self::from_bytes(&bytes, expected_sha.as_deref())
    }

    /// Verify that `sae_bytes` matches the `paired_sae_sha256` field declared in the sibling
    /// `.meta.json` sidecar of `projector_bin_path`.
    pub fn verify_paired_sae_bytes<P: AsRef<Path>>(
        projector_bin_path: P,
        sae_bytes: &[u8],
    ) -> Result<(), SaeError> {
        let meta_path = meta_path_for(projector_bin_path.as_ref());
        let meta_text = fs::read_to_string(&meta_path).map_err(|e| {
            SaeError::Io(format!(
                "Failed to read sidecar metadata '{}': {e}",
                meta_path.display()
            ))
        })?;
        let expected_sha = parse_meta_sha256_field(&meta_text, "paired_sae_sha256")?;
        let actual_sha = sha256_hex(sae_bytes);
        if !expected_sha.eq_ignore_ascii_case(&actual_sha) {
            return Err(SaeError::ChecksumMismatch {
                expected: expected_sha,
                actual: actual_sha,
            });
        }
        Ok(())
    }

    /// Parse a `RNPJ0001` binary artifact from memory.
    pub fn from_bytes(bytes: &[u8], expected_sha256: Option<&str>) -> Result<Self, SaeError> {
        let actual_sha = sha256_hex(bytes);
        if let Some(exp) = expected_sha256
            && !exp.eq_ignore_ascii_case(&actual_sha)
        {
            return Err(SaeError::ChecksumMismatch {
                expected: exp.to_owned(),
                actual: actual_sha,
            });
        }

        if bytes.len() < 16 || &bytes[0..8] != PROJECTOR_MAGIC {
            return Err(SaeError::InvalidFormat(
                "Missing RNPJ0001 magic header".to_owned(),
            ));
        }
        let schema_version = read_u32_le(bytes, 8)?;
        if schema_version != PROJECTOR_SCHEMA_VERSION {
            return Err(SaeError::InvalidFormat(format!(
                "Unsupported RNPJ0001 schema version {schema_version}"
            )));
        }
        let num_tensors = read_u32_le(bytes, 12)? as usize;

        let mut offset = 16usize;
        let mut tensors: HashMap<String, ParsedTensor> = HashMap::new();
        for _ in 0..num_tensors {
            let name_len = read_u16_le(bytes, offset)? as usize;
            offset += 2;
            if offset
                .checked_add(name_len)
                .is_none_or(|end| end > bytes.len())
            {
                return Err(SaeError::InvalidFormat(
                    "Truncated tensor name in RNPJ0001".to_owned(),
                ));
            }
            let name = String::from_utf8(bytes[offset..offset + name_len].to_vec())
                .map_err(|e| SaeError::InvalidFormat(format!("Invalid UTF-8 tensor name: {e}")))?;
            offset += name_len;

            if offset >= bytes.len() {
                return Err(SaeError::InvalidFormat(
                    "Truncated ndim in RNPJ0001".to_owned(),
                ));
            }
            let ndim = bytes[offset] as usize;
            offset += 1;

            let mut shape = Vec::with_capacity(ndim);
            let mut numel: usize = 1;
            for _ in 0..ndim {
                let d = read_u32_le(bytes, offset)? as usize;
                offset += 4;
                shape.push(d);
                numel = numel
                    .checked_mul(d)
                    .ok_or_else(|| SaeError::ShapeMismatch("Tensor shape overflow".to_owned()))?;
            }

            if offset >= bytes.len() {
                return Err(SaeError::InvalidFormat(
                    "Truncated dtype_code in RNPJ0001".to_owned(),
                ));
            }
            let dtype_code = bytes[offset];
            offset += 1;

            let nbytes = read_u32_le(bytes, offset)? as usize;
            offset += 4;
            if offset + nbytes > bytes.len() {
                return Err(SaeError::InvalidFormat(format!(
                    "Truncated payload for tensor '{name}'"
                )));
            }
            let payload = &bytes[offset..offset + nbytes];
            offset += nbytes;

            let data = decode_binary_tensor(payload, dtype_code, numel)?;
            tensors.insert(name, ParsedTensor { shape, data });
        }

        let input_mean = tensors
            .get("input_mean")
            .ok_or_else(|| SaeError::MissingTensor("input_mean".to_owned()))?
            .data
            .clone();
        let input_std = tensors
            .get("input_std")
            .ok_or_else(|| SaeError::MissingTensor("input_std".to_owned()))?
            .data
            .clone();
        let input_dim = input_mean.len();
        if input_std.len() != input_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "input_std len {} != input_mean len {input_dim}",
                input_std.len()
            )));
        }

        if let Some(proj_w) = tensors.get("proj.weight") {
            let proj_b = tensors
                .get("proj.bias")
                .ok_or_else(|| SaeError::MissingTensor("proj.bias".to_owned()))?;
            if proj_w.shape.len() != 2 || proj_w.shape[1] != input_dim {
                return Err(SaeError::ShapeMismatch(format!(
                    "proj.weight shape {:?} incompatible with input_dim {input_dim}",
                    proj_w.shape
                )));
            }
            let output_dim = proj_w.shape[0];
            if proj_b.data.len() != output_dim {
                return Err(SaeError::ShapeMismatch(format!(
                    "proj.bias len {} != output_dim {output_dim}",
                    proj_b.data.len()
                )));
            }
            return Ok(Self {
                input_dim,
                output_dim,
                hidden_dim: None,
                sha256: actual_sha,
                input_mean,
                input_std,
                w1: proj_w.data.clone(),
                b1: proj_b.data.clone(),
                ln1_w: None,
                ln1_b: None,
                w2: None,
                b2: None,
            });
        }

        let fc1_w = tensors
            .get("fc1.weight")
            .ok_or_else(|| SaeError::MissingTensor("fc1.weight (or proj.weight)".to_owned()))?;
        let fc1_b = tensors
            .get("fc1.bias")
            .ok_or_else(|| SaeError::MissingTensor("fc1.bias".to_owned()))?;
        let fc2_w = tensors
            .get("fc2.weight")
            .ok_or_else(|| SaeError::MissingTensor("fc2.weight".to_owned()))?;
        let fc2_b = tensors
            .get("fc2.bias")
            .ok_or_else(|| SaeError::MissingTensor("fc2.bias".to_owned()))?;

        if fc1_w.shape.len() != 2 || fc1_w.shape[1] != input_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "fc1.weight shape {:?} incompatible with input_dim {input_dim}",
                fc1_w.shape
            )));
        }
        let hidden_dim = fc1_w.shape[0];
        if fc1_b.data.len() != hidden_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "fc1.bias len {} != hidden_dim {hidden_dim}",
                fc1_b.data.len()
            )));
        }
        if fc2_w.shape.len() != 2 || fc2_w.shape[1] != hidden_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "fc2.weight shape {:?} incompatible with hidden_dim {hidden_dim}",
                fc2_w.shape
            )));
        }
        let output_dim = fc2_w.shape[0];
        if fc2_b.data.len() != output_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "fc2.bias len {} != output_dim {output_dim}",
                fc2_b.data.len()
            )));
        }

        let ln1_w = tensors.get("ln1.weight").map(|t| t.data.clone());
        let ln1_b = tensors.get("ln1.bias").map(|t| t.data.clone());
        match (&ln1_w, &ln1_b) {
            (Some(lw), Some(lb)) => {
                if lw.len() != hidden_dim || lb.len() != hidden_dim {
                    return Err(SaeError::ShapeMismatch(
                        "ln1.weight/ln1.bias length mismatch with hidden_dim".to_owned(),
                    ));
                }
            }
            (None, None) => {}
            _ => {
                return Err(SaeError::ShapeMismatch(
                    "Projector must provide both ln1.weight and ln1.bias, or neither".to_owned(),
                ));
            }
        }

        Ok(Self {
            input_dim,
            output_dim,
            hidden_dim: Some(hidden_dim),
            sha256: actual_sha,
            input_mean,
            input_std,
            w1: fc1_w.data.clone(),
            b1: fc1_b.data.clone(),
            ln1_w,
            ln1_b,
            w2: Some(fc2_w.data.clone()),
            b2: Some(fc2_b.data.clone()),
        })
    }

    /// Project a `input_dim` DSP feature vector into an L2 unit-normalized `output_dim` CLAP vector.
    pub fn project(&self, features: &[f32]) -> Result<Vec<f32>, SaeError> {
        self.project_with_kernels(features, global_kernels())
    }

    /// Same as `project`, using an explicit `SimdKernels` backend.
    pub fn project_with_kernels(
        &self,
        features: &[f32],
        kernels: &SimdKernels,
    ) -> Result<Vec<f32>, SaeError> {
        if features.len() != self.input_dim {
            return Err(SaeError::ShapeMismatch(format!(
                "Expected {} features, got {}",
                self.input_dim,
                features.len()
            )));
        }
        let x = kernels.zscore_f32(features, &self.input_mean, &self.input_std, 1e-6);

        let mut out =
            if let (Some(h_dim), Some(w2), Some(b2)) = (self.hidden_dim, &self.w2, &self.b2) {
                let mut h = kernels.matvec_f32(&x, &self.w1, &self.b1, h_dim, self.input_dim);
                if let (Some(lw), Some(lb)) = (&self.ln1_w, &self.ln1_b) {
                    layer_norm_in_place(&mut h, lw, lb, LAYER_NORM_EPS);
                }
                for v in &mut h {
                    *v = gelu_exact(*v);
                }
                kernels.matvec_f32(&h, w2, b2, self.output_dim, h_dim)
            } else {
                kernels.matvec_f32(&x, &self.w1, &self.b1, self.output_dim, self.input_dim)
            };

        kernels.l2_normalize_f32(&mut out, EMBEDDING_NORM_EPS);
        Ok(out)
    }
}

/// Parse a `.safetensors` binary buffer (`F16` and `F32` tensors) with zero external crates.
pub fn parse_safetensors(bytes: &[u8]) -> Result<SafetensorsArchive, SaeError> {
    if bytes.len() < 8 {
        return Err(SaeError::InvalidFormat(
            "Safetensors buffer shorter than 8-byte header length".to_owned(),
        ));
    }
    let header_len = u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]) as usize;
    let data_start = 8usize
        .checked_add(header_len)
        .ok_or_else(|| SaeError::InvalidFormat("Safetensors header_len overflow".to_owned()))?;
    if data_start > bytes.len() {
        return Err(SaeError::InvalidFormat(format!(
            "Safetensors header_len {header_len} exceeds buffer len {}",
            bytes.len()
        )));
    }
    let header_str = from_utf8(&bytes[8..data_start])
        .map_err(|e| SaeError::InvalidFormat(format!("Invalid UTF-8 safetensors header: {e}")))?;
    let data_buf = &bytes[data_start..];

    let root = parse_json_value(header_str)?;
    let root_obj = match root {
        JsonValue::Object(map) => map,
        _ => {
            return Err(SaeError::InvalidFormat(
                "Safetensors header must be a JSON object".to_owned(),
            ));
        }
    };

    let mut metadata = HashMap::new();
    let mut specs: Vec<(String, u8, Vec<usize>, usize, usize, usize)> = Vec::new();
    let mut total_elems: usize = 0;

    for (key, val) in root_obj {
        if key == "__metadata__" {
            if let JsonValue::Object(meta_map) = val {
                for (mk, mv) in meta_map {
                    if let JsonValue::Str(s) = mv {
                        metadata.insert(mk, s);
                    }
                }
            }
            continue;
        }

        let obj = match val {
            JsonValue::Object(map) => map,
            _ => {
                return Err(SaeError::InvalidFormat(format!(
                    "Tensor entry '{key}' must be a JSON object"
                )));
            }
        };

        let dtype = match obj.get("dtype") {
            Some(JsonValue::Str(s)) => s.as_str(),
            _ => {
                return Err(SaeError::InvalidFormat(format!(
                    "Tensor '{key}' missing string 'dtype'"
                )));
            }
        };

        let shape_arr = match obj.get("shape") {
            Some(JsonValue::Array(arr)) => arr,
            _ => {
                return Err(SaeError::InvalidFormat(format!(
                    "Tensor '{key}' missing array 'shape'"
                )));
            }
        };
        let mut shape = Vec::with_capacity(shape_arr.len());
        let mut numel: usize = 1;
        for item in shape_arr {
            let d = json_as_usize(item, "shape")?;
            shape.push(d);
            numel = numel
                .checked_mul(d)
                .ok_or_else(|| SaeError::ShapeMismatch("Tensor shape overflow".to_owned()))?;
        }
        total_elems = total_elems.checked_add(numel).ok_or_else(|| {
            SaeError::ShapeMismatch("Aggregate safetensors element count overflow".to_owned())
        })?;
        if total_elems > MAX_SAFETENSORS_TOTAL_ELEMS {
            return Err(SaeError::ShapeMismatch(format!(
                "Aggregate safetensors element count {total_elems} exceeds limit ({MAX_SAFETENSORS_TOTAL_ELEMS})"
            )));
        }

        let offsets_arr = match obj.get("data_offsets") {
            Some(JsonValue::Array(arr)) if arr.len() == 2 => arr,
            _ => {
                return Err(SaeError::InvalidFormat(format!(
                    "Tensor '{key}' missing 2-element 'data_offsets'"
                )));
            }
        };
        let start = json_as_usize(&offsets_arr[0], "data_offsets[0]")?;
        let end = json_as_usize(&offsets_arr[1], "data_offsets[1]")?;
        if start > end || end > data_buf.len() {
            return Err(SaeError::InvalidFormat(format!(
                "Tensor '{key}' data_offsets [{start}, {end}] out of bounds ({})",
                data_buf.len()
            )));
        }
        let dtype_code = match dtype {
            "F32" => 0u8,
            "F16" => 1u8,
            other => {
                return Err(SaeError::InvalidFormat(format!(
                    "Unsupported safetensors dtype '{other}' for tensor '{key}'"
                )));
            }
        };
        specs.push((key, dtype_code, shape, numel, start, end));
    }

    // Validate that non-empty tensor byte ranges do not overlap before decoding.
    let mut ranges: Vec<(usize, usize)> = specs
        .iter()
        .filter(|(_, _, _, _, s, e)| s < e)
        .map(|(_, _, _, _, s, e)| (*s, *e))
        .collect();
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(SaeError::InvalidFormat(format!(
                "Overlapping safetensors data_offsets [{}, {}) and [{}, {})",
                pair[0].0, pair[0].1, pair[1].0, pair[1].1
            )));
        }
    }

    let mut tensors = HashMap::with_capacity(specs.len());
    for (key, dtype_code, shape, numel, start, end) in specs {
        let payload = &data_buf[start..end];
        let data = decode_binary_tensor(payload, dtype_code, numel)?;
        tensors.insert(key, ParsedTensor { shape, data });
    }

    Ok(SafetensorsArchive { tensors, metadata })
}

fn compare_atom_desc(a: (usize, f32), b: (usize, f32)) -> Ordering {
    b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
}

fn layer_norm_in_place(x: &mut [f32], weight: &[f32], bias: &[f32], eps: f32) {
    let n = x.len() as f32;
    let mean = x.iter().copied().sum::<f32>() / n;
    let var = x.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / n;
    let inv_std = 1.0 / (var + eps).sqrt();
    for ((xi, &w), &b) in x.iter_mut().zip(weight.iter()).zip(bias.iter()) {
        *xi = (*xi - mean) * inv_std * w + b;
    }
}

fn gelu_exact(x: f32) -> f32 {
    0.5 * x * (1.0 + erf_approx(x * 0.707_106_77))
}

fn erf_approx(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs() as f64;
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-ax * ax).exp();
    (sign * y) as f32
}

fn decode_binary_tensor(
    payload: &[u8],
    dtype_code: u8,
    numel: usize,
) -> Result<Vec<f32>, SaeError> {
    match dtype_code {
        0 => {
            let expected = numel
                .checked_mul(4)
                .ok_or_else(|| SaeError::ShapeMismatch("F32 byte count overflow".to_owned()))?;
            if payload.len() != expected {
                return Err(SaeError::ShapeMismatch(format!(
                    "F32 payload len {} != {expected}",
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
                .ok_or_else(|| SaeError::ShapeMismatch("F16 byte count overflow".to_owned()))?;
            if payload.len() != expected {
                return Err(SaeError::ShapeMismatch(format!(
                    "F16 payload len {} != {expected}",
                    payload.len(),
                )));
            }
            let mut out = Vec::with_capacity(numel);
            for &chunk in payload.as_chunks::<2>().0 {
                out.push(f16_to_f32(u16::from_le_bytes(chunk)));
            }
            Ok(out)
        }
        _ => Err(SaeError::InvalidFormat(format!(
            "Unsupported dtype_code={dtype_code}"
        ))),
    }
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, SaeError> {
    if off + 2 > bytes.len() {
        return Err(SaeError::InvalidFormat(
            "Unexpected EOF reading u16".to_owned(),
        ));
    }
    Ok(u16::from_le_bytes([bytes[off], bytes[off + 1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, SaeError> {
    if off + 4 > bytes.len() {
        return Err(SaeError::InvalidFormat(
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

fn meta_path_for(bin_path: &Path) -> PathBuf {
    let mut os = bin_path.as_os_str().to_os_string();
    let s = os.to_string_lossy().into_owned();
    if let Some(stem) = s.strip_suffix(".bin") {
        PathBuf::from(format!("{stem}.meta.json"))
    } else {
        os.push(".meta.json");
        PathBuf::from(os)
    }
}

fn parse_meta_sha256_field(meta_text: &str, field: &str) -> Result<String, SaeError> {
    let root = parse_json_value(meta_text)?;
    let obj = match root {
        JsonValue::Object(map) => map,
        _ => {
            return Err(SaeError::InvalidFormat(
                "Sidecar .meta.json must be a JSON object".to_owned(),
            ));
        }
    };
    let sha = match obj.get(field) {
        Some(JsonValue::Str(s)) => s,
        _ => {
            return Err(SaeError::InvalidFormat(format!(
                "Sidecar .meta.json is missing a string '{field}' field"
            )));
        }
    };
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SaeError::InvalidFormat(format!(
            "Sidecar .meta.json contains invalid '{field}' digest: '{sha}'"
        )));
    }
    Ok(sha.to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency JSON parser for `.safetensors` headers
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool,
    Int(u64),
    Float,
    Str(String),
    Array(Vec<JsonValue>),
    Object(HashMap<String, JsonValue>),
}

fn json_as_usize(v: &JsonValue, label: &str) -> Result<usize, SaeError> {
    match v {
        JsonValue::Int(n) => usize::try_from(*n)
            .map_err(|_| SaeError::InvalidFormat(format!("{label} overflows usize"))),
        _ => Err(SaeError::InvalidFormat(format!(
            "Expected non-negative integer for {label}"
        ))),
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), SaeError> {
        self.skip_ws();
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(SaeError::InvalidFormat(format!(
                "JSON parse error at {}: expected '{}', got {:?}",
                self.pos, expected as char, other
            ))),
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, SaeError> {
        if depth > MAX_JSON_DEPTH {
            return Err(SaeError::InvalidFormat(format!(
                "JSON nesting depth exceeds limit ({MAX_JSON_DEPTH})"
            )));
        }
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| SaeError::InvalidFormat("Unexpected EOF in JSON".to_owned()))?;
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonValue::Str),
            b't' => self.parse_literal(b"true", JsonValue::Bool),
            b'f' => self.parse_literal(b"false", JsonValue::Bool),
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(SaeError::InvalidFormat(format!(
                "Unexpected JSON byte '{}' at {}",
                b as char, self.pos
            ))),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, SaeError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(SaeError::InvalidFormat(format!(
                "Invalid JSON literal at {}",
                self.pos
            )))
        }
    }

    fn parse_string(&mut self) -> Result<String, SaeError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    if self.pos >= self.bytes.len() {
                        return Err(SaeError::InvalidFormat(
                            "Unterminated JSON escape".to_owned(),
                        ));
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.pos + 4 > self.bytes.len() {
                                return Err(SaeError::InvalidFormat(
                                    "Truncated \\u escape in JSON".to_owned(),
                                ));
                            }
                            let hex =
                                from_utf8(&self.bytes[self.pos..self.pos + 4]).map_err(|_| {
                                    SaeError::InvalidFormat("Invalid \\u escape".to_owned())
                                })?;
                            let code = u32::from_str_radix(hex, 16).map_err(|_| {
                                SaeError::InvalidFormat("Invalid hex in \\u escape".to_owned())
                            })?;
                            self.pos += 4;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        other => {
                            return Err(SaeError::InvalidFormat(format!(
                                "Unsupported JSON escape \\{}",
                                other as char
                            )));
                        }
                    }
                }
                _ => {
                    // Preserve valid UTF-8 multi-byte characters cleanly.
                    let start = self.pos - 1;
                    let ch_len = utf8_char_len(b);
                    let end = start + ch_len;
                    if end > self.bytes.len() {
                        return Err(SaeError::InvalidFormat(
                            "Truncated UTF-8 char in JSON string".to_owned(),
                        ));
                    }
                    let s = from_utf8(&self.bytes[start..end])
                        .map_err(|e| SaeError::InvalidFormat(format!("Invalid UTF-8: {e}")))?;
                    out.push_str(s);
                    self.pos = end;
                }
            }
        }
        Err(SaeError::InvalidFormat(
            "Unterminated JSON string".to_owned(),
        ))
    }

    fn parse_number(&mut self) -> Result<JsonValue, SaeError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(b) = self.peek() {
            match b {
                b'0'..=b'9' => self.pos += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let s = from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| SaeError::InvalidFormat(format!("Invalid number UTF-8: {e}")))?;
        if !is_float && !s.starts_with('-') {
            let n = s
                .parse::<u64>()
                .map_err(|_| SaeError::InvalidFormat(format!("Invalid JSON uint '{s}'")))?;
            Ok(JsonValue::Int(n))
        } else {
            let _f = s
                .parse::<f64>()
                .map_err(|_| SaeError::InvalidFormat(format!("Invalid JSON float '{s}'")))?;
            Ok(JsonValue::Float)
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, SaeError> {
        self.expect_byte(b'[')?;
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(out));
        }
        loop {
            out.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(out));
                }
                _ => {
                    return Err(SaeError::InvalidFormat(format!(
                        "Expected ',' or ']' in JSON array at {}",
                        self.pos
                    )));
                }
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, SaeError> {
        self.expect_byte(b'{')?;
        let mut out = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(out));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.expect_byte(b':')?;
            let val = self.parse_value(depth)?;
            out.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(out));
                }
                _ => {
                    return Err(SaeError::InvalidFormat(format!(
                        "Expected ',' or '}}' in JSON object at {}",
                        self.pos
                    )));
                }
            }
        }
    }
}

fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if (first_byte & 0xE0) == 0xC0 {
        2
    } else if (first_byte & 0xF0) == 0xE0 {
        3
    } else {
        4
    }
}

fn parse_json_value(src: &str) -> Result<JsonValue, SaeError> {
    let mut p = JsonParser::new(src);
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(SaeError::InvalidFormat(format!(
            "Trailing bytes in JSON header at {}",
            p.pos
        )));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn f32_to_f16(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let frac = (bits & 0x007f_ffff) >> 13;
        if exp <= 0 {
            sign
        } else if exp >= 31 {
            sign | 0x7c00
        } else {
            sign | ((exp as u16) << 10) | (frac as u16)
        }
    }

    fn build_synthetic_safetensors(fp16: bool) -> Vec<u8> {
        let act = 4usize;
        let dict = 6usize;
        // Identity-like encoder/decoder on first 4 atoms, plus 2 auxiliary atoms.
        let mut w_enc = vec![0.0_f32; act * dict];
        let mut w_dec = vec![0.0_f32; dict * act];
        for i in 0..act {
            w_enc[i * dict + i] = 1.0;
            w_dec[i * act + i] = 1.0;
        }
        w_enc[4] = 0.5;
        w_enc[dict + 5] = 0.5;
        w_dec[4 * act] = 1.0;
        w_dec[5 * act + 1] = 1.0;

        let b_enc = vec![0.0_f32; dict];
        let b_dec = vec![0.0_f32; act];
        let thr = vec![0.25_f32];

        let mut payload = Vec::new();
        let mut push_tensor = |data: &[f32], as_f16: bool| -> (usize, usize) {
            let start = payload.len();
            if as_f16 {
                for &v in data {
                    payload.extend_from_slice(&f32_to_f16(v).to_le_bytes());
                }
            } else {
                for &v in data {
                    payload.extend_from_slice(&v.to_le_bytes());
                }
            }
            (start, payload.len())
        };

        let dtype = if fp16 { "F16" } else { "F32" };
        let o_thr = push_tensor(&thr, false);
        let o_wenc = push_tensor(&w_enc, fp16);
        let o_benc = push_tensor(&b_enc, fp16);
        let o_wdec = push_tensor(&w_dec, fp16);
        let o_bdec = push_tensor(&b_dec, fp16);

        let header = format!(
            concat!(
                "{{\"__metadata__\":{{\"run_id\":\"synth\",\"encoder_name\":\"test\",\"top_k\":\"2\"}},",
                "\"running_threshold\":{{\"dtype\":\"F32\",\"shape\":[1],\"data_offsets\":[{},{}]}},",
                "\"W_enc\":{{\"dtype\":\"{}\",\"shape\":[4,6],\"data_offsets\":[{},{}]}},",
                "\"b_enc\":{{\"dtype\":\"{}\",\"shape\":[6],\"data_offsets\":[{},{}]}},",
                "\"W_dec\":{{\"dtype\":\"{}\",\"shape\":[6,4],\"data_offsets\":[{},{}]}},",
                "\"b_dec\":{{\"dtype\":\"{}\",\"shape\":[4],\"data_offsets\":[{},{}]}}}}",
            ),
            o_thr.0,
            o_thr.1,
            dtype,
            o_wenc.0,
            o_wenc.1,
            dtype,
            o_benc.0,
            o_benc.1,
            dtype,
            o_wdec.0,
            o_wdec.1,
            dtype,
            o_bdec.0,
            o_bdec.1,
        );

        let mut out = Vec::new();
        out.extend_from_slice(&(header.len() as u64).to_le_bytes());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn synthetic_safetensors_f32_and_f16_roundtrip_and_steer() {
        for fp16 in [false, true] {
            let bytes = build_synthetic_safetensors(fp16);
            let sae = BatchTopKSae::from_safetensors_bytes(&bytes).expect("parse synthetic sae");
            assert_eq!(sae.act_size, 4);
            assert_eq!(sae.dict_size, 6);
            assert_eq!(sae.top_k, 2);
            assert_eq!(sae.run_id, "synth");

            let x_raw = [1.0_f32, 0.4, -0.6, -0.8];
            let out = sae.forward_topk(&x_raw, Some(2)).expect("forward_topk");
            assert_eq!(out.x_hat.len(), 4);
            let norm: f32 = out.x_hat.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-5);
            assert_eq!(out.active_atoms.len(), 2);
            assert_eq!(out.active_atoms[0].0, 0);

            let jr = sae
                .forward_jumprelu(&x_raw, Some(0.25))
                .expect("forward_jumprelu");
            assert!(!jr.active_atoms.is_empty());

            // Concept slider steering: boost atom 3 strongly -> steered embedding shifts toward dim 3.
            let steered = sae
                .steer_sparse_concepts(&x_raw, &[(3, 2.0)], Some(2))
                .expect("steer_sparse_concepts");
            let s_norm: f32 = steered
                .steered_embedding
                .iter()
                .map(|v| v * v)
                .sum::<f32>()
                .sqrt();
            assert!((s_norm - 1.0).abs() < 1e-5);
            assert!(steered.steered_embedding[3] > out.x_hat[3] + 0.5);
        }
    }

    #[test]
    fn synthetic_rnpj0001_projector_roundtrip() {
        let mut buf = Vec::new();
        buf.extend_from_slice(PROJECTOR_MAGIC);
        buf.extend_from_slice(&PROJECTOR_SCHEMA_VERSION.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());

        let push = |out: &mut Vec<u8>, name: &str, shape: &[u32], vals: &[f32]| {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.push(shape.len() as u8);
            for &d in shape {
                out.extend_from_slice(&d.to_le_bytes());
            }
            out.push(0u8); // f32
            out.extend_from_slice(&((vals.len() * 4) as u32).to_le_bytes());
            for &v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        };

        push(&mut buf, "input_mean", &[3], &[0.0, 0.0, 0.0]);
        push(&mut buf, "input_std", &[3], &[1.0, 1.0, 1.0]);
        push(
            &mut buf,
            "proj.weight",
            &[4, 3],
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0],
        );
        push(&mut buf, "proj.bias", &[4], &[0.0, 0.0, 0.0, 0.0]);

        let proj = SemanticToneClapProjector::from_bytes(&buf, None).expect("parse RNPJ0001");
        assert_eq!(proj.input_dim, 3);
        assert_eq!(proj.output_dim, 4);
        let y = proj.project(&[1.0, 2.0, 3.0]).expect("project");
        assert_eq!(y.len(), 4);
        let norm: f32 = y.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
    }

    #[test]
    fn json_parser_bounds_nesting_depth() {
        let deep = format!(
            "{}0{}",
            "[".repeat(MAX_JSON_DEPTH + 2),
            "]".repeat(MAX_JSON_DEPTH + 2)
        );
        assert!(parse_json_value(&deep).is_err());
    }

    #[test]
    fn projector_rejects_partial_layer_norm() {
        let mut buf = Vec::new();
        buf.extend_from_slice(PROJECTOR_MAGIC);
        buf.extend_from_slice(&PROJECTOR_SCHEMA_VERSION.to_le_bytes());
        buf.extend_from_slice(&7u32.to_le_bytes());

        let push = |out: &mut Vec<u8>, name: &str, shape: &[u32], vals: &[f32]| {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.push(shape.len() as u8);
            for &d in shape {
                out.extend_from_slice(&d.to_le_bytes());
            }
            out.push(0u8);
            out.extend_from_slice(&((vals.len() * 4) as u32).to_le_bytes());
            for &v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        };

        push(&mut buf, "input_mean", &[2], &[0.0, 0.0]);
        push(&mut buf, "input_std", &[2], &[1.0, 1.0]);
        push(&mut buf, "fc1.weight", &[2, 2], &[1.0, 0.0, 0.0, 1.0]);
        push(&mut buf, "fc1.bias", &[2], &[0.0, 0.0]);
        push(&mut buf, "ln1.weight", &[2], &[1.0, 1.0]); // missing ln1.bias!
        push(&mut buf, "fc2.weight", &[2, 2], &[1.0, 0.0, 0.0, 1.0]);
        push(&mut buf, "fc2.bias", &[2], &[0.0, 0.0]);

        assert!(SemanticToneClapProjector::from_bytes(&buf, None).is_err());
    }

    #[test]
    fn live_batchtopk_sae_safetensors_smoke_if_present() {
        let Ok(dir_str) = env::var("RUNE_SEMANTIC_TONE_SAE_DIR") else {
            return;
        };
        let root = Path::new(&dir_str);

        for fname in [
            "semantic_tone_sae_htsat_fp16.safetensors",
            "semantic_tone_sae_music_fp16.safetensors",
        ] {
            let path = root.join(fname);
            if !path.exists() {
                continue;
            }
            let sae = BatchTopKSae::load_from_safetensors(&path)
                .unwrap_or_else(|e| panic!("Failed to load {fname}: {e}"));
            assert_eq!(sae.act_size, 512);
            assert_eq!(sae.dict_size, 4096);
            assert_eq!(sae.top_k, 10);

            let x_raw: Vec<f32> = (0..512).map(|i| ((i as f32) * 0.13).sin()).collect();
            let out = sae.forward_topk(&x_raw, None).expect("live forward_topk");
            assert_eq!(out.x_hat.len(), 512);
            assert!(!out.active_atoms.is_empty());
            assert!(out.active_atoms.len() <= 10);
            let cos: f32 = out
                .x_hat
                .iter()
                .zip(out.x_norm.iter())
                .map(|(a, b)| a * b)
                .sum();
            assert!(cos.is_finite() && cos > 0.0, "unexpected low cos={cos}");

            let top_atom = out.active_atoms[0].0;
            let steered = sae
                .steer_sparse_concepts(&x_raw, &[(top_atom, 0.25)], None)
                .expect("live steer");
            assert_eq!(steered.steered_embedding.len(), 512);
            let s_norm: f32 = steered
                .steered_embedding
                .iter()
                .map(|v| v * v)
                .sum::<f32>()
                .sqrt();
            assert!((s_norm - 1.0).abs() < 1e-4);
        }
    }

    fn build_synthetic_rnpj0001_projector() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(PROJECTOR_MAGIC);
        buf.extend_from_slice(&PROJECTOR_SCHEMA_VERSION.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());

        let push = |out: &mut Vec<u8>, name: &str, shape: &[u32], vals: &[f32]| {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.push(shape.len() as u8);
            for &d in shape {
                out.extend_from_slice(&d.to_le_bytes());
            }
            out.push(0u8); // f32
            out.extend_from_slice(&((vals.len() * 4) as u32).to_le_bytes());
            for &v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        };

        push(&mut buf, "input_mean", &[3], &[0.0, 0.0, 0.0]);
        push(&mut buf, "input_std", &[3], &[1.0, 1.0, 1.0]);
        push(
            &mut buf,
            "proj.weight",
            &[4, 3],
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0],
        );
        push(&mut buf, "proj.bias", &[4], &[0.0, 0.0, 0.0, 0.0]);
        buf
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum BundledValidationOutcome {
        BothValidated,
        ProjectorOnlyValidated,
        SaeOnlyValidated,
        BothLfsPointersSkipped,
    }

    struct BundledWeightExpectations {
        projector_input_dim: usize,
        embedding_dim: usize,
        sae_dict_size: usize,
        sae_top_k: usize,
    }

    fn validate_bundled_projector_and_sae(
        proj_path: &Path,
        sae_path: &Path,
        expected: &BundledWeightExpectations,
    ) -> Result<BundledValidationOutcome, SaeError> {
        let proj_bytes = fs::read(proj_path).map_err(|e| SaeError::Io(e.to_string()))?;
        let sae_bytes = fs::read(sae_path).map_err(|e| SaeError::Io(e.to_string()))?;
        let proj_is_pointer = crate::model::is_git_lfs_pointer(&proj_bytes);
        let sae_is_pointer = crate::model::is_git_lfs_pointer(&sae_bytes);

        if proj_is_pointer && sae_is_pointer {
            return Ok(BundledValidationOutcome::BothLfsPointersSkipped);
        }

        let projected_emb = if !proj_is_pointer {
            let projector = SemanticToneClapProjector::load_from_file(proj_path, true)?;
            if projector.input_dim() != expected.projector_input_dim
                || projector.output_dim() != expected.embedding_dim
            {
                return Err(SaeError::ShapeMismatch(format!(
                    "Unexpected projector dims ({} -> {}), expected ({} -> {})",
                    projector.input_dim(),
                    projector.output_dim(),
                    expected.projector_input_dim,
                    expected.embedding_dim
                )));
            }
            let feat: Vec<f32> = (0..expected.projector_input_dim)
                .map(|i| ((i as f32) * 0.07).cos())
                .collect();
            let emb = projector.project(&feat)?;
            if emb.len() != expected.embedding_dim {
                return Err(SaeError::ShapeMismatch(format!(
                    "Projected embedding len {} != {}",
                    emb.len(),
                    expected.embedding_dim
                )));
            }
            let emb_norm: f32 = emb.iter().map(|v| v * v).sum::<f32>().sqrt();
            if (emb_norm - 1.0).abs() >= 1e-4 {
                return Err(SaeError::InvalidFormat(format!(
                    "Projected embedding is not unit-normalized: norm={emb_norm}"
                )));
            }
            Some(emb)
        } else {
            eprintln!(
                "Skipping projector validation: '{}' is an unresolved Git LFS pointer",
                proj_path.display()
            );
            None
        };

        if !sae_is_pointer {
            SemanticToneClapProjector::verify_paired_sae_bytes(proj_path, &sae_bytes)?;
            let sae = BatchTopKSae::load_from_safetensors(sae_path)?;
            if sae.act_size() != expected.embedding_dim
                || sae.dict_size() != expected.sae_dict_size
                || sae.top_k != expected.sae_top_k
            {
                return Err(SaeError::ShapeMismatch(format!(
                    "Unexpected SAE config (act={}, dict={}, top_k={}), expected ({}, {}, {})",
                    sae.act_size(),
                    sae.dict_size(),
                    sae.top_k,
                    expected.embedding_dim,
                    expected.sae_dict_size,
                    expected.sae_top_k
                )));
            }

            let sae_input = projected_emb.unwrap_or_else(|| {
                (0..expected.embedding_dim)
                    .map(|i| ((i as f32) * 0.13 + 0.5).cos())
                    .collect()
            });
            let out = sae.forward_topk(&sae_input, None)?;
            if out.x_hat.len() != expected.embedding_dim
                || out.active_atoms.is_empty()
                || out.active_atoms.len() > expected.sae_top_k
            {
                return Err(SaeError::InvalidFormat(format!(
                    "Unexpected SAE forward_topk output: x_hat_len={}, active_atoms={}",
                    out.x_hat.len(),
                    out.active_atoms.len()
                )));
            }

            let top_atom = out.active_atoms[0].0;
            let steered = sae.steer_sparse_concepts(&sae_input, &[(top_atom, 0.25)], None)?;
            if steered.steered_embedding.len() != expected.embedding_dim {
                return Err(SaeError::ShapeMismatch(format!(
                    "Steered embedding len {} != {}",
                    steered.steered_embedding.len(),
                    expected.embedding_dim
                )));
            }
            let s_norm: f32 = steered
                .steered_embedding
                .iter()
                .map(|v| v * v)
                .sum::<f32>()
                .sqrt();
            if (s_norm - 1.0).abs() >= 1e-4 {
                return Err(SaeError::InvalidFormat(format!(
                    "Steered embedding is not unit-normalized: norm={s_norm}"
                )));
            }
        } else {
            eprintln!(
                "Skipping SAE validation: '{}' is an unresolved Git LFS pointer",
                sae_path.display()
            );
        }

        Ok(match (proj_is_pointer, sae_is_pointer) {
            (false, false) => BundledValidationOutcome::BothValidated,
            (false, true) => BundledValidationOutcome::ProjectorOnlyValidated,
            (true, false) => BundledValidationOutcome::SaeOnlyValidated,
            (true, true) => BundledValidationOutcome::BothLfsPointersSkipped,
        })
    }

    fn make_temp_test_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "rune_semantic_tone_sae_test_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn synthetic_lfs_pointer(sha256: &str, size: usize) -> Vec<u8> {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{sha256}\nsize {size}\n")
            .into_bytes()
    }

    #[test]
    fn bundled_projector_and_sae_smoke_skips_git_lfs_pointer() {
        let weights_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("weights");
        let proj_path = weights_dir.join("semantic_tone_clap_projector.bin");
        let sae_path = weights_dir.join("semantic_tone_sae_htsat_fp16.safetensors");
        assert!(
            proj_path.exists() && sae_path.exists(),
            "Bundled projector and SAE weight files must exist in semantic-tone/weights/"
        );

        let expected = BundledWeightExpectations {
            projector_input_dim: 285,
            embedding_dim: 512,
            sae_dict_size: 4096,
            sae_top_k: 10,
        };
        let outcome = validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
            .expect("bundled projector and SAE validation must succeed");
        assert!(matches!(
            outcome,
            BundledValidationOutcome::BothValidated
                | BundledValidationOutcome::ProjectorOnlyValidated
                | BundledValidationOutcome::SaeOnlyValidated
                | BundledValidationOutcome::BothLfsPointersSkipped
        ));
    }

    #[test]
    fn projector_load_from_file_requires_sidecar_when_verify_checksum_true() {
        let dir = make_temp_test_dir("missing_sidecar");
        let proj_path = dir.join("projector.bin");
        fs::write(&proj_path, build_synthetic_rnpj0001_projector()).expect("write projector");

        let err = SemanticToneClapProjector::load_from_file(&proj_path, true)
            .expect_err("missing .meta.json must fail when verify_checksum is true");
        assert!(
            matches!(err, SaeError::Io(_)),
            "expected SaeError::Io, got {err:?}"
        );

        let ok = SemanticToneClapProjector::load_from_file(&proj_path, false)
            .expect("verify_checksum == false must load without sidecar");
        assert_eq!(ok.input_dim(), 3);
        assert_eq!(ok.output_dim(), 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn projector_load_from_file_rejects_missing_or_invalid_sha256_in_sidecar() {
        let dir = make_temp_test_dir("invalid_sidecar_sha");
        let proj_bytes = build_synthetic_rnpj0001_projector();
        let proj_sha = sha256_hex(&proj_bytes);
        let proj_path = dir.join("projector.bin");
        let meta_path = meta_path_for(&proj_path);
        fs::write(&proj_path, &proj_bytes).expect("write projector");

        // Missing sha256 field
        fs::write(&meta_path, r#"{"schema_version": 1}"#).expect("write meta without sha256");
        let err_missing = SemanticToneClapProjector::load_from_file(&proj_path, true)
            .expect_err("missing sha256 field must fail");
        assert!(
            matches!(err_missing, SaeError::InvalidFormat(_)),
            "expected SaeError::InvalidFormat, got {err_missing:?}"
        );

        // Non-hex / wrong-length sha256 field
        fs::write(&meta_path, r#"{"sha256": "not-a-valid-sha256"}"#).expect("write bad sha256");
        let err_invalid = SemanticToneClapProjector::load_from_file(&proj_path, true)
            .expect_err("invalid sha256 digest must fail");
        assert!(
            matches!(err_invalid, SaeError::InvalidFormat(_)),
            "expected SaeError::InvalidFormat, got {err_invalid:?}"
        );

        // Valid 64-hex digest that does not match payload
        let wrong_sha = "0".repeat(64);
        fs::write(&meta_path, format!(r#"{{"sha256": "{wrong_sha}"}}"#))
            .expect("write mismatched sha256");
        let err_mismatch = SemanticToneClapProjector::load_from_file(&proj_path, true)
            .expect_err("mismatched sha256 digest must fail");
        assert!(
            matches!(err_mismatch, SaeError::ChecksumMismatch { .. }),
            "expected SaeError::ChecksumMismatch, got {err_mismatch:?}"
        );

        // verify_checksum == false remains unaffected even with bad sidecar
        SemanticToneClapProjector::load_from_file(&proj_path, false)
            .expect("verify_checksum == false must ignore bad sidecar");

        // Valid matching sha256 succeeds
        fs::write(&meta_path, format!(r#"{{"sha256": "{proj_sha}"}}"#))
            .expect("write matching sha256");
        let loaded = SemanticToneClapProjector::load_from_file(&proj_path, true)
            .expect("matching sha256 must succeed");
        assert_eq!(loaded.sha256, proj_sha);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_validation_rejects_mismatched_paired_sae_sha256() {
        let dir = make_temp_test_dir("mismatched_sae_sha");
        let proj_bytes = build_synthetic_rnpj0001_projector();
        let sae_bytes = build_synthetic_safetensors(true);
        let proj_sha = sha256_hex(&proj_bytes);
        let wrong_sae_sha = "f".repeat(64);

        let proj_path = dir.join("projector.bin");
        let meta_path = meta_path_for(&proj_path);
        let sae_path = dir.join("sae.safetensors");
        fs::write(&proj_path, &proj_bytes).expect("write projector");
        fs::write(&sae_path, &sae_bytes).expect("write sae");
        fs::write(
            &meta_path,
            format!(r#"{{"sha256": "{proj_sha}", "paired_sae_sha256": "{wrong_sae_sha}"}}"#),
        )
        .expect("write meta");

        let expected = BundledWeightExpectations {
            projector_input_dim: 3,
            embedding_dim: 4,
            sae_dict_size: 6,
            sae_top_k: 2,
        };
        let err = validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
            .expect_err("mismatched paired_sae_sha256 must fail validation");
        assert!(
            matches!(err, SaeError::ChecksumMismatch { .. }),
            "expected SaeError::ChecksumMismatch, got {err:?}"
        );

        // Missing paired_sae_sha256 must also fail
        fs::write(&meta_path, format!(r#"{{"sha256": "{proj_sha}"}}"#))
            .expect("write meta without paired_sae_sha256");
        let err_missing = validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
            .expect_err("missing paired_sae_sha256 must fail validation");
        assert!(
            matches!(err_missing, SaeError::InvalidFormat(_)),
            "expected SaeError::InvalidFormat, got {err_missing:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_validation_all_four_lfs_materialization_states() {
        let dir = make_temp_test_dir("lfs_states");
        let proj_bytes = build_synthetic_rnpj0001_projector();
        let sae_bytes = build_synthetic_safetensors(true);
        let proj_sha = sha256_hex(&proj_bytes);
        let sae_sha = sha256_hex(&sae_bytes);
        let proj_pointer = synthetic_lfs_pointer(&proj_sha, proj_bytes.len());
        let sae_pointer = synthetic_lfs_pointer(&sae_sha, sae_bytes.len());

        let proj_path = dir.join("projector.bin");
        let meta_path = meta_path_for(&proj_path);
        let sae_path = dir.join("sae.safetensors");
        let valid_meta = format!(r#"{{"sha256": "{proj_sha}", "paired_sae_sha256": "{sae_sha}"}}"#);
        fs::write(&meta_path, &valid_meta).expect("write valid meta");

        let expected = BundledWeightExpectations {
            projector_input_dim: 3,
            embedding_dim: 4,
            sae_dict_size: 6,
            sae_top_k: 2,
        };

        // 1. Both materialized
        fs::write(&proj_path, &proj_bytes).expect("write proj");
        fs::write(&sae_path, &sae_bytes).expect("write sae");
        assert_eq!(
            validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
                .expect("both materialized must pass"),
            BundledValidationOutcome::BothValidated
        );

        // 2. Only projector materialized (SAE is LFS pointer)
        fs::write(&proj_path, &proj_bytes).expect("write proj");
        fs::write(&sae_path, &sae_pointer).expect("write sae pointer");
        assert_eq!(
            validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
                .expect("projector-only materialized must validate projector"),
            BundledValidationOutcome::ProjectorOnlyValidated
        );

        // Corrupt projector checksum while SAE is pointer -> must still fail!
        let mut corrupt_proj = proj_bytes.clone();
        *corrupt_proj.last_mut().expect("non-empty proj") ^= 0xFF;
        fs::write(&proj_path, &corrupt_proj).expect("write corrupt proj");
        let err_corrupt_proj = validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
            .expect_err("corrupt materialized projector must fail even when SAE is pointer");
        assert!(matches!(
            err_corrupt_proj,
            SaeError::ChecksumMismatch { .. }
        ));

        // 3. Only SAE materialized (projector is LFS pointer)
        fs::write(&proj_path, &proj_pointer).expect("write proj pointer");
        fs::write(&sae_path, &sae_bytes).expect("write sae");
        assert_eq!(
            validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
                .expect("sae-only materialized must validate SAE"),
            BundledValidationOutcome::SaeOnlyValidated
        );

        // Mismatched paired_sae_sha256 while projector is pointer -> must still fail!
        let wrong_sae_sha = "a".repeat(64);
        fs::write(
            &meta_path,
            format!(r#"{{"sha256": "{proj_sha}", "paired_sae_sha256": "{wrong_sae_sha}"}}"#),
        )
        .expect("write mismatched sae meta");
        let err_bad_sae = validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
            .expect_err("mismatched SAE must fail even when projector is pointer");
        assert!(matches!(err_bad_sae, SaeError::ChecksumMismatch { .. }));

        // 4. Both are LFS pointers (lfs: false CI checkout)
        fs::write(&meta_path, &valid_meta).expect("restore valid meta");
        fs::write(&proj_path, &proj_pointer).expect("write proj pointer");
        fs::write(&sae_path, &sae_pointer).expect("write sae pointer");
        assert_eq!(
            validate_bundled_projector_and_sae(&proj_path, &sae_path, &expected)
                .expect("both pointers must skip cleanly"),
            BundledValidationOutcome::BothLfsPointersSkipped
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
