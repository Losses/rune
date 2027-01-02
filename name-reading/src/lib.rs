//! How the name of an artist or album is read: the letter it is listed under, and its place
//! among the names of that letter.
//!
//! Japanese names are read in Japanese and spelled in Hepburn. Chinese names are read in
//! pinyin, and so are names in kanji that nothing shows to be Japanese.

mod dictionary;
mod kana;
mod language;

use std::collections::BTreeMap;

use deunicode::deunicode;

#[cfg(feature = "test-support")]
pub use dictionary::build_test_dictionary_dir;
pub use dictionary::{
    DictionarySource, active_dictionary_source, current_rules_version,
    current_rules_version_and_generation, dictionary_available, dictionary_generation,
    loaded_dictionary_source, probe_dictionary_source, reload_dictionary,
    set_external_dictionary_dir, validate_dictionary_dir,
};
pub use kana::contains_kana;
pub use language::{Language, contains_kanji};

/// Raise this whenever a change here can give a name another letter or sort key. Saved
/// readings of an older version are made again.
pub const RULES_VERSION: i32 = 1;

/// The group of the names that start with no letter.
const NO_LETTER: &str = "#";

/// What the files of an artist or album say about how its name is read.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    /// One sort tag for each file that has one.
    pub sort_tags: Vec<String>,
    /// Values of the files' `LANGUAGE` and `SCRIPT` tags.
    pub languages: Vec<String>,
    /// How many songs there are, and how many of their titles have kana.
    pub titles: usize,
    pub kana_titles: usize,
    /// For an album, what its artist was found to be.
    pub artist: Option<Language>,
}

/// How a name is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The letter the name is listed under, `A` to `Z`, or `#`.
    pub group: String,
    /// The name in lower-case Latin letters. Names of a group are in the order of their keys.
    pub sort_key: String,
    /// The language a name with kanji or kana was found to be in. `None` if nothing settled it.
    pub language: Option<Language>,
}

/// Read `name`, with what its files say about it.
pub fn read_name(name: &str, evidence: &Evidence) -> Reading {
    if !contains_kanji(name) {
        return if contains_kana(name) {
            reading_of(&spell(name), Some(Language::Japanese))
        } else {
            reading_of(&deunicode(name), None)
        };
    }
    let language = language::language_of(name, evidence);
    if let Some(tag) = sort_tag(&evidence.sort_tags) {
        return reading_of(&tag, language);
    }
    let spelled = match language {
        Some(Language::Japanese) => spell_japanese(name),
        Some(Language::Chinese) | None => deunicode(name),
    };
    reading_of(&spelled, language)
}

/// Spell a name in Latin letters, its kana in Hepburn.
fn spell(name: &str) -> String {
    deunicode(&kana::romanize(name))
}

fn spell_japanese(name: &str) -> String {
    let words = dictionary::words(name);
    if words.is_empty() {
        return spell(name);
    }
    words
        .iter()
        .map(|word| spell(word.reading.as_deref().unwrap_or(&word.surface)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The reading most of the sort tags give, and the first in the alphabet if several are as
/// common. A tag with kanji only repeats the name, so it gives no reading.
fn sort_tag(tags: &[String]) -> Option<String> {
    let mut readings: BTreeMap<String, usize> = BTreeMap::new();
    for tag in tags.iter().filter(|tag| !contains_kanji(tag)) {
        let spelled = spell(tag).trim().to_lowercase();
        if spelled.contains(|c: char| c.is_ascii_alphanumeric()) {
            *readings.entry(spelled).or_default() += 1;
        }
    }
    let most = readings.values().copied().max()?;
    readings
        .into_iter()
        .find_map(|(reading, count)| (count == most).then_some(reading))
}

fn reading_of(spelled: &str, language: Option<Language>) -> Reading {
    let group = spelled
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .map_or_else(
            || NO_LETTER.to_owned(),
            |letter| letter.to_ascii_uppercase().to_string(),
        );
    Reading {
        group,
        sort_key: spelled.to_lowercase(),
        language,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letter_is_a_to_z_or_a_hash() {
        for (spelled, group) in [
            ("utada hikaru", "U"),
            ("Zhou Jie Lun", "Z"),
            ("99", "#"),
            ("", "#"),
            ("[x]", "#"),
        ] {
            assert_eq!(reading_of(spelled, None).group, group, "{spelled:?}");
        }
        assert_eq!(reading_of("Zhou Jie Lun", None).sort_key, "zhou jie lun");
    }

    #[cfg(feature = "embed-ipadic")]
    #[test]
    fn words_are_kept_apart() {
        let _guard = dictionary::tests::StateGuard::acquire();
        let key = |name| read_name(name, &Evidence::default()).sort_key;
        assert_eq!(key("宇多田ヒカル"), "utada hikaru");
        assert_eq!(key("東京事変"), "toukyou jihen");
    }
}
