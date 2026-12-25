//! Spell kana in Hepburn romanization.

use unicode_normalization::UnicodeNormalization;

/// Whether the text has a kana letter. The marks `ー` and `・` do not count, because text in
/// other languages uses them as a dash and a dot.
pub fn contains_kana(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3041}'..='\u{3096}'
                | '\u{309D}'..='\u{309F}'
                | '\u{30A1}'..='\u{30FA}'
                | '\u{30FD}'..='\u{30FF}'
                | '\u{31F0}'..='\u{31FF}'
                | '\u{FF66}'..='\u{FF6F}'
                | '\u{FF71}'..='\u{FF9D}'
        )
    })
}

/// Spell the kana of `text` in lower-case Hepburn. Other characters are only lower-cased.
///
/// A long vowel mark is left out and `・` becomes a space, so that one name spelled in
/// slightly different ways keeps its place.
pub(crate) fn romanize(text: &str) -> String {
    let kana: Vec<char> = text.nfkc().map(to_katakana).collect();
    let mut spelled = String::with_capacity(kana.len() * 2);
    // A small ッ doubles the consonant of the sound after it.
    let mut doubled = false;
    let mut prev_kana: Option<char> = None;
    let mut i = 0;
    while i < kana.len() {
        let raw = kana[i];
        i += 1;
        let c = match raw {
            'ッ' => {
                doubled = true;
                prev_kana = None;
                continue;
            }
            'ー' => continue,
            '・' => {
                spelled.push(' ');
                doubled = false;
                prev_kana = None;
                continue;
            }
            'ゝ' | 'ヽ' => match prev_kana {
                Some(prev) => prev,
                None => continue,
            },
            'ゞ' | 'ヾ' => match prev_kana.and_then(voice) {
                Some(voiced) => voiced,
                None => match prev_kana {
                    Some(prev) => prev,
                    None => continue,
                },
            },
            other => other,
        };
        let Some(sound) = sound(c) else {
            spelled.extend(c.to_lowercase());
            doubled = false;
            prev_kana = None;
            continue;
        };
        prev_kana = Some(c);
        let sound = match kana.get(i).and_then(|&small| combine(c, sound, small)) {
            Some(combined) => {
                i += 1;
                combined
            }
            None => sound.to_owned(),
        };
        if doubled {
            if sound.starts_with("ch") {
                spelled.push('t');
            } else if let Some(consonant) = sound.chars().next().filter(|c| !is_vowel(*c)) {
                spelled.push(consonant);
            }
            doubled = false;
        }
        spelled.push_str(&sound);
    }
    spelled
}

fn voice(c: char) -> Option<char> {
    Some(match c {
        'カ' => 'ガ',
        'キ' => 'ギ',
        'ク' => 'グ',
        'ケ' => 'ゲ',
        'コ' => 'ゴ',
        'サ' => 'ザ',
        'シ' => 'ジ',
        'ス' => 'ズ',
        'セ' => 'ゼ',
        'ソ' => 'ゾ',
        'タ' => 'ダ',
        'チ' => 'ヂ',
        'ツ' => 'ヅ',
        'テ' => 'デ',
        'ト' => 'ド',
        'ハ' => 'バ',
        'ヒ' => 'ビ',
        'フ' => 'ブ',
        'ヘ' => 'ベ',
        'ホ' => 'ボ',
        'ウ' => 'ヴ',
        _ => return None,
    })
}

fn to_katakana(c: char) -> char {
    match c {
        '\u{3041}'..='\u{3096}' => char::from_u32(u32::from(c) + 0x60).unwrap_or(c),
        _ => c,
    }
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o')
}

/// The sound of a kana and the small kana after it, or `None` if the two are read apart.
fn combine(base: char, sound: &str, small: char) -> Option<String> {
    let consonant = sound.trim_end_matches(is_vowel);
    let glide = match small {
        'ャ' => Some("a"),
        'ュ' => Some("u"),
        'ョ' => Some("o"),
        _ => None,
    };
    if let Some(vowel) = glide {
        // シャ is "sha", but キャ is "kya".
        return match consonant {
            "" => None,
            "sh" | "ch" | "j" => Some(format!("{consonant}{vowel}")),
            _ => Some(format!("{consonant}y{vowel}")),
        };
    }
    let vowel = match small {
        'ァ' => "a",
        'ィ' => "i",
        'ゥ' => "u",
        'ェ' => "e",
        'ォ' => "o",
        _ => return None,
    };
    // ねぇ only draws its vowel out, as ー does.
    if sound.ends_with(vowel) {
        return Some(sound.to_owned());
    }
    match base {
        'ウ' => Some(format!("w{vowel}")),
        'イ' => Some(format!("y{vowel}")),
        'ク' | 'グ' => Some(format!("{consonant}w{vowel}")),
        'フ' | 'ヴ' | 'ツ' | 'テ' | 'デ' | 'ト' | 'ド' | 'シ' | 'ジ' | 'チ' | 'ス' | 'ズ' => {
            Some(format!("{consonant}{vowel}"))
        }
        _ => None,
    }
}

fn sound(c: char) -> Option<&'static str> {
    Some(match c {
        'ア' | 'ァ' => "a",
        'イ' | 'ィ' | 'ヰ' => "i",
        'ウ' | 'ゥ' => "u",
        'エ' | 'ェ' | 'ヱ' => "e",
        'オ' | 'ォ' | 'ヲ' => "o",
        'カ' | 'ヵ' => "ka",
        'キ' => "ki",
        'ク' => "ku",
        'ケ' | 'ヶ' => "ke",
        'コ' => "ko",
        'ガ' => "ga",
        'ギ' => "gi",
        'グ' => "gu",
        'ゲ' => "ge",
        'ゴ' => "go",
        'サ' => "sa",
        'シ' => "shi",
        'ス' => "su",
        'セ' => "se",
        'ソ' => "so",
        'ザ' => "za",
        'ジ' | 'ヂ' => "ji",
        'ズ' | 'ヅ' => "zu",
        'ゼ' => "ze",
        'ゾ' => "zo",
        'タ' => "ta",
        'チ' => "chi",
        'ツ' => "tsu",
        'テ' => "te",
        'ト' => "to",
        'ダ' => "da",
        'デ' => "de",
        'ド' => "do",
        'ナ' => "na",
        'ニ' => "ni",
        'ヌ' => "nu",
        'ネ' => "ne",
        'ノ' => "no",
        'ハ' => "ha",
        'ヒ' => "hi",
        'フ' => "fu",
        'ヘ' => "he",
        'ホ' => "ho",
        'バ' => "ba",
        'ビ' => "bi",
        'ブ' => "bu",
        'ベ' => "be",
        'ボ' => "bo",
        'パ' => "pa",
        'ピ' => "pi",
        'プ' => "pu",
        'ペ' => "pe",
        'ポ' => "po",
        'マ' => "ma",
        'ミ' => "mi",
        'ム' => "mu",
        'メ' => "me",
        'モ' => "mo",
        'ヤ' | 'ャ' => "ya",
        'ユ' | 'ュ' => "yu",
        'ヨ' | 'ョ' => "yo",
        'ラ' => "ra",
        'リ' => "ri",
        'ル' => "ru",
        'レ' => "re",
        'ロ' => "ro",
        'ワ' | 'ヮ' => "wa",
        'ヴ' => "vu",
        'ン' => "n",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_is_spelled_in_hepburn() {
        for (kana, latin) in [
            ("フジファブリック", "fujifaburikku"),
            ("チャットモンチー", "chattomonchi"),
            ("ジャンヌダルク", "jannudaruku"),
            ("ツユ", "tsuyu"),
            ("ふくろうず", "fukurouzu"),
            ("シシド・カフカ", "shishido kafuka"),
            ("マッチ", "matchi"),
            ("ヴィーナス", "vinasu"),
            ("きゃりーぱみゅぱみゅ", "kyaripamyupamyu"),
            ("ウェンディ", "wendi"),
            ("ﾌｼﾞﾌｧﾌﾞﾘｯｸ", "fujifaburikku"),
            ("いすゞ", "isuzu"),
            ("さゝき", "sasaki"),
            ("イスゞ", "isuzu"),
            ("コヾ", "kogo"),
            ("バゞ", "baba"),
        ] {
            assert_eq!(romanize(kana), latin, "{kana}");
        }
    }

    #[test]
    fn other_characters_pass_through() {
        assert_eq!(romanize("THE イエロー・モンキー"), "the iero monki");
        assert_eq!(romanize("椎名"), "椎名");
    }

    #[test]
    fn only_kana_letters_are_kana() {
        assert!(contains_kana("みゆき"));
        assert!(contains_kana("ﾐﾕｷ"));
        for other in ["Aurora", "王菲", "Ａー・Ｂ", "아이유"] {
            assert!(!contains_kana(other), "{other}");
        }
    }
}
