//! The timed lyrics of the song that plays, for scenes that draw them.

/// No line that is sung has more letters or words, and no song more lines. What is over that is
/// left out.
pub const LINE_LETTERS: usize = 240;
pub const SONG_LINES: usize = 2000;

/// How a scene shows the lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricStyle {
    /// As light on the ground.
    Projected,
    /// As letters that stand there.
    #[default]
    Standing,
}

/// The lines of a song, in the order they are sung.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongLyrics {
    pub style: LyricStyle,
    pub lines: Vec<LyricLine>,
}

/// One line. Times are seconds of the song.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricLine {
    pub start: f32,
    pub end: f32,
    /// The parts of the line that have a time of their own: one for the whole line in most lyrics.
    pub words: Vec<LyricWord>,
}

/// A timed part of a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricWord {
    pub start: f32,
    pub end: f32,
    pub text: String,
}
