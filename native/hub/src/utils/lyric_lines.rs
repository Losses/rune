//! Turns lyrics from any source into the lines that the UI shows.

use lyric::{lrc::parse_lrc, types::LyricFile};

use crate::messages::{LyricContentLine, LyricContentLineSection};

/// When a line ends that nothing ends: the lyrics page takes the end of the track for it, as it does
/// for the last line of an LRC file.
pub(crate) const UNKNOWN_END: i32 = 9999 * 60 * 1000;

/// A line that is lit as a whole from `start_time` to `end_time`.
pub(crate) fn whole_line(start_time: i32, end_time: i32, content: String) -> LyricContentLine {
    LyricContentLine {
        start_time,
        end_time,
        sections: vec![LyricContentLineSection {
            start_time,
            end_time,
            content,
        }],
    }
}

/// The lines of a parsed file, with the times of their words where it has them.
pub(crate) fn content_lines(lyric: LyricFile) -> Vec<LyricContentLine> {
    lyric
        .lyrics
        .into_iter()
        .map(|line| {
            let (start_time, end_time) = (line.start_time.into(), line.end_time.into());
            if line.word_time_tags.is_empty() && !line.text.is_empty() {
                return whole_line(start_time, end_time, line.text);
            }
            LyricContentLine {
                start_time,
                end_time,
                sections: line
                    .word_time_tags
                    .into_iter()
                    .map(|(start, end, content)| LyricContentLineSection {
                        start_time: start.into(),
                        end_time: end.into(),
                        content,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The lines of a text that may be LRC: timed ones if it is, else its lines without any times.
pub(crate) fn text_lines(text: &str) -> Vec<LyricContentLine> {
    if let Ok(lyric) = parse_lrc(text)
        && !lyric.lyrics.is_empty()
    {
        return content_lines(lyric);
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| whole_line(0, 0, line.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use lyric::ttml::parse_ttml;

    use super::*;

    fn sections(line: &LyricContentLine) -> Vec<(i32, i32, &str)> {
        let sections = line.sections.iter();
        sections
            .map(|s| (s.start_time, s.end_time, s.content.as_str()))
            .collect()
    }

    #[test]
    fn test_untimed_words_become_one_section() {
        let lyric = parse_ttml(
            r#"<tt><body><div><p begin="00:01.000" end="00:02.000">Hello</p></div></body></tt>"#,
        )
        .unwrap();
        let lines = content_lines(lyric);
        assert_eq!(lines.len(), 1);
        assert_eq!(sections(&lines[0]), [(1000, 2000, "Hello")]);
    }

    #[test]
    fn text_keeps_the_times_of_its_words() {
        let lines =
            text_lines("[00:01.00]<00:01.00>one <00:01.50>two<00:02.00>\n[00:03.50]whole line");
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].start_time, lines[0].end_time), (1000, 3500));
        assert_eq!(
            sections(&lines[0]),
            [(1000, 1500, "one "), (1500, 2000, "two")]
        );
        assert_eq!(lines[1].sections.len(), 1);
        assert_eq!(lines[1].sections[0].content, "whole line");
    }

    #[test]
    fn the_last_line_of_a_text_has_no_known_end() {
        assert_eq!(text_lines("[00:01.00]one")[0].end_time, UNKNOWN_END);
    }

    #[test]
    fn text_without_times_becomes_untimed_lines() {
        let lines = text_lines("one\n\ntwo");
        assert_eq!(lines.len(), 2);
        assert_eq!(sections(&lines[1]), [(0, 0, "two")]);
    }
}
