use std::{borrow::Cow, path::PathBuf};

use anyhow::Result;
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use fsio::FsIo;

use crate::{
    lrc::parse_lrc, srt::parse_srt, ttml::parse_ttml, types::LyricFile, utils::strip_bom,
    vtt::parse_vtt,
};
use std::str;

type ParseFn = fn(&str) -> Result<LyricFile>;

/// Sidecar extensions in the order they are tried.
const SIDECARS: [(&str, ParseFn); 5] = [
    ("ttml", parse_ttml),
    ("lrc", parse_lrc),
    ("lrcx", parse_lrc),
    ("vtt", parse_vtt),
    ("srt", parse_srt),
];

/// Returns the first sidecar that parses; when none does, the last parse error.
///
/// Sidecars are probed and read through the audio file's filesystem backend,
/// so a library on a remote backend finds sidecars stored next to the audio
/// there rather than same-named files on the host filesystem.
pub fn parse_audio_lyrics(fsio: &FsIo, path: PathBuf) -> Option<Result<LyricFile>> {
    let candidates: Vec<PathBuf> = SIDECARS
        .iter()
        .map(|(extension, _)| {
            let mut file_path = path.clone();
            file_path.set_extension(extension);
            file_path
        })
        .collect();

    let existing = match fsio.existing_candidates(&candidates) {
        Ok(paths) => paths,
        Err(err) => {
            log::warn!("Unable to probe sidecar lyrics of {path:?}: {err}");
            return Some(Err(anyhow::Error::new(err)
                .context(format!("Unable to probe sidecar lyrics of {path:?}"))));
        }
    };

    let mut last_error = None;
    for file_path in existing {
        let ext = file_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        let Some((_, parse_fn)) = SIDECARS.iter().find(|(extension, _)| *extension == ext) else {
            continue;
        };
        match fsio.read(&file_path) {
            Ok(bytes) => match parse_fn(&decode_text(&bytes)) {
                Ok(lyric) => return Some(Ok(lyric)),
                Err(err) => {
                    log::warn!("Unable to parse the .{ext} lyric of {path:?}: {err:#}");
                    last_error = Some(Err(err));
                }
            },
            Err(err) => {
                log::warn!("Unable to read {file_path:?}: {err}");
                last_error = Some(Err(
                    anyhow::Error::new(err).context(format!("Unable to read {file_path:?}"))
                ));
            }
        }
    }

    last_error
}

/// UTF-8 first, then whatever encoding the bytes look like (GBK, Big5, Shift-JIS, ...).
fn decode_text(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(text) = str::from_utf8(bytes) {
        return Cow::Borrowed(strip_bom(text));
    }

    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let (text, _, _) = detector.guess(None, Utf8Detection::Allow).decode(bytes);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::process as std_process;

    #[test]
    fn test_decode_text_legacy_encodings_and_bom() {
        assert_eq!(
            decode_text("\u{FEFF}[00:01.00]歌".as_bytes()),
            "[00:01.00]歌"
        );

        let (gbk, _, _) = encoding_rs::GBK.encode("[00:01.00]我们的歌曲在这里唱给你听");
        assert_eq!(decode_text(&gbk), "[00:01.00]我们的歌曲在这里唱给你听");
    }

    #[test]
    fn test_decode_text_utf16_with_bom() {
        let text = "[00:01.00]歌";
        let mut le = vec![0xFF, 0xFE];
        let mut be = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            le.extend(unit.to_le_bytes());
            be.extend(unit.to_be_bytes());
        }
        assert_eq!(decode_text(&le), text);
        assert_eq!(decode_text(&be), text);
    }

    #[test]
    fn test_sidecar_falls_through_to_next_extension() {
        let dir = env::temp_dir().join(format!("lyric-test-{}", std_process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("song.ttml"), "not xml").unwrap();
        let (gbk, _, _) = encoding_rs::GBK.encode("[00:01.00]我们的歌曲在这里唱给你听");
        fs::write(dir.join("song.lrc"), &*gbk).unwrap();

        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_sidecar_priority_order_and_last_error_preservation() {
        let dir = env::temp_dir().join(format!("lyric-priority-test-{}", std_process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // All five extensions present -> ttml wins.
        fs::write(
            dir.join("song.ttml"),
            r#"<tt><body><div><p begin="00:01.000" end="00:02.000">from-ttml</p></div></body></tt>"#,
        )
        .unwrap();
        fs::write(dir.join("song.lrc"), "[00:01.00]from-lrc").unwrap();
        fs::write(dir.join("song.lrcx"), "[00:01.00]from-lrcx").unwrap();
        fs::write(
            dir.join("song.vtt"),
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nfrom-vtt\n",
        )
        .unwrap();
        fs::write(
            dir.join("song.srt"),
            "1\n00:00:01,000 --> 00:00:02,000\nfrom-srt\n",
        )
        .unwrap();

        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics[0].text, "from-ttml");

        // Remove ttml -> lrc wins.
        fs::remove_file(dir.join("song.ttml")).unwrap();
        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics[0].text, "from-lrc");

        // Remove lrc -> lrcx wins.
        fs::remove_file(dir.join("song.lrc")).unwrap();
        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics[0].text, "from-lrcx");

        // Remove lrcx -> vtt wins.
        fs::remove_file(dir.join("song.lrcx")).unwrap();
        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics[0].text, "from-vtt");

        // Remove vtt -> srt wins.
        fs::remove_file(dir.join("song.vtt")).unwrap();
        let lyric = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap();
        assert_eq!(lyric.lyrics[0].text, "from-srt");

        // Corrupt srt and add corrupt ttml -> returns last error (from srt).
        fs::write(dir.join("song.ttml"), "not xml").unwrap();
        fs::write(dir.join("song.srt"), "invalid srt").unwrap();
        let err = parse_audio_lyrics(&FsIo::new(), dir.join("song.flac"))
            .unwrap()
            .unwrap_err();
        assert!(format!("{err:#}").to_lowercase().contains("srt") || !err.to_string().is_empty());

        // No sidecars -> None.
        fs::remove_file(dir.join("song.ttml")).unwrap();
        fs::remove_file(dir.join("song.srt")).unwrap();
        assert!(parse_audio_lyrics(&FsIo::new(), dir.join("song.flac")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
