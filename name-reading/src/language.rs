//! Tell the Japanese names written in kanji from the Chinese ones.

use std::cmp::Ordering;

use encoding_rs::{BIG5, Encoding, GBK, SHIFT_JIS};

use crate::{Evidence, dictionary, kana::contains_kana};

/// The language a name written in kanji or kana is read in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Japanese,
    Chinese,
}

/// Repeats the kanji before it. Only Japanese writes it in names.
const REPEAT_MARK: char = '々';

/// The fewest characters a name needs before a Japanese surname at its start counts. Chinese
/// names of three characters often begin with two that are also a Japanese surname (高山峰).
const SURNAME_RULE_CHARS: usize = 4;

/// Whether the text has a Han character.
pub fn contains_kanji(text: &str) -> bool {
    text.chars().any(|c| c == REPEAT_MARK || is_kanji(c))
}

fn is_kanji(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// The language of a name with kanji, by the first clue that settles it. `None` if none does.
pub(crate) fn language_of(name: &str, evidence: &Evidence) -> Option<Language> {
    let mut kanji = name.chars().filter(|c| is_kanji(*c));
    if contains_kana(name) || name.contains(REPEAT_MARK) {
        return Some(Language::Japanese);
    }
    if kanji.clone().any(|c| !used_in_japanese(c)) {
        return Some(Language::Chinese);
    }
    if kanji.any(only_in_japanese) {
        return Some(Language::Japanese);
    }
    if let Some(language) = tagged_language(&evidence.languages) {
        return Some(language);
    }
    if starts_with_a_surname(name) || titles_look_japanese(evidence.kana_titles, evidence.titles) {
        return Some(Language::Japanese);
    }
    evidence.artist
}

/// Whether so many of an artist's song titles have kana that the artist is Japanese.
fn titles_look_japanese(kana_titles: usize, titles: usize) -> bool {
    titles > 0 && kana_titles * 5 >= titles
}

fn starts_with_a_surname(name: &str) -> bool {
    name.chars().filter(|c| !c.is_whitespace()).count() >= SURNAME_RULE_CHARS
        && dictionary::words(name)
            .first()
            .is_some_and(|word| word.surname && word.surface.chars().count() >= 2)
}

/// The language most of the tags name. A tie settles nothing.
fn tagged_language(tags: &[String]) -> Option<Language> {
    let (mut japanese, mut chinese) = (0usize, 0usize);
    for tag in tags {
        for value in tag.split([';', ',', '/', ' ']) {
            match language_named(value) {
                Some(Language::Japanese) => japanese += 1,
                Some(Language::Chinese) => chinese += 1,
                None => {}
            }
        }
    }
    match japanese.cmp(&chinese) {
        Ordering::Greater => Some(Language::Japanese),
        Ordering::Less => Some(Language::Chinese),
        Ordering::Equal => None,
    }
}

/// The language of one `LANGUAGE` or `SCRIPT` value: a code, with or without a region, or a
/// name. `Hani` stands for Han characters of any language, so it names none.
fn language_named(value: &str) -> Option<Language> {
    let base = value.trim().split(['-', '_']).next()?;
    if matches!(base, "日本語")
        || [
            "ja", "jpn", "jp", "japanese", "jpan", "hira", "kana", "hrkt",
        ]
        .iter()
        .any(|tag| base.eq_ignore_ascii_case(tag))
    {
        Some(Language::Japanese)
    } else if matches!(base, "中文")
        || [
            "zh",
            "zho",
            "chi",
            "cmn",
            "yue",
            "nan",
            "wuu",
            "chinese",
            "mandarin",
            "cantonese",
            "hans",
            "hant",
        ]
        .iter()
        .any(|tag| base.eq_ignore_ascii_case(tag))
    {
        Some(Language::Chinese)
    } else {
        None
    }
}

/// The two bytes of a character in one of the national character sets of East Asia.
fn two_bytes(encoding: &'static Encoding, c: char) -> Option<(u8, u8)> {
    let mut buffer = [0; 4];
    let (bytes, _, failed) = encoding.encode(c.encode_utf8(&mut buffer));
    match (failed, &*bytes) {
        (false, &[first, second]) => Some((first, second)),
        _ => None,
    }
}

/// Whether Japanese text uses the kanji: it is one of JIS X 0208, or an old form that names
/// keep.
fn used_in_japanese(c: char) -> bool {
    // The rest of the encoding is vendor extensions, which list Chinese forms such as 綠 too.
    matches!(c, '髙' | '﨑' | '𠮷' | '德' | '彅')
        || two_bytes(SHIFT_JIS, c)
            .is_some_and(|(first, _)| matches!(first, 0x88..=0x9F | 0xE0..=0xEA))
}

/// Whether neither simplified nor traditional Chinese has the kanji. Only for kanji that
/// Japanese uses.
fn only_in_japanese(c: char) -> bool {
    // GBK holds every kanji there is. The part of it that is GB2312 is what Chinese uses.
    let simplified = two_bytes(GBK, c)
        .is_some_and(|(first, second)| matches!(first, 0xB0..=0xF7) && second >= 0xA1);
    !simplified && two_bytes(BIG5, c).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_tell_the_languages_apart() {
        for c in "変沢桜斉".chars() {
            assert!(used_in_japanese(c) && only_in_japanese(c), "{c}");
        }
        for c in "伦綠裤".chars() {
            assert!(!used_in_japanese(c), "{c}");
        }
        assert!(used_in_japanese('彅'));
        assert_eq!(
            language_of(
                "草彅剛",
                &Evidence {
                    languages: vec!["jpn".to_owned()],
                    ..Default::default()
                },
            ),
            Some(Language::Japanese),
        );
        for c in "林王中德".chars() {
            assert!(used_in_japanese(c) && !only_in_japanese(c), "{c}");
        }
    }

    #[test]
    fn kanji_are_not_kana_or_hangul() {
        assert!(contains_kanji("奈々"));
        for other in ["みゆき", "아이유", "Aurora"] {
            assert!(!contains_kanji(other), "{other}");
        }
    }

    #[test]
    fn language_named_matches_ascii_case_insensitively_with_regions() {
        assert_eq!(language_named(" JA "), Some(Language::Japanese));
        assert_eq!(language_named("jpn-JP"), Some(Language::Japanese));
        assert_eq!(language_named("Japanese"), Some(Language::Japanese));
        assert_eq!(language_named("Hira"), Some(Language::Japanese));
        assert_eq!(language_named("ZH_hant"), Some(Language::Chinese));
        assert_eq!(language_named("CMN"), Some(Language::Chinese));
        assert_eq!(language_named("Mandarin"), Some(Language::Chinese));
        assert_eq!(language_named("Hani"), None);
        assert_eq!(language_named("en-US"), None);
        assert_eq!(language_named(""), None);
    }
}
