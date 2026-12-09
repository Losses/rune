//! The operators of the mix query language (see `documents/mix_query_syntax.md`).
//!
//! The syntax is text: an operator such as `lib::artist` with a text parameter. This module is
//! the only place that reads and writes the operator text; everything else works with
//! [`MixOperator`].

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
    FilterTone,
    FilterTag,
    PipeLimit,
    PipeRecommend,
    PipeSemanticTone,
    PipeSemanticDsl,
}

/// What kind of text an operator takes as its parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    /// `true` or `false`.
    Flag,
    /// A signed number.
    Number,
    /// An unsigned number.
    Limit,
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
    pub const ALL: [MixOperator; 30] = [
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
        Self::FilterTone,
        Self::FilterTag,
        Self::PipeLimit,
        Self::PipeRecommend,
        Self::PipeSemanticTone,
        Self::PipeSemanticDsl,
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
            Self::FilterTone => "filter::tone",
            Self::FilterTag => "filter::tag",
            Self::PipeLimit => "pipe::limit",
            Self::PipeRecommend => "pipe::recommend",
            Self::PipeSemanticTone => "pipe::semantic_tone",
            Self::PipeSemanticDsl => "pipe::semantic_dsl",
        }
    }

    /// Reads an operator written in the syntax.
    pub fn from_syntax(text: &str) -> Result<Self, UnknownOperator> {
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
            Self::LibAlbumArtist
            | Self::LibLabel
            | Self::FilterTone
            | Self::FilterTag
            | Self::PipeSemanticTone
            | Self::PipeSemanticDsl => ParameterKind::Text,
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
        for text in ["", "lib::nothing", "LIB::ARTIST", "lib::artist ", "artist"] {
            assert_eq!(
                MixOperator::from_syntax(text),
                Err(UnknownOperator(text.to_owned()))
            );
        }
    }
}
