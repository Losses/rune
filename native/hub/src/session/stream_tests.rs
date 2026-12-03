//! How the session hands the visualizer and the controllers a streamed track's audio.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use playback::PlaybackMode;
use playback::stream_audio::StreamAudio;

use super::*;
use crate::visualizer::{FeedChartStep, FeedWaiter, StreamFeedChart, stream_id};

fn library_track(track: &str) -> PlayingItem {
    PlayingItem::LibraryTrack {
        library_id: Uuid::nil(),
        track: track.to_owned(),
    }
}

fn status(item: &PlayingItem, path: &str) -> PlayerStatus {
    PlayerStatus {
        item: Some(item.clone()),
        index: Some(0),
        path: Some(PathBuf::from(path)),
        position: Duration::ZERO,
        state: PlaybackState::Playing,
        playlist: Vec::new(),
        unavailable: Vec::new(),
        unavailable_reasons: HashMap::new(),
        playback_mode: PlaybackMode::Sequential,
        ready: true,
        volume: 1.0,
        hosted_by: None,
        host_shows_in_media_controls: false,
        host_buffering: false,
    }
}

/// What the visualizer is given of a status: the stream's id and its download's id.
fn given(item_state: &mut ItemEventState, value: &PlayerStatus) -> Option<(String, Option<u64>)> {
    let stream = playing_stream(item_state, value, value.path.as_deref())?;
    let handed = item_state.stream_audio.as_ref().map(|audio| audio.id());
    assert_eq!(stream.1.as_ref().map(WeakStreamAudio::id), handed);
    Some((stream.0, handed))
}

#[test]
fn a_stream_id_names_the_track_and_never_an_address() {
    let library = Uuid::from_u128(7);
    assert_eq!(
        stream_id(&PlayingItem::LibraryTrack {
            library_id: library,
            track: "song".into(),
        }),
        Some(format!("{library}/song"))
    );
    let url = "https://music.example/stream?token=secret-token";
    let online = stream_id(&PlayingItem::Online(url.into(), None)).unwrap();
    assert!(online.starts_with("online/"), "{online}");
    assert!(
        !online.contains("secret") && !online.contains("example"),
        "{online}"
    );
    // The same address is the same song every run; another is another.
    assert_eq!(
        stream_id(&PlayingItem::Online(url.into(), None)).as_deref(),
        Some(online.as_str())
    );
    assert_ne!(
        stream_id(&PlayingItem::Online(
            "https://music.example/other".into(),
            None
        ))
        .as_deref(),
        Some(online.as_str())
    );
    assert_eq!(
        stream_id(&PlayingItem::IndependentFile("/music/a.flac".into())),
        None
    );
    assert_eq!(stream_id(&PlayingItem::Unknown), None);
}

#[test]
fn the_visualizer_gets_one_handle_per_download_which_does_not_keep_it() {
    let audios = StreamAudios::new();
    let mut item_state = ItemEventState {
        stream_audios: Some(Arc::clone(&audios)),
        ..ItemEventState::default()
    };
    let track = library_track("song");
    let streamed = status(&track, "");

    // The player has no download yet: the track is a stream all the same.
    let (id, download) = given(&mut item_state, &streamed).unwrap();
    assert_eq!(id, stream_id(&track).unwrap());
    assert_eq!(download, None);

    let first = StreamAudio::buffered(b"first".to_vec(), None);
    audios.note(&track, &first);
    assert_eq!(
        given(&mut item_state, &streamed).unwrap().1,
        Some(first.id())
    );
    let handle = Arc::clone(item_state.stream_audio.as_ref().unwrap());
    // The same download keeps its handle report after report.
    given(&mut item_state, &streamed);
    assert!(Arc::ptr_eq(
        &handle,
        item_state.stream_audio.as_ref().unwrap()
    ));
    // The track loads again: another download, another handle.
    let second = StreamAudio::buffered(b"second".to_vec(), None);
    audios.note(&track, &second);
    assert_eq!(
        given(&mut item_state, &streamed).unwrap().1,
        Some(second.id())
    );
    assert!(!Arc::ptr_eq(
        &handle,
        item_state.stream_audio.as_ref().unwrap()
    ));

    // The player lets the download go, though the track stays: the session does not keep it.
    drop(first);
    let weak = second.downgrade();
    drop(second);
    assert!(matches!(weak.whole(), playback::stream_audio::Whole::Lost));
    assert_eq!(given(&mut item_state, &streamed).unwrap().1, None);
    assert!(item_state.stream_audio.is_none());
}

#[test]
fn a_file_or_a_hosted_track_clears_the_stream() {
    let audios = StreamAudios::new();
    let mut item_state = ItemEventState {
        stream_audios: Some(Arc::clone(&audios)),
        ..ItemEventState::default()
    };
    let track = library_track("song");
    let audio = StreamAudio::buffered(b"audio".to_vec(), None);
    audios.note(&track, &audio);
    assert!(given(&mut item_state, &status(&track, "")).is_some());
    assert!(item_state.stream_audio.is_some());
    // The same item, now a file here.
    assert!(given(&mut item_state, &status(&track, "/music/song.flac")).is_none());
    assert!(item_state.stream_audio.is_none());
    // An item with no path is no stream either.
    assert!(given(&mut item_state, &status(&track, "")).is_some());
    let mut no_path = status(&track, "");
    no_path.path = None;
    assert!(playing_stream(&mut item_state, &no_path, None).is_none());
    assert!(item_state.stream_audio.is_none());
}

/// Who waits for a chart, in a test: a number.
impl FeedWaiter for u32 {
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

#[test]
fn a_download_is_analysed_once_for_the_controllers() {
    let feed = StreamFeedChart::<u32>::default();
    let FeedChartStep::Analyse(first) = feed.step(1, None, 10) else {
        panic!("the first download is analysed");
    };
    // Shown again elsewhere, or controllers come: the analysis runs, nothing else starts, and
    // its chart goes to every one that waits for it, once each.
    assert!(feed.holds(1));
    assert!(matches!(feed.step(1, None, 20), FeedChartStep::Wait));
    assert!(matches!(feed.step(1, None, 10), FeedChartStep::Wait));
    assert_eq!(feed.finish(1, Some(b"chart")), [10, 20]);
    // Now the chart is there for those that come later.
    assert!(matches!(feed.step(1, None, 30), FeedChartStep::Send(chart) if chart == b"chart"));
    assert!(!first.load(Ordering::Relaxed));
}

#[test]
fn another_download_cancels_the_analysis_of_the_one_before() {
    let feed = StreamFeedChart::<u32>::default();
    let FeedChartStep::Analyse(first) = feed.step(1, None, 10) else {
        panic!("analysed");
    };
    let FeedChartStep::Analyse(second) = feed.step(2, None, 10) else {
        panic!("analysed");
    };
    assert!(first.load(Ordering::Relaxed), "the first analysis went on");
    // The first one's chart, if it got that far, goes nowhere.
    assert!(feed.finish(1, Some(b"old")).is_empty());
    assert!(!second.load(Ordering::Relaxed));
    // No download, or no controllers: the second stops as well.
    feed.keep_only(None);
    assert!(second.load(Ordering::Relaxed));
    assert!(!feed.holds(2));
    assert!(feed.finish(2, Some(b"late")).is_empty());
}

#[test]
fn a_failed_analysis_is_not_tried_again_and_a_kept_chart_needs_none() {
    let feed = StreamFeedChart::<u32>::default();
    assert!(matches!(feed.step(1, None, 10), FeedChartStep::Analyse(_)));
    assert!(feed.finish(1, None).is_empty());
    assert!(matches!(feed.step(1, None, 10), FeedChartStep::Wait));
    // The same download kept: nothing changes.
    feed.keep_only(Some(1));
    assert!(feed.holds(1));
    // A download whose chart the visualizer kept goes out at once.
    assert!(matches!(
        feed.step(2, Some(b"kept".to_vec()), 10),
        FeedChartStep::Send(chart) if chart == b"kept"
    ));
    assert!(matches!(feed.step(2, None, 20), FeedChartStep::Send(_)));
}
