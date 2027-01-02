//! Japanese words and their readings, from the IPADIC dictionary.

use std::{borrow::Cow, sync::OnceLock};

use lindera::{mode::Mode, segmenter::Segmenter};
#[cfg(all(target_os = "macos", not(macos_shared_ipadic)))]
use lindera_ipadic::embedded::load as load_dictionary;

#[cfg(not(target_os = "macos"))]
fn load_dictionary() -> lindera::LinderaResult<lindera::dictionary::Dictionary> {
    lindera::dictionary::load_dictionary("embedded://ipadic")
}

/// Resolve the dictionary at runtime so the app can be moved after signing.
#[cfg(macos_shared_ipadic)]
fn load_dictionary() -> anyhow::Result<lindera::dictionary::Dictionary> {
    use std::env::current_exe;

    use anyhow::Context;

    let exe = current_exe().context("could not locate the app executable")?;
    let contents = exe
        .ancestors()
        .nth(2)
        .context("missing app Contents directory")?;
    let path = contents.join("Resources/ipadic");
    lindera::dictionary::load_fs_dictionary(&path)
        .with_context(|| format!("could not load IPADIC from {}", path.display()))
}

/// Which detail of a word says what kind of name it is, and the value a surname has there.
const NAME_KIND: usize = 3;
const SURNAME: &str = "姓";
/// Which detail of a word is its reading, in katakana.
const READING: usize = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Word {
    pub surface: String,
    pub reading: Option<String>,
    pub surname: bool,
}

/// The words of `name`. Empty if the dictionary cannot be used, so callers fall back to
/// another spelling.
pub(crate) fn words(name: &str) -> Vec<Word> {
    let Some(segmenter) = segmenter() else {
        return Vec::new();
    };
    let name: String = name.chars().map(common_form).collect();
    let tokens = match segmenter.segment(Cow::Owned(name)) {
        Ok(tokens) => tokens,
        Err(error) => {
            log::warn!("Could not read a name with the Japanese dictionary: {error}");
            return Vec::new();
        }
    };
    tokens
        .into_iter()
        .map(|mut token| Word {
            surname: token.get_detail(NAME_KIND) == Some(SURNAME),
            reading: token
                .get_detail(READING)
                .filter(|reading| *reading != "*")
                .map(str::to_owned),
            surface: token.surface.into_owned(),
        })
        .collect()
}

/// Loaded on the first name that needs it, and kept.
fn segmenter() -> Option<&'static Segmenter> {
    static SEGMENTER: OnceLock<Option<Segmenter>> = OnceLock::new();
    SEGMENTER
        .get_or_init(|| match load_dictionary() {
            Ok(dictionary) => Some(Segmenter::new(Mode::Normal, dictionary, None)),
            Err(error) => {
                log::error!("Could not load the Japanese dictionary: {error:#}");
                None
            }
        })
        .as_ref()
}

/// The dictionary lists names in the common form of these characters only.
fn common_form(c: char) -> char {
    match c {
        '髙' => '高',
        '﨑' => '崎',
        '𠮷' => '吉',
        '德' => '徳',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_surname_and_a_given_name() {
        let words = words("椎名林檎");
        assert_eq!(words[0].reading.as_deref(), Some("シイナ"));
        assert!(words[0].surname);
        assert_eq!(words[1].reading.as_deref(), Some("リンゴ"));
    }

    #[test]
    fn a_word_without_a_reading_has_none() {
        let words = words("宇多田ヒカル");
        assert_eq!(words[0].reading.as_deref(), Some("ウタダ"));
        assert_eq!(
            (words[1].surface.as_str(), words[1].reading.as_deref()),
            ("ヒカル", None)
        );
    }

    #[test]
    fn old_form_kanji_are_looked_up_in_their_common_form() {
        assert_eq!(words("髙橋優")[0].reading.as_deref(), Some("タカハシ"));
        assert!(words("德永英明")[0].surname);
    }
}
