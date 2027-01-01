//! Universal macOS releases keep one copy of the large scene assets in the signed
//! app bundle. Standalone builds still work without a resource directory.

#[cfg(rune_macos_shared_resources)]
fn read_asset(name: &str) -> Option<Vec<u8>> {
    let exe = std::env::current_exe().ok()?;
    let path = exe
        .parent()?
        .parent()?
        .join("Resources/visualizer")
        .join(name);
    std::fs::read(&path)
        .map_err(|err| log::warn!("Cannot load {}: {err}", path.display()))
        .ok()
}

// Only literal paths are accepted. Each file is loaded at most once, on first use.
macro_rules! asset {
    ($name:literal, $source:expr) => {{
        #[cfg(rune_macos_shared_resources)]
        {
            static BYTES: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
            BYTES.get_or_init(|| read_asset($name)).as_deref()
        }
        #[cfg(not(rune_macos_shared_resources))]
        {
            Some(include_bytes!($source) as &'static [u8])
        }
    }};
}

/// Returns the built-in texture with this relative path, if available.
pub fn builtin_texture(path: &str) -> Option<&'static [u8]> {
    macro_rules! textures {
        ($($name:literal),+ $(,)?) => {
            match path {
                $($name => asset!($name, concat!("../../assets/visualizer/", $name)),)+
                _ => None,
            }
        };
    }
    textures!(
        "growth/surface.png",
        "growth/surface_tone.png",
        "crt_wall/plastic.png",
        "crt_wall/plastic_tone.png",
        "emoji_tunnel/emoji.webp",
        "emoji_tunnel/emoji_sdf.webp",
        "emoji_tunnel/crests.png",
        "neon_street/glyphs.png",
        "neon_street/glyphs_a.png",
        "noise.png",
    )
}

/// Fusion Pixel Font 12px, packed by the Pixel City font tool.
pub(crate) fn pixel_font() -> Option<&'static [u8]> {
    asset!(
        "fusion-pixel-12px-ja.bin",
        "scene/builtin_states/pixel_city/font/fusion-pixel-12px-ja.bin"
    )
}
