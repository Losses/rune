//! The operators of the mix query language (see `documents/mix_query_syntax.md`).
//!
//! The syntax is text: an operator such as `lib::artist` with a text parameter. This module is
//! the only place that reads and writes the operator text; everything else works with
//! [`MixOperator`].

/// The category of a semantic tag filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagKind {
    Mood,
    Genre,
    Instrument,
}

impl TagKind {
    pub const ALL: [TagKind; 3] = [Self::Mood, Self::Genre, Self::Instrument];

    pub fn syntax(self) -> &'static str {
        match self {
            Self::Mood => "mood",
            Self::Genre => "genre",
            Self::Instrument => "instrument",
        }
    }
}

/// The continuous acoustic/semantic axis of a tone filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToneAxis {
    Valence,
    Arousal,
    Energy,
    Danceability,
    Acousticness,
    Instrumentalness,
    Bpm,
    BpmConfidence,
    FeelHz,
}

impl ToneAxis {
    pub const ALL: [ToneAxis; 9] = [
        Self::Valence,
        Self::Arousal,
        Self::Energy,
        Self::Danceability,
        Self::Acousticness,
        Self::Instrumentalness,
        Self::Bpm,
        Self::BpmConfidence,
        Self::FeelHz,
    ];

    pub fn syntax(self) -> &'static str {
        match self {
            Self::Valence => "valence",
            Self::Arousal => "arousal",
            Self::Energy => "energy",
            Self::Danceability => "danceability",
            Self::Acousticness => "acousticness",
            Self::Instrumentalness => "instrumentalness",
            Self::Bpm => "bpm",
            Self::BpmConfidence => "bpm_confidence",
            Self::FeelHz => "feel_hz",
        }
    }

    pub fn from_syntax(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|axis| axis.syntax() == text)
    }

    /// Default Gaussian standard deviation when `filter::tone.<axis>.target` is used
    /// without an accompanying `filter::tone.<axis>.sigma`.
    pub fn default_sigma(self) -> f64 {
        match self {
            Self::Bpm => 15.0,
            Self::FeelHz => 1.0,
            Self::Valence
            | Self::Arousal
            | Self::Energy
            | Self::Danceability
            | Self::Acousticness
            | Self::Instrumentalness
            | Self::BpmConfidence => 0.15,
        }
    }
}

/// The bound or Gaussian scoring mode of a tone filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToneMode {
    Min,
    Max,
    /// Internal-only Gaussian target center (not exposed in UI).
    Target,
    /// Internal-only Gaussian standard deviation (not exposed in UI).
    Sigma,
}

impl ToneMode {
    pub const ALL: [ToneMode; 4] = [Self::Min, Self::Max, Self::Target, Self::Sigma];

    pub fn syntax(self) -> &'static str {
        match self {
            Self::Min => "min",
            Self::Max => "max",
            Self::Target => "target",
            Self::Sigma => "sigma",
        }
    }

    pub fn from_syntax(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.syntax() == text)
    }
}

/// Returns whether `slug` is one of the 13 canonical Semantic Tone station channels.
pub fn is_valid_station_slug(slug: &str) -> bool {
    semantic_tone::SEMANTIC_TONE_CHANNELS
        .iter()
        .any(|channel| channel.slug == slug)
}

/// An operator of the mix query language, without its parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MixOperator {
    LibAll,
    LibArtist,
    LibArtistId,
    LibAlbum,
    LibRelease,
    LibAlbumArtist,
    LibLabel,
    LibGenre,
    LibPlaylist,
    LibTrack,
    LibRandom,
    LibQueue,
    LibDirectoryDeep,
    LibDirectoryShallow,
    /// The songs of the releases one section of an artist's page holds.
    LibArtistSection,
    /// The songs an artist's page lists as the artist's tracks.
    LibArtistTracks,
    SortTrackNumber,
    SortLastModified,
    SortDuration,
    SortPlayedthrough,
    SortSkipped,
    FilterLiked,
    FilterWithCoverArt,
    FilterAnalyzed,
    FilterTone {
        axis: ToneAxis,
        mode: ToneMode,
    },
    FilterTag {
        kind: Option<TagKind>,
        negated: bool,
    },
    PipeLimit,
    PipeRecommend,
    PipeStation,
}

/// What kind of text an operator takes as its parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    /// `true` or `false`.
    Flag,
    /// A signed integer.
    Number,
    /// A finite floating-point number.
    Float,
    /// An unsigned number.
    Limit,
    /// A canonical Semantic Tone station channel slug.
    Station,
    /// The row of a library collection, stored as the identity of that row.
    Reference(MixTarget),
    /// A directory path of this device.
    Directory,
    Text,
    Uuid,
    /// An artist's number and one of its page's sections, as `<artist>:<section>`.
    ArtistSection,
}

/// A section of an artist's page that holds releases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtistSection {
    Albums,
    /// No page has this section, as EPs are listed with the singles. It is read from old
    /// queries, which list nothing.
    Eps,
    Singles,
    Compilations,
    Live,
    AppearsOn,
    /// The artist's newest release. Only a streaming service names one: a local library's
    /// page has none.
    LatestRelease,
    /// The albums a streaming service picks as the artist's essential ones. A local library's
    /// page has none.
    EssentialAlbums,
}

impl ArtistSection {
    pub const ALL: [ArtistSection; 8] = [
        Self::Albums,
        Self::Eps,
        Self::Singles,
        Self::Compilations,
        Self::Live,
        Self::AppearsOn,
        Self::LatestRelease,
        Self::EssentialAlbums,
    ];

    /// The section as the syntax writes it, in lower snake case.
    pub fn syntax(self) -> &'static str {
        match self {
            Self::Albums => "albums",
            Self::Eps => "eps",
            Self::Singles => "singles",
            Self::Compilations => "compilations",
            Self::Live => "live",
            Self::AppearsOn => "appears_on",
            Self::LatestRelease => "latest_release",
            Self::EssentialAlbums => "essential_albums",
        }
    }

    /// Reads a section written in the syntax.
    pub fn from_syntax(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|section| section.syntax() == text)
    }
}

/// The collections a mix clause can point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixTarget {
    Tracks,
    Albums,
    Artists,
    Genres,
    Playlists,
}

impl MixTarget {
    /// The tag the synced collection is registered under.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Tracks => "tracks",
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Genres => "genres",
            Self::Playlists => "playlists",
        }
    }
}

/// The text names no operator of the language.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown mix query operator `{0}`")]
pub struct UnknownOperator(pub String);

impl MixOperator {
    pub const ALL: [MixOperator; 71] = [
        Self::LibAll,
        Self::LibArtist,
        Self::LibArtistId,
        Self::LibAlbum,
        Self::LibRelease,
        Self::LibAlbumArtist,
        Self::LibLabel,
        Self::LibGenre,
        Self::LibPlaylist,
        Self::LibTrack,
        Self::LibRandom,
        Self::LibQueue,
        Self::LibDirectoryDeep,
        Self::LibDirectoryShallow,
        Self::LibArtistSection,
        Self::LibArtistTracks,
        Self::SortTrackNumber,
        Self::SortLastModified,
        Self::SortDuration,
        Self::SortPlayedthrough,
        Self::SortSkipped,
        Self::FilterLiked,
        Self::FilterWithCoverArt,
        Self::FilterAnalyzed,
        Self::FilterTag {
            kind: None,
            negated: false,
        },
        Self::FilterTag {
            kind: None,
            negated: true,
        },
        Self::FilterTag {
            kind: Some(TagKind::Mood),
            negated: false,
        },
        Self::FilterTag {
            kind: Some(TagKind::Mood),
            negated: true,
        },
        Self::FilterTag {
            kind: Some(TagKind::Genre),
            negated: false,
        },
        Self::FilterTag {
            kind: Some(TagKind::Genre),
            negated: true,
        },
        Self::FilterTag {
            kind: Some(TagKind::Instrument),
            negated: false,
        },
        Self::FilterTag {
            kind: Some(TagKind::Instrument),
            negated: true,
        },
        Self::FilterTone {
            axis: ToneAxis::Valence,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Valence,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Valence,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Valence,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Arousal,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Arousal,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Arousal,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Arousal,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Energy,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Energy,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Energy,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Energy,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Danceability,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Danceability,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Danceability,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Danceability,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Acousticness,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Acousticness,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Acousticness,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Acousticness,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Instrumentalness,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Instrumentalness,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Instrumentalness,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Instrumentalness,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::Bpm,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::Bpm,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::Bpm,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::Bpm,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::BpmConfidence,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::BpmConfidence,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::BpmConfidence,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::BpmConfidence,
            mode: ToneMode::Sigma,
        },
        Self::FilterTone {
            axis: ToneAxis::FeelHz,
            mode: ToneMode::Min,
        },
        Self::FilterTone {
            axis: ToneAxis::FeelHz,
            mode: ToneMode::Max,
        },
        Self::FilterTone {
            axis: ToneAxis::FeelHz,
            mode: ToneMode::Target,
        },
        Self::FilterTone {
            axis: ToneAxis::FeelHz,
            mode: ToneMode::Sigma,
        },
        Self::PipeLimit,
        Self::PipeRecommend,
        Self::PipeStation,
    ];

    /// The operator as the syntax writes it.
    pub fn syntax(self) -> &'static str {
        match self {
            Self::LibAll => "lib::all",
            Self::LibArtist => "lib::artist",
            Self::LibArtistId => "lib::artist_id",
            Self::LibAlbum => "lib::album",
            Self::LibRelease => "lib::release",
            Self::LibAlbumArtist => "lib::album_artist",
            Self::LibLabel => "lib::label",
            Self::LibGenre => "lib::genre",
            Self::LibPlaylist => "lib::playlist",
            Self::LibTrack => "lib::track",
            Self::LibRandom => "lib::random",
            Self::LibQueue => "lib::queue",
            Self::LibDirectoryDeep => "lib::directory.deep",
            Self::LibDirectoryShallow => "lib::directory.shallow",
            Self::LibArtistSection => "lib::artist_section",
            Self::LibArtistTracks => "lib::artist_tracks",
            Self::SortTrackNumber => "sort::track_number",
            Self::SortLastModified => "sort::last_modified",
            Self::SortDuration => "sort::duration",
            Self::SortPlayedthrough => "sort::playedthrough",
            Self::SortSkipped => "sort::skipped",
            Self::FilterLiked => "filter::liked",
            Self::FilterWithCoverArt => "filter::with_cover_art",
            Self::FilterAnalyzed => "filter::analyzed",
            Self::FilterTag {
                kind: None,
                negated: false,
            } => "filter::tag",
            Self::FilterTag {
                kind: None,
                negated: true,
            } => "filter::tag.not",
            Self::FilterTag {
                kind: Some(TagKind::Mood),
                negated: false,
            } => "filter::tag.mood",
            Self::FilterTag {
                kind: Some(TagKind::Mood),
                negated: true,
            } => "filter::tag.mood.not",
            Self::FilterTag {
                kind: Some(TagKind::Genre),
                negated: false,
            } => "filter::tag.genre",
            Self::FilterTag {
                kind: Some(TagKind::Genre),
                negated: true,
            } => "filter::tag.genre.not",
            Self::FilterTag {
                kind: Some(TagKind::Instrument),
                negated: false,
            } => "filter::tag.instrument",
            Self::FilterTag {
                kind: Some(TagKind::Instrument),
                negated: true,
            } => "filter::tag.instrument.not",
            Self::FilterTone { axis, mode } => match (axis, mode) {
                (ToneAxis::Valence, ToneMode::Min) => "filter::tone.valence.min",
                (ToneAxis::Valence, ToneMode::Max) => "filter::tone.valence.max",
                (ToneAxis::Valence, ToneMode::Target) => "filter::tone.valence.target",
                (ToneAxis::Valence, ToneMode::Sigma) => "filter::tone.valence.sigma",
                (ToneAxis::Arousal, ToneMode::Min) => "filter::tone.arousal.min",
                (ToneAxis::Arousal, ToneMode::Max) => "filter::tone.arousal.max",
                (ToneAxis::Arousal, ToneMode::Target) => "filter::tone.arousal.target",
                (ToneAxis::Arousal, ToneMode::Sigma) => "filter::tone.arousal.sigma",
                (ToneAxis::Energy, ToneMode::Min) => "filter::tone.energy.min",
                (ToneAxis::Energy, ToneMode::Max) => "filter::tone.energy.max",
                (ToneAxis::Energy, ToneMode::Target) => "filter::tone.energy.target",
                (ToneAxis::Energy, ToneMode::Sigma) => "filter::tone.energy.sigma",
                (ToneAxis::Danceability, ToneMode::Min) => "filter::tone.danceability.min",
                (ToneAxis::Danceability, ToneMode::Max) => "filter::tone.danceability.max",
                (ToneAxis::Danceability, ToneMode::Target) => "filter::tone.danceability.target",
                (ToneAxis::Danceability, ToneMode::Sigma) => "filter::tone.danceability.sigma",
                (ToneAxis::Acousticness, ToneMode::Min) => "filter::tone.acousticness.min",
                (ToneAxis::Acousticness, ToneMode::Max) => "filter::tone.acousticness.max",
                (ToneAxis::Acousticness, ToneMode::Target) => "filter::tone.acousticness.target",
                (ToneAxis::Acousticness, ToneMode::Sigma) => "filter::tone.acousticness.sigma",
                (ToneAxis::Instrumentalness, ToneMode::Min) => "filter::tone.instrumentalness.min",
                (ToneAxis::Instrumentalness, ToneMode::Max) => "filter::tone.instrumentalness.max",
                (ToneAxis::Instrumentalness, ToneMode::Target) => {
                    "filter::tone.instrumentalness.target"
                }
                (ToneAxis::Instrumentalness, ToneMode::Sigma) => {
                    "filter::tone.instrumentalness.sigma"
                }
                (ToneAxis::Bpm, ToneMode::Min) => "filter::tone.bpm.min",
                (ToneAxis::Bpm, ToneMode::Max) => "filter::tone.bpm.max",
                (ToneAxis::Bpm, ToneMode::Target) => "filter::tone.bpm.target",
                (ToneAxis::Bpm, ToneMode::Sigma) => "filter::tone.bpm.sigma",
                (ToneAxis::BpmConfidence, ToneMode::Min) => "filter::tone.bpm_confidence.min",
                (ToneAxis::BpmConfidence, ToneMode::Max) => "filter::tone.bpm_confidence.max",
                (ToneAxis::BpmConfidence, ToneMode::Target) => "filter::tone.bpm_confidence.target",
                (ToneAxis::BpmConfidence, ToneMode::Sigma) => "filter::tone.bpm_confidence.sigma",
                (ToneAxis::FeelHz, ToneMode::Min) => "filter::tone.feel_hz.min",
                (ToneAxis::FeelHz, ToneMode::Max) => "filter::tone.feel_hz.max",
                (ToneAxis::FeelHz, ToneMode::Target) => "filter::tone.feel_hz.target",
                (ToneAxis::FeelHz, ToneMode::Sigma) => "filter::tone.feel_hz.sigma",
            },
            Self::PipeLimit => "pipe::limit",
            Self::PipeRecommend => "pipe::recommend",
            Self::PipeStation => "pipe::station",
        }
    }

    /// Reads an operator written in the syntax.
    pub fn from_syntax(text: &str) -> Result<Self, UnknownOperator> {
        if let Some(rest) = text.strip_prefix("filter::tone.")
            && let Some((axis_s, mode_s)) = rest.split_once('.')
            && let (Some(axis), Some(mode)) =
                (ToneAxis::from_syntax(axis_s), ToneMode::from_syntax(mode_s))
        {
            return Ok(Self::FilterTone { axis, mode });
        }
        Self::ALL
            .into_iter()
            .find(|operator| operator.syntax() == text)
            .ok_or_else(|| UnknownOperator(text.to_owned()))
    }

    pub fn parameter_kind(self) -> ParameterKind {
        match self {
            Self::LibArtist => ParameterKind::Reference(MixTarget::Artists),
            Self::LibAlbum => ParameterKind::Reference(MixTarget::Albums),
            Self::LibRelease | Self::LibArtistId => ParameterKind::Uuid,
            Self::LibAlbumArtist | Self::LibLabel | Self::FilterTag { .. } => ParameterKind::Text,
            Self::FilterTone { .. } => ParameterKind::Float,
            Self::PipeStation => ParameterKind::Station,
            Self::LibGenre => ParameterKind::Reference(MixTarget::Genres),
            Self::LibPlaylist => ParameterKind::Reference(MixTarget::Playlists),
            Self::LibTrack => ParameterKind::Reference(MixTarget::Tracks),
            Self::LibDirectoryDeep | Self::LibDirectoryShallow => ParameterKind::Directory,
            Self::LibArtistSection => ParameterKind::ArtistSection,
            Self::LibAll
            | Self::LibQueue
            | Self::SortTrackNumber
            | Self::SortLastModified
            | Self::SortDuration
            | Self::SortPlayedthrough
            | Self::SortSkipped
            | Self::FilterLiked
            | Self::FilterWithCoverArt
            | Self::FilterAnalyzed => ParameterKind::Flag,
            Self::LibArtistTracks => ParameterKind::Reference(MixTarget::Artists),
            Self::LibRandom | Self::PipeRecommend => ParameterKind::Number,
            Self::PipeLimit => ParameterKind::Limit,
        }
    }

    /// The collection the parameter names a row of, for operators that point at one.
    pub fn target_collection(self) -> Option<MixTarget> {
        match self.parameter_kind() {
            ParameterKind::Reference(collection) => Some(collection),
            ParameterKind::ArtistSection => Some(MixTarget::Artists),
            _ => None,
        }
    }

    pub fn is_directory(self) -> bool {
        self.parameter_kind() == ParameterKind::Directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operator_round_trips_through_its_syntax() {
        for operator in MixOperator::ALL {
            assert_eq!(MixOperator::from_syntax(operator.syntax()), Ok(operator));
        }
        let names = MixOperator::ALL.map(MixOperator::syntax);
        for (index, name) in names.iter().enumerate() {
            assert!(!names[..index].contains(name), "{name} is written twice");
        }
    }

    #[test]
    fn sections_round_trip_through_their_syntax() {
        for section in ArtistSection::ALL {
            assert_eq!(ArtistSection::from_syntax(section.syntax()), Some(section));
        }
        assert_eq!(ArtistSection::from_syntax("Albums"), None);
        assert_eq!(ArtistSection::from_syntax("appears-on"), None);
    }

    #[test]
    fn text_that_is_not_an_operator_is_a_typed_error() {
        for text in [
            "",
            "lib::nothing",
            "LIB::ARTIST",
            "lib::artist ",
            "artist",
            "pipe::semantic_dsl",
            "pipe::semantic_tone",
            "filter::tone",
            "filter::tone.bpm",
            "filter::tone.unknown.min",
            "filter::tone.bpm.avg",
            "filter::tag.unknown",
            "filter::tag.mood.not.extra",
        ] {
            assert_eq!(
                MixOperator::from_syntax(text),
                Err(UnknownOperator(text.to_owned()))
            );
        }
    }

    #[test]
    fn station_slugs_match_semantic_tone_channels() {
        for slug in [
            "morning",
            "daytime",
            "evening",
            "night",
            "midnight",
            "energetic",
            "relax",
            "upbeat",
            "mellow",
            "lounge",
            "emotional",
            "dance",
            "extreme",
        ] {
            assert!(is_valid_station_slug(slug), "missing station slug: {slug}");
        }
        assert!(!is_valid_station_slug(""));
        assert!(!is_valid_station_slug("Night"));
        assert!(!is_valid_station_slug("unknown"));
    }
}
