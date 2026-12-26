//! Allowlisted Linux browser discovery, trust validation, and launch configuration.
//!
//! Security & compliance invariants:
//! - Automatic scanning NEVER reads user-writable `.desktop` entries or arbitrary `PATH` binaries.
//! - Only allowlisted system paths for DRM-capable Chromium-family and Gecko-family browsers are
//!   considered; Flatpak and Snap sandboxed paths are explicitly rejected.
//! - Candidate executables must resolve via `canonicalize()` to non-world-writable files (and on
//!   Linux, owned by root or under `/nix/store/`).
//! - Explicit override via `RUNE_APPLE_MUSIC_BROWSER` is allowed with a warning log.
//! - Chromium flags NEVER include `--disable-component-update` or `--mute-audio`.
//! - Brave profile preparation enables `brave.widevine_opted_in` in `<profile>/Local State` and
//!   Gecko profile preparation writes `<profile>/user.js`, without ever copying CDM binaries.
//! - Every discovered browser is probed at runtime for live Widevine EME + MSE AAC support before
//!   selection because DRM may be disabled or absent on some installations.

use std::env::consts::ARCH;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result};
use log::warn;
use serde_json::{Map, Value};

use crate::apple_music_desktop::token_store::BrowserFingerprint;

/// Explicit environment variable override for choosing a browser executable.
pub(crate) const BROWSER_OVERRIDE_ENV: &str = "RUNE_APPLE_MUSIC_BROWSER";

/// Warm-up timeout for browsers whose isolated profile may fetch Widevine CDM on first run
/// (Gecko GMP downloads and Brave component updater after opt-in).
pub(crate) const COLD_CDM_WARMUP_TIMEOUT: Duration = Duration::from_secs(45);

/// Supported Linux browser families probed for Widevine EME support at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowserFamily {
    Chrome,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    Chromium,
    Firefox,
    Zen,
    Floorp,
    Waterfox,
    LibreWolf,
}

impl BrowserFamily {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Vivaldi => "vivaldi",
            Self::Opera => "opera",
            Self::Chromium => "chromium",
            Self::Firefox => "firefox",
            Self::Zen => "zen",
            Self::Floorp => "floorp",
            Self::Waterfox => "waterfox",
            Self::LibreWolf => "librewolf",
        }
    }

    pub(crate) fn is_chromium(self) -> bool {
        matches!(
            self,
            Self::Chrome | Self::Edge | Self::Brave | Self::Vivaldi | Self::Opera | Self::Chromium
        )
    }

    /// Whether a cold isolated profile may need extra time to download Widevine CDM automatically.
    pub(crate) fn needs_cold_cdm_warmup(self) -> bool {
        !self.is_chromium() || matches!(self, Self::Brave)
    }
}

/// A validated browser executable ready for launching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredBrowser {
    pub(crate) family: BrowserFamily,
    pub(crate) canonical_path: PathBuf,
    pub(crate) fingerprint: BrowserFingerprint,
}

/// Launch mode for the managed browser process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowserLaunchMode {
    Headless,
    InteractiveAuth,
}

/// Official system install paths scanned automatically (order defines probe preference).
///
/// Note: Opera GX has no official native Linux release; Chromium-family and Gecko-family browsers
/// whose Widevine CDM may be disabled or packaged separately are all verified by the runtime EME
/// probe before use.
const ALLOWLIST_PATHS: &[(BrowserFamily, &str)] = &[
    // Google Chrome (bundled Widevine on amd64 & aarch64).
    (BrowserFamily::Chrome, "/opt/google/chrome/google-chrome"),
    (BrowserFamily::Chrome, "/usr/bin/google-chrome-stable"),
    (BrowserFamily::Chrome, "/usr/bin/google-chrome"),
    (
        BrowserFamily::Chrome,
        "/run/current-system/sw/bin/google-chrome-stable",
    ),
    // Microsoft Edge (bundled Widevine).
    (BrowserFamily::Edge, "/opt/microsoft/msedge/microsoft-edge"),
    (BrowserFamily::Edge, "/usr/bin/microsoft-edge-stable"),
    (BrowserFamily::Edge, "/usr/bin/microsoft-edge"),
    (
        BrowserFamily::Edge,
        "/run/current-system/sw/bin/microsoft-edge-stable",
    ),
    // Brave (Widevine opt-in written to isolated Local State; verified by EME probe).
    (BrowserFamily::Brave, "/opt/brave.com/brave/brave"),
    (BrowserFamily::Brave, "/usr/bin/brave-browser-stable"),
    (BrowserFamily::Brave, "/usr/bin/brave-browser"),
    (BrowserFamily::Brave, "/usr/bin/brave"),
    (BrowserFamily::Brave, "/run/current-system/sw/bin/brave"),
    // Vivaldi (Widevine verified by EME probe).
    (BrowserFamily::Vivaldi, "/opt/vivaldi/vivaldi"),
    (BrowserFamily::Vivaldi, "/usr/bin/vivaldi-stable"),
    (BrowserFamily::Vivaldi, "/usr/bin/vivaldi"),
    (BrowserFamily::Vivaldi, "/run/current-system/sw/bin/vivaldi"),
    // Opera (Widevine verified by EME probe).
    (
        BrowserFamily::Opera,
        "/usr/lib/x86_64-linux-gnu/opera/opera",
    ),
    (BrowserFamily::Opera, "/opt/opera/opera"),
    (BrowserFamily::Opera, "/usr/bin/opera-stable"),
    (BrowserFamily::Opera, "/usr/bin/opera"),
    (BrowserFamily::Opera, "/run/current-system/sw/bin/opera"),
    // Chromium (passes EME probe when distro/package provides Widevine, skipped otherwise).
    (BrowserFamily::Chromium, "/usr/bin/chromium"),
    (BrowserFamily::Chromium, "/usr/bin/chromium-browser"),
    (
        BrowserFamily::Chromium,
        "/run/current-system/sw/bin/chromium",
    ),
    // Mozilla Firefox (Gecko GMP auto-fetches Widevine when EME prefs are enabled).
    (BrowserFamily::Firefox, "/usr/bin/firefox"),
    (BrowserFamily::Firefox, "/usr/bin/firefox-esr"),
    (BrowserFamily::Firefox, "/usr/lib/firefox/firefox"),
    (BrowserFamily::Firefox, "/usr/lib64/firefox/firefox"),
    (BrowserFamily::Firefox, "/opt/firefox/firefox"),
    (BrowserFamily::Firefox, "/run/current-system/sw/bin/firefox"),
    // Zen Browser (Gecko-based).
    (BrowserFamily::Zen, "/usr/bin/zen-browser"),
    (BrowserFamily::Zen, "/usr/bin/zen"),
    (BrowserFamily::Zen, "/opt/zen/zen"),
    (BrowserFamily::Zen, "/run/current-system/sw/bin/zen-browser"),
    (BrowserFamily::Zen, "/run/current-system/sw/bin/zen"),
    // Floorp (Gecko-based).
    (BrowserFamily::Floorp, "/usr/bin/floorp"),
    (BrowserFamily::Floorp, "/opt/floorp/floorp"),
    (BrowserFamily::Floorp, "/run/current-system/sw/bin/floorp"),
    // Waterfox (Gecko-based).
    (BrowserFamily::Waterfox, "/usr/bin/waterfox"),
    (BrowserFamily::Waterfox, "/opt/waterfox/waterfox"),
    (
        BrowserFamily::Waterfox,
        "/run/current-system/sw/bin/waterfox",
    ),
    // LibreWolf (Gecko-based; EME enabled only inside Rune's isolated profile user.js).
    (BrowserFamily::LibreWolf, "/usr/bin/librewolf"),
    (BrowserFamily::LibreWolf, "/usr/lib/librewolf/librewolf"),
    (BrowserFamily::LibreWolf, "/opt/librewolf/librewolf"),
    (
        BrowserFamily::LibreWolf,
        "/run/current-system/sw/bin/librewolf",
    ),
];

/// Returns `true` when `path` lies inside a Flatpak or Snap sandbox (deferred in Phase 1).
pub(crate) fn is_sandboxed_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.starts_with("/var/lib/flatpak")
        || text.starts_with("/snap/")
        || text.contains("/.local/share/flatpak/")
        || text.starts_with("flatpak ")
}

/// Discovers all trusted official browsers matching the allowlist (or the explicit env override).
pub(crate) fn discover_browsers() -> Vec<DiscoveredBrowser> {
    if let Ok(override_path) = std::env::var(BROWSER_OVERRIDE_ENV) {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let path = Path::new(trimmed);
            match validate_explicit_override(path) {
                Ok(browser) => {
                    warn!(
                        "Using custom Apple Music browser override from {BROWSER_OVERRIDE_ENV}: {}",
                        browser.canonical_path.display()
                    );
                    return vec![browser];
                }
                Err(error) => {
                    warn!("{BROWSER_OVERRIDE_ENV} ignored: {error:#}");
                }
            }
        }
    }

    let mut found = Vec::new();
    for &(family, candidate) in ALLOWLIST_PATHS {
        let path = Path::new(candidate);
        if let Some(browser) = validate_allowlisted_path(family, path)
            && !found.iter().any(|existing: &DiscoveredBrowser| {
                existing.canonical_path == browser.canonical_path
            })
        {
            found.push(browser);
        }
    }
    found
}

/// Returns `true` when `path` is a shell wrapper invoking Snap or Flatpak.
pub(crate) fn is_sandbox_wrapper_script(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 1024];
    let Ok(read) = file.take(1024).read(&mut buf) else {
        return false;
    };
    let head = &buf[..read];
    if !head.starts_with(b"#!") {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    text.contains("/snap/")
        || text.contains("snap run")
        || text.contains("/var/lib/flatpak")
        || text.contains("flatpak run")
        || text.contains("exec snap")
}

/// Validates a path from [`ALLOWLIST_PATHS`] against sandbox filters and trust checks.
pub(crate) fn validate_allowlisted_path(
    family: BrowserFamily,
    candidate: &Path,
) -> Option<DiscoveredBrowser> {
    if is_sandboxed_path(candidate) {
        return None;
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if is_sandboxed_path(&canonical) || is_sandbox_wrapper_script(&canonical) {
        return None;
    }
    let meta = fs::metadata(&canonical).ok()?;
    if !meta.is_file() || !is_trusted_executable(&canonical, &meta) {
        return None;
    }
    Some(DiscoveredBrowser {
        family,
        fingerprint: build_fingerprint(family, &canonical, &meta),
        canonical_path: canonical,
    })
}

fn validate_explicit_override(path: &Path) -> Result<DiscoveredBrowser> {
    let canonical = fs::canonicalize(path).context("browser override path does not exist")?;
    let meta = fs::metadata(&canonical).context("read browser override metadata")?;
    if !meta.is_file() || !is_executable(&meta) {
        anyhow::bail!("browser override is not an executable file");
    }
    let family = infer_family_from_path(&canonical);
    Ok(DiscoveredBrowser {
        family,
        fingerprint: build_fingerprint(family, &canonical, &meta),
        canonical_path: canonical,
    })
}

fn infer_family_from_path(path: &Path) -> BrowserFamily {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.contains("librewolf") {
        BrowserFamily::LibreWolf
    } else if name.contains("waterfox") {
        BrowserFamily::Waterfox
    } else if name.contains("floorp") {
        BrowserFamily::Floorp
    } else if name == "zen" || name.starts_with("zen-") || name.contains("zen-browser") {
        BrowserFamily::Zen
    } else if name.contains("firefox") {
        BrowserFamily::Firefox
    } else if name.contains("edge") || name.contains("msedge") {
        BrowserFamily::Edge
    } else if name.contains("brave") {
        BrowserFamily::Brave
    } else if name.contains("vivaldi") {
        BrowserFamily::Vivaldi
    } else if name.contains("opera") {
        BrowserFamily::Opera
    } else if name.contains("chromium") {
        BrowserFamily::Chromium
    } else {
        BrowserFamily::Chrome
    }
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn is_trusted_executable(canonical: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode();
    if mode & 0o111 == 0 {
        return false;
    }
    // Never auto-execute world-writable binaries.
    if mode & 0o002 != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let in_nix_store = canonical.starts_with("/nix/store/");
        if meta.uid() != 0 && !in_nix_store {
            return false;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = canonical;
    true
}

#[cfg(not(unix))]
fn is_trusted_executable(_canonical: &Path, _meta: &fs::Metadata) -> bool {
    true
}

fn build_fingerprint(
    family: BrowserFamily,
    canonical: &Path,
    meta: &fs::Metadata,
) -> BrowserFingerprint {
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    };
    #[cfg(not(unix))]
    let mode = 0;
    BrowserFingerprint {
        browser_id: family.id().to_owned(),
        arch: ARCH.to_owned(),
        canonical_path: canonical.to_string_lossy().into_owned(),
        mtime_secs,
        size: meta.len(),
        mode,
    }
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("create directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("set 0700 mode on {}", dir.display()))?;
    }
    Ok(())
}

/// Enables Brave's Widevine opt-in inside Rune's isolated `<profile>/Local State` without
/// touching the user's personal profile or copying any CDM binaries.
pub(crate) fn prepare_brave_profile(profile_dir: &Path) -> Result<()> {
    ensure_private_dir(profile_dir)?;
    let state_path = profile_dir.join("Local State");
    let mut root: Map<String, Value> = fs::read_to_string(&state_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|val| val.as_object().cloned())
        .unwrap_or_default();
    let brave_entry = root
        .entry("brave".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !brave_entry.is_object() {
        *brave_entry = Value::Object(Map::new());
    }
    if let Some(brave_obj) = brave_entry.as_object_mut() {
        brave_obj.insert("widevine_opted_in".to_owned(), Value::Bool(true));
    }
    let bytes =
        serde_json::to_vec_pretty(&Value::Object(root)).context("serialize Brave Local State")?;
    let tmp_path = profile_dir.join("Local State.tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp_path)
        .context("open Brave Local State temp file")?;
    file.write_all(&bytes)
        .context("write Brave Local State temp file")?;
    file.sync_all()
        .context("sync Brave Local State temp file")?;
    fs::rename(&tmp_path, &state_path).context("replace Brave Local State")?;
    Ok(())
}

/// Writes Gecko EME preferences into `<profile>/user.js` without copying any CDM binaries.
pub(crate) fn prepare_gecko_profile(profile_dir: &Path) -> Result<()> {
    ensure_private_dir(profile_dir)?;
    let prefs_path = profile_dir.join("user.js");
    let contents = "\
user_pref(\"media.eme.enabled\", true);
user_pref(\"media.gmp-widevinecdm.enabled\", true);
user_pref(\"media.gmp-widevinecdm.visible\", true);
user_pref(\"media.gmp-provider.enabled\", true);
user_pref(\"media.autoplay.default\", 0);
user_pref(\"media.hardwaremediakeys.enabled\", false);
";
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&prefs_path).context("open Gecko user.js")?;
    file.write_all(contents.as_bytes())
        .context("write Gecko user.js")?;
    Ok(())
}

/// Builds the launch command for `browser` targeting the `0600` bootstrap `file://` URL.
///
/// Uses a per-family isolated profile subdirectory (`<profile_root>/<family>`) with mode `0700`.
pub(crate) fn build_launch_command(
    browser: &DiscoveredBrowser,
    profile_root: &Path,
    bootstrap_file_url: &str,
    mode: BrowserLaunchMode,
) -> Result<Command> {
    let profile_dir = profile_root.join(browser.family.id());
    ensure_private_dir(&profile_dir)?;
    let mut cmd = Command::new(&browser.canonical_path);
    if browser.family.is_chromium() {
        if browser.family == BrowserFamily::Brave {
            prepare_brave_profile(&profile_dir)?;
        }
        cmd.arg(format!("--user-data-dir={}", profile_dir.display()));
        cmd.arg("--no-first-run");
        cmd.arg("--no-default-browser-check");
        cmd.arg("--autoplay-policy=no-user-gesture-required");
        cmd.arg("--disable-features=HardwareMediaKeyHandling,MediaSessionService");
        cmd.arg("--disable-background-timer-throttling");
        cmd.arg("--disable-renderer-backgrounding");
        match mode {
            BrowserLaunchMode::Headless => {
                cmd.arg("--headless=new");
                cmd.arg(bootstrap_file_url);
            }
            BrowserLaunchMode::InteractiveAuth => {
                cmd.arg(format!("--app={bootstrap_file_url}"));
                cmd.arg("--window-size=480,680");
            }
        }
    } else {
        prepare_gecko_profile(&profile_dir)?;
        cmd.arg("-no-remote");
        cmd.arg("-profile");
        cmd.arg(profile_dir);
        match mode {
            BrowserLaunchMode::Headless => {
                cmd.arg("--headless");
                cmd.arg(bootstrap_file_url);
            }
            BrowserLaunchMode::InteractiveAuth => {
                cmd.arg("--new-window");
                cmd.arg(bootstrap_file_url);
            }
        }
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sandboxed_flatpak_and_snap_paths_are_rejected() {
        assert!(is_sandboxed_path(Path::new(
            "/var/lib/flatpak/exports/bin/com.google.Chrome"
        )));
        assert!(is_sandboxed_path(Path::new("/snap/bin/firefox")));
        assert!(is_sandboxed_path(Path::new(
            "/home/user/.local/share/flatpak/exports/bin/org.mozilla.firefox"
        )));
        assert!(!is_sandboxed_path(Path::new(
            "/opt/google/chrome/google-chrome"
        )));
        assert!(!is_sandboxed_path(Path::new("/usr/bin/firefox")));
    }

    #[cfg(unix)]
    #[test]
    fn world_writable_binary_is_rejected_by_trust_check() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let fake = dir.path().join("google-chrome");
        fs::write(&fake, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(validate_allowlisted_path(BrowserFamily::Chrome, &fake).is_none());
    }

    #[test]
    fn snap_wrapper_script_is_rejected_while_regular_wrapper_passes() {
        let dir = TempDir::new().unwrap();
        let snap_script = dir.path().join("firefox-snap");
        fs::write(&snap_script, b"#!/bin/sh\nexec /snap/bin/firefox \"$@\"\n").unwrap();
        assert!(is_sandbox_wrapper_script(&snap_script));

        let regular_script = dir.path().join("firefox-deb");
        fs::write(
            &regular_script,
            b"#!/bin/sh\nexec /usr/lib/firefox/firefox \"$@\"\n",
        )
        .unwrap();
        assert!(!is_sandbox_wrapper_script(&regular_script));
    }

    #[test]
    fn chromium_args_never_disable_component_update_or_mute_audio() {
        let dir = TempDir::new().unwrap();
        let browser = DiscoveredBrowser {
            family: BrowserFamily::Chrome,
            canonical_path: PathBuf::from("/opt/google/chrome/google-chrome"),
            fingerprint: BrowserFingerprint {
                browser_id: "chrome".to_owned(),
                arch: "x86_64".to_owned(),
                canonical_path: "/opt/google/chrome/google-chrome".to_owned(),
                mtime_secs: 1,
                size: 1,
                mode: 0o100755,
            },
        };
        let cmd = build_launch_command(
            &browser,
            &dir.path().join("profile"),
            "file:///tmp/boot.html",
            BrowserLaunchMode::Headless,
        )
        .unwrap();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a == "--headless=new"));
        assert!(args.iter().any(|a| a.ends_with("/profile/chrome")));
        assert!(!args.iter().any(|a| a.contains("disable-component-update")));
        assert!(!args.iter().any(|a| a.contains("mute-audio")));
    }

    #[test]
    fn gecko_profile_writes_eme_user_js_without_copying_cdm() {
        let dir = TempDir::new().unwrap();
        let profile = dir.path().join("ff-profile");
        prepare_gecko_profile(&profile).unwrap();
        let text = fs::read_to_string(profile.join("user.js")).unwrap();
        assert!(text.contains("media.eme.enabled"));
        assert!(text.contains("media.gmp-widevinecdm.enabled"));
        assert!(text.contains("media.hardwaremediakeys.enabled\", false"));
        assert!(!profile.join("gmp-widevinecdm").exists());
    }

    #[test]
    fn brave_profile_enables_widevine_opt_in_and_preserves_existing_state() {
        let dir = TempDir::new().unwrap();
        let profile = dir.path().join("brave-profile");
        fs::create_dir_all(&profile).unwrap();
        fs::write(
            profile.join("Local State"),
            r#"{"os_crypt":{"encrypted_key":"keep"},"brave":{"other":1}}"#,
        )
        .unwrap();

        prepare_brave_profile(&profile).unwrap();
        let parsed: Value =
            serde_json::from_str(&fs::read_to_string(profile.join("Local State")).unwrap())
                .unwrap();
        assert_eq!(parsed["brave"]["widevine_opted_in"], Value::Bool(true));
        assert_eq!(parsed["brave"]["other"], Value::from(1));
        assert_eq!(parsed["os_crypt"]["encrypted_key"], Value::from("keep"));
    }

    #[test]
    fn infer_family_recognizes_chromium_and_gecko_forks() {
        assert_eq!(
            infer_family_from_path(Path::new("/opt/brave.com/brave/brave")),
            BrowserFamily::Brave
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/vivaldi-stable")),
            BrowserFamily::Vivaldi
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/opera")),
            BrowserFamily::Opera
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/chromium-browser")),
            BrowserFamily::Chromium
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/zen-browser")),
            BrowserFamily::Zen
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/floorp")),
            BrowserFamily::Floorp
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/waterfox")),
            BrowserFamily::Waterfox
        );
        assert_eq!(
            infer_family_from_path(Path::new("/usr/bin/librewolf")),
            BrowserFamily::LibreWolf
        );
        assert!(BrowserFamily::Brave.is_chromium());
        assert!(BrowserFamily::Brave.needs_cold_cdm_warmup());
        assert!(BrowserFamily::Vivaldi.is_chromium());
        assert!(BrowserFamily::Opera.is_chromium());
        assert!(BrowserFamily::Chromium.is_chromium());
        assert!(!BrowserFamily::Zen.is_chromium());
        assert!(BrowserFamily::Zen.needs_cold_cdm_warmup());
        assert!(!BrowserFamily::LibreWolf.is_chromium());
    }
}
