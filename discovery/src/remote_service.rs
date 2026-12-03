//! Wire metadata types for remote streaming service libraries advertised over Rune Device
//! (`PROTOCOL_VERSION >= 3.3.0`).
//!
//! These types are shared between Rune clients and standalone Rune Device servers that expose
//! online/streaming libraries without local catalog replication.

use serde::{Deserialize, Serialize};

/// Kind of library advertised by a Rune Device on `GET /libraries`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListedLibraryKind {
    /// Native Rune library backed by local SQLite and catalog sync (`Replica` / `RemoteControl`).
    #[default]
    Native,
    /// Remote streaming service library (catalogue requests forwarded over `/ws`, audio streamed
    /// locally via `GET /libraries/{library_id}/stream/{track}`).
    RemoteService,
    /// A library kind added by a newer peer version unknown to this client.
    #[serde(other)]
    Unknown,
}

impl ListedLibraryKind {
    /// Whether this library is a native Rune catalog library.
    pub fn is_native(&self) -> bool {
        matches!(self, Self::Native)
    }
}

/// Typed capability advertised by a remote streaming service library on
/// `GET /libraries/{library_id}/service-info`.
///
/// Unknown values from newer servers deserialize to [`Self::Unknown`] so older clients degrade
/// gracefully without matching wire request names by string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteServiceCapability {
    /// Browse tracks, albums, artists, collections, mixes and home queries.
    Browse,
    /// Full-text search across the service (`SearchForRequest`).
    Search,
    /// Structured artist pages with release sections (`FetchArtistPageRequest` and
    /// `FetchArtistSectionAlbumsRequest`).
    ArtistPage,
    /// List and inspect playlists (`FetchAllPlaylistsRequest`, `GetPlaylistByIdRequest`,
    /// `FetchPlaylistOccurrencesRequest`).
    PlaylistsRead,
    /// Create, update, delete and edit playlists.
    PlaylistsWrite,
    /// List and inspect mixes (`FetchAllMixesRequest`, `GetMixByIdRequest`,
    /// `FetchMixQueriesRequest`).
    MixesRead,
    /// Create, update, delete and add items to mixes.
    MixesWrite,
    /// Read and toggle liked state for tracks (`GetLikedRequest`, `SetLikedRequest`).
    Likes,
    /// Fetch lyrics for tracks (`GetLyricByTrackIdRequest`).
    Lyrics,
    /// A capability added by a newer server version unknown to this client.
    #[serde(other)]
    Unknown,
}

/// Capabilities and display metadata returned by `GET /libraries/{library_id}/service-info`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServiceInfo {
    /// Typed capabilities supported by this remote streaming service library.
    #[serde(default)]
    pub capabilities: Vec<RemoteServiceCapability>,
    /// Optional human-readable service name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
}

/// Compact metadata summary returned by `GET /libraries/{library_id}/track-summary/{track}`
/// or `POST /libraries/{library_id}/track-summaries`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServiceTrackSummary {
    pub track: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    #[serde(default)]
    pub track_number: Option<i32>,
    #[serde(default)]
    pub disc_number: Option<i32>,
    #[serde(default)]
    pub cover_id: Option<String>,
}

/// Batch track summary request body for `POST /libraries/{library_id}/track-summaries`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServiceTrackSummariesRequest {
    pub tracks: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_library_kind_defaults_to_native() {
        #[derive(Deserialize)]
        struct LegacyEntry {
            #[serde(default)]
            kind: ListedLibraryKind,
        }
        let parsed: LegacyEntry = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.kind, ListedLibraryKind::Native);
        assert!(parsed.kind.is_native());
    }

    #[test]
    fn listed_library_kind_tolerates_unknown_variants() {
        #[derive(Deserialize)]
        struct Entry {
            kind: ListedLibraryKind,
        }
        let parsed: Entry = serde_json::from_str(r#"{"kind":"future_kind"}"#).unwrap();
        assert_eq!(parsed.kind, ListedLibraryKind::Unknown);
        assert!(!parsed.kind.is_native());
    }

    #[test]
    fn remote_service_info_tolerates_unknown_capabilities() {
        let json = r#"{
            "capabilities": ["browse", "search", "lyrics", "futureCapability"],
            "serviceName": "Example Stream"
        }"#;
        let info: RemoteServiceInfo = serde_json::from_str(json).unwrap();
        assert_eq!(
            info.capabilities,
            vec![
                RemoteServiceCapability::Browse,
                RemoteServiceCapability::Search,
                RemoteServiceCapability::Lyrics,
                RemoteServiceCapability::Unknown,
            ]
        );
        assert_eq!(info.service_name.as_deref(), Some("Example Stream"));
    }

    #[test]
    fn track_summary_round_trips_camel_case() {
        let summary = RemoteServiceTrackSummary {
            track: "svc:42".to_owned(),
            title: "Track Title".to_owned(),
            artist: "Track Artist".to_owned(),
            album: "Track Album".to_owned(),
            duration: 215.5,
            track_number: Some(4),
            disc_number: Some(1),
            cover_id: Some("cover-9".to_owned()),
        };
        let encoded = serde_json::to_value(&summary).unwrap();
        assert_eq!(encoded["trackNumber"], 4);
        assert_eq!(encoded["discNumber"], 1);
        assert_eq!(encoded["coverId"], "cover-9");
        let decoded: RemoteServiceTrackSummary = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, summary);
    }
}
