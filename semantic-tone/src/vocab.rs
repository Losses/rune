//! Single-source-of-truth Semantic Tone vocabulary loader (`semantic_tone_vocab.json`).
//!
//! Embeds the default `semantic-tone/weights/semantic_tone_vocab.json` via `include_str!`
//! (parsed once via `OnceLock`) and supports loading a sibling vocabulary file alongside
//! custom model weights.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// A `(optional_kind, tag_term)` reference used by [`LEGACY_V1_TAG_ALIASES`].
pub type TagAliasRef = (Option<&'static str>, &'static str);

/// Static deterministic query-time alias table mapping legacy V1 tag references
/// `(optional_kind, legacy_term)` to canonical `(optional_kind, canonical_term)`.
///
/// Only strictly equivalent V1 terms are included (never guessed mappings for
/// deleted stock-music tags, and never merging `drama` with `dramatic`).
pub const LEGACY_V1_TAG_ALIASES: &[(TagAliasRef, TagAliasRef)] = &[
    // Cross-namespace & exact V1 -> V2 canonical equivalents
    ((Some("mood"), "movie"), (Some("mood"), "film")),
    ((None, "movie"), (None, "film")),
    ((Some("mood"), "ambiental"), (Some("genre"), "ambient")),
    ((None, "ambiental"), (None, "ambient")),
    ((Some("mood"), "game"), (Some("genre"), "game")),
    // Pure hyphenated spelling variants
    ((None, "hip-hop"), (None, "hip_hop")),
    ((None, "lo-fi"), (None, "lo_fi")),
    ((None, "trip-hop"), (None, "trip_hop")),
    ((None, "post-rock"), (None, "post_rock")),
    ((None, "math-rock"), (None, "math_rock")),
    ((None, "avant-garde"), (None, "avant_garde")),
    ((None, "drum-and-bass"), (None, "drum_and_bass")),
    ((None, "bossa-nova"), (None, "bossa_nova")),
    ((None, "new-age"), (None, "new_age")),
    ((None, "acid-jazz"), (None, "acid_jazz")),
    ((None, "dark-ambient"), (None, "dark_ambient")),
    ((None, "easy-listening"), (None, "easy_listening")),
    ((None, "singer-songwriter"), (None, "singer_songwriter")),
];

/// Deterministically resolve a legacy V1 tag query `(term, kind)` via `LEGACY_V1_TAG_ALIASES`.
///
/// Returns `Some((canonical_kind, canonical_term))` when an exact deterministic alias exists,
/// or `None` otherwise. Never rewrites saved queries and never guesses mappings for deleted
/// stock-music tags.
pub fn resolve_legacy_tag_alias(
    term: &str,
    kind: Option<&str>,
) -> Option<(Option<&'static str>, &'static str)> {
    let lower_term = term.trim().to_lowercase();
    let lower_kind = kind.map(|k| k.trim().to_lowercase());
    let kind_ref = lower_kind.as_deref();

    if let Some(k) = kind_ref
        && let Some(&(_, (dst_kind, dst_term))) = LEGACY_V1_TAG_ALIASES
            .iter()
            .find(|&&((src_k, src_t), _)| src_k == Some(k) && src_t == lower_term)
    {
        return Some((dst_kind, dst_term));
    }

    if let Some(&(_, (dst_kind, dst_term))) = LEGACY_V1_TAG_ALIASES
        .iter()
        .find(|&&((src_k, src_t), _)| src_k.is_none() && src_t == lower_term)
    {
        let resolved_kind = dst_kind.or(match kind_ref {
            Some("mood") => Some("mood"),
            Some("genre") => Some("genre"),
            Some("instrument") => Some("instrument"),
            _ => None,
        });
        return Some((resolved_kind, dst_term));
    }

    None
}

/// Canonical vocabulary for Semantic Tone channels, moods, genres, and instruments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticToneVocab {
    pub channels: Vec<String>,
    pub moods: Vec<String>,
    pub genres: Vec<String>,
    pub instruments: Vec<String>,
}

const DEFAULT_VOCAB_JSON: &str = include_str!("../weights/semantic_tone_vocab.json");
static DEFAULT_VOCAB: OnceLock<SemanticToneVocab> = OnceLock::new();

/// Return the process-wide embedded default `SemanticToneVocab`.
pub fn default_vocab() -> &'static SemanticToneVocab {
    DEFAULT_VOCAB.get_or_init(|| {
        SemanticToneVocab::from_json_str(DEFAULT_VOCAB_JSON)
            .expect("Embedded semantic_tone_vocab.json must be valid")
    })
}

impl SemanticToneVocab {
    /// Parse a `semantic_tone_vocab.json` payload using zero external dependencies.
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        let channels = extract_string_array(json, "semantic_tone_channel_slugs")
            .or_else(|| extract_string_array(json, "semantic_tone_channels_13"))
            .ok_or_else(|| "Missing semantic_tone_channel_slugs array".to_owned())?;
        let moods = extract_string_array(json, "mtg_59")
            .or_else(|| extract_string_array(json, "mood_tags_59"))
            .or_else(|| extract_string_array(json, "moods"))
            .ok_or_else(|| "Missing mtg_59 / mood_tags_59 / moods array".to_owned())?;
        let genres = extract_string_array(json, "genres_64")
            .or_else(|| extract_string_array(json, "genres"))
            .ok_or_else(|| "Missing genres_64 / genres array".to_owned())?;
        let instruments = extract_string_array(json, "instruments_32")
            .or_else(|| extract_string_array(json, "instruments"))
            .ok_or_else(|| "Missing instruments_32 / instruments array".to_owned())?;

        Ok(Self {
            channels,
            moods,
            genres,
            instruments,
        })
    }

    /// Load a vocabulary JSON file from disk.
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, String> {
        let text = fs::read_to_string(path.as_ref()).map_err(|e| e.to_string())?;
        Self::from_json_str(&text)
    }

    /// Resolve a sibling `semantic_tone_vocab.json` (or `vocab.json`) next to `model_path`,
    /// falling back to the embedded default vocabulary if no sibling file is present.
    pub fn load_for_model<P: AsRef<Path>>(model_path: P) -> Result<Self, String> {
        if let Some(dir) = model_path.as_ref().parent() {
            for candidate in ["semantic_tone_vocab.json", "vocab.json"] {
                let p = dir.join(candidate);
                if p.is_file() {
                    return Self::load_from_file(p);
                }
            }
        }
        Ok(default_vocab().clone())
    }

    /// Look up an instrument tag's slot index by name (case-insensitive).
    pub fn instrument_index(&self, name: &str) -> Option<usize> {
        self.instruments
            .iter()
            .position(|t| t.eq_ignore_ascii_case(name))
    }

    /// Resolve a legacy V1 tag alias using `LEGACY_V1_TAG_ALIASES`.
    pub fn resolve_legacy_tag_alias(
        term: &str,
        kind: Option<&str>,
    ) -> Option<(Option<&'static str>, &'static str)> {
        resolve_legacy_tag_alias(term, kind)
    }
}

fn extract_string_array(json: &str, key: &str) -> Option<Vec<String>> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let mut bytes = after_colon.as_bytes();
    if bytes.first().copied() != Some(b'[') {
        return None;
    }
    bytes = &bytes[1..];

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b']' {
            return Some(out);
        }
        if bytes[i] != b'"' {
            return None;
        }
        i += 1;
        let mut raw = Vec::new();
        while i < bytes.len() {
            let b = bytes[i];
            i += 1;
            if b == b'"' {
                out.push(String::from_utf8(raw).ok()?);
                break;
            }
            if b == b'\\' {
                if i >= bytes.len() {
                    return None;
                }
                let esc = bytes[i];
                i += 1;
                match esc {
                    b'"' => raw.push(b'"'),
                    b'\\' => raw.push(b'\\'),
                    b'/' => raw.push(b'/'),
                    b'n' => raw.push(b'\n'),
                    b'r' => raw.push(b'\r'),
                    b't' => raw.push(b'\t'),
                    other => raw.push(other),
                }
            } else {
                raw.push(b);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::SEMANTIC_TONE_CHANNELS;

    #[test]
    fn embedded_vocab_matches_channel_specs_and_exact_head_sizes() {
        let v = default_vocab();
        assert_eq!(v.channels.len(), 13);
        assert_eq!(v.moods.len(), 59);
        assert_eq!(v.genres.len(), 64);
        assert_eq!(v.instruments.len(), 32);

        let spec_slugs: Vec<&str> = SEMANTIC_TONE_CHANNELS.iter().map(|c| c.slug).collect();
        let vocab_slugs: Vec<&str> = v.channels.iter().map(String::as_str).collect();
        assert_eq!(
            vocab_slugs, spec_slugs,
            "semantic_tone_channel_slugs must align 1:1 with SEMANTIC_TONE_CHANNELS"
        );

        let meta_json = include_str!("../weights/semantic_tone_285d_fp16.meta.json");
        let meta_slugs = extract_string_array(meta_json, "channel_slugs")
            .expect("meta.json must contain channel_slugs");
        let meta_names = extract_string_array(meta_json, "channel_names")
            .expect("meta.json must contain channel_names");
        let meta_names_lower: Vec<String> = meta_names.iter().map(|s| s.to_lowercase()).collect();
        assert_eq!(
            meta_slugs,
            spec_slugs
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
            "meta.json channel_slugs must align 1:1 with SEMANTIC_TONE_CHANNELS"
        );
        assert_eq!(
            meta_names_lower, meta_slugs,
            "meta.json channel_names and channel_slugs must align 1:1"
        );
    }

    #[test]
    fn legacy_v1_tag_aliases_resolve_deterministically_and_never_guess_deleted_tags() {
        assert_eq!(
            resolve_legacy_tag_alias("movie", Some("mood")),
            Some((Some("mood"), "film"))
        );
        assert_eq!(
            resolve_legacy_tag_alias("MOVIE", None),
            Some((None, "film"))
        );
        assert_eq!(
            resolve_legacy_tag_alias("ambiental", Some("mood")),
            Some((Some("genre"), "ambient"))
        );
        assert_eq!(
            resolve_legacy_tag_alias("ambiental", None),
            Some((None, "ambient"))
        );
        assert_eq!(
            resolve_legacy_tag_alias("game", Some("mood")),
            Some((Some("genre"), "game"))
        );
        assert_eq!(resolve_legacy_tag_alias("game", Some("genre")), None);
        assert_eq!(
            resolve_legacy_tag_alias("hip-hop", Some("genre")),
            Some((Some("genre"), "hip_hop"))
        );
        // drama and dramatic remain distinct leaf nodes
        assert_eq!(resolve_legacy_tag_alias("drama", Some("mood")), None);
        assert_eq!(resolve_legacy_tag_alias("dramatic", Some("mood")), None);
        // 6 deleted stock-music tags must never have guessed aliases
        for deleted in [
            "corporate",
            "advertising",
            "commercial",
            "trailer",
            "documentary",
            "background",
        ] {
            assert_eq!(resolve_legacy_tag_alias(deleted, None), None);
            assert_eq!(resolve_legacy_tag_alias(deleted, Some("mood")), None);
        }
    }

    #[test]
    fn instrument_index_finds_vocals_by_name() {
        let v = default_vocab();
        assert_eq!(v.instrument_index("vocals"), Some(0));
        assert_eq!(v.instrument_index("VOCALS"), Some(0));

        let custom = SemanticToneVocab {
            channels: vec![],
            moods: vec![],
            genres: vec![],
            instruments: vec!["piano".into(), "guitar".into(), "vocals".into()],
        };
        assert_eq!(custom.instrument_index("vocals"), Some(2));
        assert_eq!(custom.instrument_index("nonexistent"), None);
    }

    fn extract_dart_string_list(dart: &str, const_name: &str) -> Option<Vec<String>> {
        let needle = format!("const List<String> {const_name} = [");
        let start = dart.find(&needle)? + needle.len();
        let rest = &dart[start..];
        let end = rest.find("];")?;
        let body = &rest[..end];
        let mut out = Vec::new();
        let mut rest_slice = body;
        while let Some(open) = rest_slice.find('\'') {
            let after_open = &rest_slice[open + 1..];
            let close = after_open.find('\'')?;
            out.push(after_open[..close].to_owned());
            rest_slice = &after_open[close + 1..];
        }
        Some(out)
    }

    #[test]
    fn rust_and_flutter_semantic_tag_vocab_are_1_to_1_aligned() {
        let dart_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("lib")
            .join("utils")
            .join("dialogs")
            .join("mix")
            .join("config")
            .join("semantic_tag_vocab.dart");
        if !dart_path.is_file() {
            return;
        }
        let dart_src =
            fs::read_to_string(&dart_path).expect("read Flutter semantic_tag_vocab.dart");

        let dart_moods = extract_dart_string_list(&dart_src, "kSemanticMoodTags")
            .expect("parse kSemanticMoodTags from semantic_tag_vocab.dart");
        let dart_genres = extract_dart_string_list(&dart_src, "kSemanticGenreTags")
            .expect("parse kSemanticGenreTags from semantic_tag_vocab.dart");
        let dart_instruments = extract_dart_string_list(&dart_src, "kSemanticInstrumentTags")
            .expect("parse kSemanticInstrumentTags from semantic_tag_vocab.dart");

        let v = default_vocab();
        assert_eq!(
            dart_moods.len(),
            59,
            "Flutter kSemanticMoodTags must contain exactly 59 moods"
        );
        assert_eq!(
            dart_genres.len(),
            64,
            "Flutter kSemanticGenreTags must contain exactly 64 genres"
        );
        assert_eq!(
            dart_instruments.len(),
            32,
            "Flutter kSemanticInstrumentTags must contain exactly 32 instruments"
        );
        assert_eq!(
            dart_moods, v.moods,
            "Flutter kSemanticMoodTags must match Rust semantic_tone_vocab.json mtg_59 1:1"
        );
        assert_eq!(
            dart_genres, v.genres,
            "Flutter kSemanticGenreTags must match Rust semantic_tone_vocab.json genres_64 1:1"
        );
        assert_eq!(
            dart_instruments, v.instruments,
            "Flutter kSemanticInstrumentTags must match Rust semantic_tone_vocab.json instruments_32 1:1"
        );
    }
}
