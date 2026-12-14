//! Canonical GPU hardware string normalization, vendor detection, and non-GPU filtering.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// GPU hardware vendor category used as canonical prefix, catalog filter, and MIDAS2 feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Qualcomm,
    Arm,
    PowerVr,
    Samsung,
    Other,
}

impl Vendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Amd => "amd",
            Self::Intel => "intel",
            Self::Apple => "apple",
            Self::Qualcomm => "qualcomm",
            Self::Arm => "arm",
            Self::PowerVr => "powervr",
            Self::Samsung => "samsung",
            Self::Other => "other",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "nvidia" => Some(Self::Nvidia),
            "amd" => Some(Self::Amd),
            "intel" => Some(Self::Intel),
            "apple" => Some(Self::Apple),
            "qualcomm" => Some(Self::Qualcomm),
            "arm" => Some(Self::Arm),
            "powervr" => Some(Self::PowerVr),
            "samsung" => Some(Self::Samsung),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    pub fn detect_gpu_type(self, canonical_name: &str) -> &'static str {
        match self {
            Self::Qualcomm => "adreno",
            Self::Apple => "apple",
            Self::Arm => {
                if canonical_name.contains("mali-t") || canonical_name.contains("mali t") {
                    "mali-t"
                } else {
                    "mali"
                }
            }
            Self::Nvidia => "nvidia",
            Self::PowerVr => "powervr",
            Self::Intel => "intel",
            Self::Amd => "amd",
            Self::Samsung => "samsung",
            Self::Other => "other",
        }
    }
}

static ANGLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i).*angle\s*\((.+)\)(?:\s*on\s*vulkan\s*[0-9.]+)?$").expect("valid angle regex")
});
static PAREN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\([^)]*\)").expect("valid paren regex"));
static BRACKET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[^\]]*\]").expect("valid bracket regex"));
static DIRECT3D_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:direct3d|d3d|opengl|vulkan).*$").expect("valid api regex")
});
static GLUED_MODEL_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(geforce|rtx|gtx|gts|gt|gs|rx|hd|uhd|iris|arc|quadro|tesla|titan|firepro|adreno|mali)([0-9])")
        .expect("valid prefix glue regex")
});
static GLUED_RTX_A_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\brtxa([0-9]+)\b").expect("valid rtxa regex"));
static GLUED_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b([0-9]+)(ti|xtx|xt|xtm|super|pro|max|ultra|le|se|gre|mx|m|d|v2)\b")
        .expect("valid suffix glue regex")
});
static GLUED_MALI_MP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(mali[- ][tg][0-9]+)(mp[0-9]+)\b").expect("valid mali mp"));
static MALI_REV_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^r[0-9]+p[0-9]+$").expect("valid mali rev regex"));
static MULTI_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("valid space regex"));
static CPU_OPENCL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\bcpu\b\s*@|\bcore\s*\(?tm\)?\s*i[3579]-|\bxeon\b|\bryzen\b|\bthreadripper\b|\bepyc\b|\bpentium\b|\bceleron\b|\bathlon\b|\bopteron\b|\bfx-[0-9]{4}\b)",
    )
    .expect("valid cpu regex")
});
static GPU_OVERRIDE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:radeon|geforce|rtx|gtx|quadro|tesla|uhd|iris|hd graphics|arc|vega|adreno|mali|powervr|xclipse|apple\s+[am][0-9]|firepro|graphics)",
    )
    .expect("valid gpu token regex")
});
static SOFTWARE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:swiftshader|llvmpipe|softpipe|microsoft basic render|apple software|warp|gdi generic|virgl|svga3d|vmware|virtio|venus)",
    )
    .expect("valid software regex")
});
static SOC_PAREN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^soc:\s*").expect("valid soc regex"));
static AMD_PCI_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:6[0-9a-f]{3}|7[0-9a-f]{3}|15[0-9a-f]{2}|16[0-9a-f]{2}):[0-9a-f]{2}$")
        .expect("valid amd pci id regex")
});
static EXTRACT_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\(([^()]*)\)|\[([^\[\]]*)\])").expect("valid tag extract regex")
});

/// Returns `true` if `raw` denotes a software renderer, pure CPU OpenCL device, or garbage name.
pub fn is_non_gpu_device(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-1" || trimmed.eq_ignore_ascii_case("gl") {
        return true;
    }
    if SOFTWARE_RE.is_match(trimmed) {
        return true;
    }
    if CPU_OPENCL_RE.is_match(trimmed) && !GPU_OVERRIDE_RE.is_match(trimmed) {
        return true;
    }
    if SOC_PAREN_RE.is_match(trimmed) && !GPU_OVERRIDE_RE.is_match(trimmed) {
        return true;
    }
    false
}

/// Returns `true` if `canonical` is a model-less generic bucket rather than a specific GPU.
pub fn is_generic_unidentifiable(canonical: &str) -> bool {
    matches!(
        canonical,
        "intel"
            | "intel arc"
            | "intel uhd"
            | "intel hd"
            | "intel iris"
            | "amd"
            | "amd radeon"
            | "amd radeon hd"
            | "amd radeon rx"
            | "amd radeon r5"
            | "amd radeon r7"
            | "amd radeon r9"
            | "amd unknown"
            | "amd firepro"
            | "nvidia"
            | "nvidia device"
            | "nvidia geforce"
            | "nvidia quadro"
            | "apple"
            | "arm mali"
            | "qualcomm adreno"
            | "powervr"
            | "samsung xclipse"
    )
}

/// Normalizes a raw GPU renderer/device string into `(Vendor, canonical_key)`.
pub fn normalize_gpu_name(raw: &str) -> (Vendor, String) {
    let mut s = raw.trim().to_ascii_lowercase();

    if let Some(caps) = ANGLE_RE.captures(&s)
        && let Some(inner) = caps.get(1)
    {
        s = inner.as_str().to_owned();
    }

    s = s
        .replace("™", " ")
        .replace("®", " ")
        .replace("(tm)", " ")
        .replace("(r)", " ");
    s = s.replace("/pcie/sse2", " ").replace("/sse2", " ");
    s = s.replace("opengl engine", " ");
    s = DIRECT3D_RE.replace(&s, "").into_owned();

    s = preserve_parenthesized_vram(&s);
    let raw_before_strip = s.clone();
    s = PAREN_RE.replace_all(&s, " ").into_owned();
    s = BRACKET_RE.replace_all(&s, " ").into_owned();
    // Drop truncated unclosed parenthesized/bracketed driver tails (e.g. "(polaris10 drm ...").
    if let Some(idx) = s.find('(')
        && idx > 0
    {
        s.truncate(idx);
    }
    if let Some(idx) = s.find('[')
        && idx > 0
    {
        s.truncate(idx);
    }

    let (vendor, canonical) = normalize_cleaned_string(&s);
    if is_generic_unidentifiable(&canonical)
        && let Some(qual) = extract_identifying_qualifier(&raw_before_strip)
    {
        let augmented = format!("{s} {qual}");
        return normalize_cleaned_string(&augmented);
    }
    (vendor, canonical)
}

fn normalize_cleaned_string(raw: &str) -> (Vendor, String) {
    let mut s = raw.to_owned();
    for noise in [
        "x.org",
        "mesa ",
        "open source technology center",
        "imagination technologies",
        "advanced micro devices, inc.",
        "advanced micro devices",
        "ati technologies inc.",
        "nvidia corporation",
        "intel corporation",
        "intel inc.",
        "qualcomm technologies, inc.",
        "apple inc.",
        "laptop gpu",
    ] {
        if noise == "laptop gpu" {
            s = s.replace("laptop gpu", " laptop ");
        } else {
            s = s.replace(noise, " ");
        }
    }

    s = s.replace(['_', ',', ';', '/', '(', ')', '[', ']'], " ");
    s = s.replace('-', " ");

    s = GLUED_RTX_A_RE.replace_all(&s, "rtx a$1").into_owned();
    s = GLUED_MODEL_PREFIX_RE.replace_all(&s, "$1 $2").into_owned();
    s = GLUED_SUFFIX_RE.replace_all(&s, "$1 $2").into_owned();
    s = GLUED_MALI_MP_RE.replace_all(&s, "$1 $2").into_owned();

    s = MULTI_SPACE_RE.replace_all(s.trim(), " ").into_owned();

    let vendor = infer_vendor(&s);
    let canonical = canonicalize_tokens(vendor, &s);
    (vendor, canonical)
}

fn extract_identifying_qualifier(raw: &str) -> Option<String> {
    let mut parts = Vec::new();
    for caps in EXTRACT_TAG_RE.captures_iter(raw) {
        let inner = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        let mut cleaned_tokens = Vec::new();
        for tok in inner.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != ':') {
            if tok.is_empty()
                || matches!(
                    tok,
                    "radv" | "radeonsi" | "aco" | "drm" | "llvm" | "unknown" | "null"
                )
                || tok.starts_with("drm")
            {
                continue;
            }
            cleaned_tokens.push(tok.to_owned());
        }
        if !cleaned_tokens.is_empty() {
            parts.extend(cleaned_tokens);
            break;
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn preserve_parenthesized_vram(s: &str) -> String {
    static VRAM_PAREN_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\(\s*([0-9]{1,2}\s*gb)\s*\)").expect("valid vram regex"));
    VRAM_PAREN_RE
        .replace_all(s, |caps: &regex::Captures<'_>| {
            format!(" {} ", caps[1].replace(' ', ""))
        })
        .into_owned()
}

fn infer_vendor(s: &str) -> Vendor {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    if tokens.iter().any(|t| {
        matches!(
            *t,
            "nvidia"
                | "geforce"
                | "quadro"
                | "tesla"
                | "titan"
                | "rtx"
                | "gtx"
                | "gts"
                | "nvs"
                | "a100"
                | "h100"
                | "h200"
                | "b200"
                | "b300"
                | "gb10"
                | "l40"
                | "l40s"
                | "l4"
                | "l20"
                | "a40"
                | "a30"
                | "a10"
                | "a10g"
                | "a16"
                | "a2"
                | "t4"
                | "v100"
                | "p100"
                | "p40"
                | "k80"
        )
    }) || is_bare_geforce_mobile(&tokens)
    {
        return Vendor::Nvidia;
    }
    if tokens.iter().any(|t| matches!(*t, "adreno" | "qualcomm")) {
        return Vendor::Qualcomm;
    }
    if tokens.iter().any(|t| matches!(*t, "mali")) || s.contains("arm mali") {
        return Vendor::Arm;
    }
    if tokens.iter().any(|t| matches!(*t, "powervr" | "rogue")) {
        return Vendor::PowerVr;
    }
    if tokens.iter().any(|t| matches!(*t, "xclipse")) {
        return Vendor::Samsung;
    }
    if tokens.iter().any(|t| matches!(*t, "apple")) {
        return Vendor::Apple;
    }
    if tokens.iter().any(|t| {
        matches!(
            *t,
            "amd"
                | "ati"
                | "radeon"
                | "firepro"
                | "vega"
                | "raven"
                | "renoir"
                | "navi10"
                | "navi14"
                | "navi21"
                | "turks"
                | "kaveri"
                | "aruba"
                | "barts"
                | "polaris10"
                | "polaris11"
                | "polaris12"
                | "vega10"
                | "vega12"
                | "vega20"
                | "stoney"
                | "carrizo"
                | "mullins"
                | "kabini"
                | "oland"
                | "pitcairn"
                | "tahiti"
                | "hawaii"
                | "tonga"
                | "fiji"
                | "baffin"
                | "bonaire"
                | "hainan"
                | "iceland"
                | "capeverde"
                | "verde"
                | "cayman"
                | "juniper"
                | "cypress"
                | "redwood"
                | "cedar"
                | "sumo"
                | "trinity"
                | "richland"
                | "picasso"
                | "cezanne"
                | "rembrandt"
                | "phoenix"
                | "raphael"
                | "vangogh"
        ) || AMD_PCI_ID_RE.is_match(t)
    }) {
        return Vendor::Amd;
    }
    if tokens
        .iter()
        .any(|t| matches!(*t, "intel" | "uhd" | "iris" | "arc"))
        || s.contains("hd graphics")
    {
        return Vendor::Intel;
    }
    Vendor::Other
}

fn is_bare_geforce_mobile(tokens: &[&str]) -> bool {
    tokens.len() == 2
        && matches!(tokens[0], "820" | "840" | "920" | "930" | "940")
        && matches!(tokens[1], "m" | "mx")
}

fn canonicalize_tokens(vendor: Vendor, s: &str) -> String {
    let mut tokens: Vec<&str> = s
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?')))
        .filter(|t| !t.is_empty())
        .collect();

    tokens.retain(|&t| {
        !matches!(
            t,
            "graphics"
                | "series"
                | "edition"
                | "gpu"
                | "compute"
                | "engine"
                | "adapter"
                | "accelerator"
                | "family"
        )
    });

    let mut deduped: Vec<String> = Vec::with_capacity(tokens.len() + 2);
    for t in tokens {
        if deduped.last().is_some_and(|prev| prev == t) {
            continue;
        }
        deduped.push(t.to_owned());
    }

    match vendor {
        Vendor::Nvidia => {
            if deduped.first().is_some_and(|t| t == "nvidia") {
                deduped.remove(0);
            }
            deduped.retain(|t| t != "nvidia");
            if deduped.len() == 2
                && matches!(deduped[0].as_str(), "820" | "840" | "920" | "930" | "940")
                && matches!(deduped[1].as_str(), "m" | "mx")
            {
                deduped.insert(0, "geforce".to_owned());
            }
            deduped.insert(0, "nvidia".to_owned());
        }
        Vendor::Amd => {
            deduped.retain(|t| t != "amd" && t != "ati");
            if deduped.iter().any(|t| t == "firepro") {
                if deduped.windows(2).any(|w| w[0] == "radeon" && w[1] == "hd") {
                    deduped.retain(|t| t != "radeon" && t != "hd");
                }
                let mut filtered = Vec::with_capacity(deduped.len());
                let mut skip_next_v = false;
                for tok in deduped {
                    if tok == "firegl" {
                        skip_next_v = true;
                        continue;
                    }
                    if skip_next_v && tok == "v" {
                        skip_next_v = false;
                        continue;
                    }
                    skip_next_v = false;
                    filtered.push(tok);
                }
                deduped = filtered;
            }
            deduped.insert(0, "amd".to_owned());
        }
        Vendor::Intel => {
            deduped.retain(|t| t != "intel");
            deduped.insert(0, "intel".to_owned());
        }
        Vendor::Qualcomm => {
            deduped.retain(|t| t != "qualcomm");
            deduped.insert(0, "qualcomm".to_owned());
        }
        Vendor::Arm => {
            deduped.retain(|t| t != "arm");
            deduped.retain(|t| {
                !matches!(t.as_str(), "hexa" | "octa" | "quad" | "dual" | "core")
                    && !MALI_REV_RE.is_match(t)
            });
            deduped.insert(0, "arm".to_owned());
        }
        Vendor::PowerVr => {
            deduped.retain(|t| t != "powervr" && t != "rogue");
            deduped.insert(0, "powervr".to_owned());
        }
        Vendor::Samsung => {
            deduped.retain(|t| t != "samsung");
            deduped.insert(0, "samsung".to_owned());
        }
        Vendor::Apple => {
            deduped.retain(|t| !matches!(t.as_str(), "apple" | "bionic" | "fusion"));
            deduped.insert(0, "apple".to_owned());
        }
        Vendor::Other => {}
    }

    deduped.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_mali_hardware_revision_suffixes() {
        assert_eq!(
            normalize_gpu_name("ARM Mali-G52 MC2 r1p0"),
            (Vendor::Arm, "arm mali g52 mc2".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("arm mali g57 mc2 r0p1"),
            (Vendor::Arm, "arm mali g57 mc2".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("Mali-G52-r0p0"),
            (Vendor::Arm, "arm mali g52".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("ARM Mali-G57 MC3 r0p0"),
            (Vendor::Arm, "arm mali g57 mc3".to_owned())
        );
    }

    #[test]
    fn cleans_stray_parentheses_and_trailing_punctuation() {
        assert_eq!(
            normalize_gpu_name("Collabora Ltd. Zink )"),
            (Vendor::Other, "collabora ltd zink".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("NVIDIA GeForce RTX 4090 )"),
            (Vendor::Nvidia, "nvidia geforce rtx 4090".to_owned())
        );
        assert_eq!(
            normalize_gpu_name(
                "AMD Radeon Pro WX 5100 (POLARIS10, DRM 3.25.0, 3.10.0-957.12.2.el7.x86_64, LLVM 6.0"
            ),
            (Vendor::Amd, "amd radeon pro wx 5100".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("AMD 67EF:C5"),
            (Vendor::Amd, "amd 67ef:c5".to_owned())
        );
    }
}
