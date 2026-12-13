//! How the session hands the visualizer and the controllers a streamed track's audio.

use std::collections::HashMap;

use playback::PlaybackMode;
use playback::stream_audio::StreamAudio;

use super::*;
use crate::visualizer::{FeedAnalysis, FeedChartStep, FeedWaiter, StreamFeedChart, stream_id};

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
        playlist: Arc::from([]),
        unavailable: Arc::from([]),
        unavailable_reasons: Arc::new(HashMap::new()),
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

fn analysis(step: FeedChartStep) -> FeedAnalysis {
    match step {
        FeedChartStep::Analyse(analysis) => analysis,
        step => panic!("no analysis: {step:?}"),
    }
}

#[test]
fn a_download_is_analysed_once_for_the_controllers() {
    let feed = StreamFeedChart::<u32>::default();
    let first = analysis(feed.step(1, None, 10, true));
    // Shown again elsewhere, or controllers come: the analysis runs, nothing else starts, and
    // its chart goes to every one that waits for it, once each.
    assert!(feed.holds(1));
    assert!(matches!(feed.step(1, None, 20, true), FeedChartStep::Wait));
    assert!(matches!(feed.step(1, None, 10, false), FeedChartStep::Wait));
    assert_eq!(feed.finish(1, &first, Some(b"chart")), [10, 20]);
    // Now the chart is there for those that come later.
    assert!(
        matches!(feed.step(1, None, 30, true), FeedChartStep::Send(chart) if chart == b"chart")
    );
    assert!(!first.is_cancelled());
}

#[test]
fn another_download_cancels_the_analysis_of_the_one_before() {
    let feed = StreamFeedChart::<u32>::default();
    let first = analysis(feed.step(1, None, 10, true));
    let second = analysis(feed.step(2, None, 10, true));
    assert!(first.is_cancelled(), "the first analysis went on");
    // The first one's chart, if it got that far, goes nowhere.
    assert!(feed.finish(1, &first, Some(b"old")).is_empty());
    assert!(!second.is_cancelled());
    // No download plays any more: the second stops as well.
    feed.keep_only(None);
    assert!(second.is_cancelled());
    assert!(!feed.holds(2));
    assert!(feed.finish(2, &second, Some(b"late")).is_empty());
}

#[test]
fn a_cancelled_analysis_does_not_end_the_next_one_of_the_same_download() {
    for other in [None, Some(9)] {
        let feed = StreamFeedChart::<u32>::default();
        let first = analysis(feed.step(1, None, 10, true));
        // Nothing, or another download, plays a moment, and then this one again.
        feed.keep_only(other);
        assert!(first.is_cancelled());
        let second = analysis(feed.step(1, None, 20, true));
        // The cancelled one ends with nothing: that is not the download's end.
        assert!(feed.finish(1, &first, None).is_empty(), "{other:?}");
        assert!(matches!(feed.step(1, None, 30, true), FeedChartStep::Wait));
        assert_eq!(
            feed.finish(1, &second, Some(b"chart")),
            [20, 30],
            "{other:?}"
        );
        assert!(matches!(
            feed.step(1, None, 40, true),
            FeedChartStep::Send(_)
        ));
        // Nor does a late chart of the cancelled one replace it.
        assert!(feed.finish(1, &first, Some(b"stale")).is_empty());
        assert!(
            matches!(feed.step(1, None, 40, true), FeedChartStep::Send(chart) if chart == b"chart")
        );
    }
}

#[test]
fn a_failed_analysis_is_not_tried_again_and_a_kept_chart_needs_none() {
    let feed = StreamFeedChart::<u32>::default();
    let first = analysis(feed.step(1, None, 10, true));
    assert!(feed.finish(1, &first, None).is_empty());
    assert!(matches!(feed.step(1, None, 10, true), FeedChartStep::Wait));
    // The same download kept: nothing changes.
    feed.keep_only(Some(1));
    assert!(feed.holds(1));
    // A download whose chart the visualizer kept goes out at once.
    assert!(matches!(
        feed.step(2, Some(b"kept".to_vec()), 10, true),
        FeedChartStep::Send(chart) if chart == b"kept"
    ));
    assert!(matches!(
        feed.step(2, None, 20, true),
        FeedChartStep::Send(_)
    ));
}

#[test]
fn a_session_shown_again_does_not_take_the_chart_from_the_download_playing() {
    let feed = StreamFeedChart::<u32>::default();
    let playing = analysis(feed.step(2, None, 10, true));
    // A re-show from a report of the download before: it waits, and stops nothing.
    assert!(matches!(feed.step(1, None, 20, false), FeedChartStep::Wait));
    assert!(!playing.is_cancelled());
    assert!(feed.holds(2));
    assert_eq!(feed.finish(2, &playing, Some(b"chart")), [10]);
}

/// What a status state does about a download's chart, as `handle_status_event` does it.
fn report(
    feed: &StreamFeedChart<u32>,
    state: &mut ItemEventState,
    download: u64,
    controller_set_changed: bool,
    waiter: u32,
) -> Option<FeedChartStep> {
    follow_feed_download(
        feed,
        state.re_show,
        &mut state.feed_chart_download,
        Some(download),
        true,
    );
    ask_feed_chart(
        feed,
        state.re_show,
        &mut state.feed_chart_download,
        download,
        controller_set_changed,
        || None,
        waiter,
    )
}

#[test]
fn the_event_loop_asks_for_the_chart_a_session_shown_again_asked_for_first() {
    let feed = StreamFeedChart::<u32>::default();
    let (gui, controllers) = (1, 2);
    let mut event_loop = ItemEventState::default();
    let mut re_show = ItemEventState {
        re_show: true,
        ..ItemEventState::default()
    };
    // The session is shown again first: a state of its own, whose controllers are all new to
    // it. It starts the analysis, for the GUI's broadcaster.
    let download = 7;
    let running = analysis(report(&feed, &mut re_show, download, true, gui).unwrap());
    // The event loop then reports the same download, with the same controllers it had: it still
    // asks, for its own broadcaster, though the download is in hand.
    assert!(matches!(
        report(&feed, &mut event_loop, download, false, controllers),
        Some(FeedChartStep::Wait)
    ));
    // Asked once, it does not ask again until the controllers change.
    assert!(report(&feed, &mut event_loop, download, false, controllers).is_none());
    assert!(!running.is_cancelled());
    assert_eq!(
        feed.finish(download, &running, Some(b"chart")),
        [gui, controllers]
    );
}

#[test]
fn a_stale_re_show_neither_cancels_nor_displaces_the_download_playing() {
    let feed = StreamFeedChart::<u32>::default();
    let mut event_loop = ItemEventState::default();
    let mut re_show = ItemEventState {
        re_show: true,
        ..ItemEventState::default()
    };
    let playing = analysis(report(&feed, &mut event_loop, 8, true, 1).unwrap());
    // A re-show of a report from the download before.
    assert!(matches!(
        report(&feed, &mut re_show, 7, true, 2),
        Some(FeedChartStep::Wait)
    ));
    assert!(!playing.is_cancelled());
    assert!(feed.holds(8));
    // The event loop's next download does displace it.
    let next = analysis(report(&feed, &mut event_loop, 9, false, 1).unwrap());
    assert!(playing.is_cancelled());
    assert!(!next.is_cancelled());
}

#[test]
fn a_new_download_makes_the_state_ask_again() {
    let feed = StreamFeedChart::<u32>::default();
    let mut event_loop = ItemEventState::default();
    analysis(report(&feed, &mut event_loop, 1, true, 1).unwrap());
    assert_eq!(event_loop.feed_chart_download, Some(1));
    // Another download plays: what the state asked for is forgotten, and it asks for this one.
    follow_feed_download(
        &feed,
        false,
        &mut event_loop.feed_chart_download,
        Some(2),
        true,
    );
    assert_eq!(event_loop.feed_chart_download, None);
    analysis(report(&feed, &mut event_loop, 2, false, 1).unwrap());
    assert_eq!(event_loop.feed_chart_download, Some(2));
    // No download: nothing asked for, nothing in hand.
    follow_feed_download(
        &feed,
        false,
        &mut event_loop.feed_chart_download,
        None,
        true,
    );
    assert_eq!(event_loop.feed_chart_download, None);
    assert!(!feed.holds(2));
}

#[test]
fn cancelling_the_analysis_keeps_what_is_known_of_the_download() {
    let feed = StreamFeedChart::<u32>::default();
    // Running: it stops, and the download is no longer in hand, so it can be analysed again.
    let first = analysis(feed.step(1, None, 10, true));
    feed.cancel_analysis();
    assert!(first.is_cancelled());
    assert!(!feed.holds(1));
    assert!(feed.finish(1, &first, Some(b"late")).is_empty());
    // Analysed: the chart stays.
    let second = analysis(feed.step(1, None, 10, true));
    assert_eq!(feed.finish(1, &second, Some(b"chart")), [10]);
    feed.cancel_analysis();
    assert!(feed.holds(1));
    assert!(
        matches!(feed.step(1, None, 20, true), FeedChartStep::Send(chart) if chart == b"chart")
    );
    // Known to have none: not tried again.
    let other = analysis(feed.step(2, None, 10, true));
    assert!(feed.finish(2, &other, None).is_empty());
    feed.cancel_analysis();
    assert!(feed.holds(2));
    assert!(matches!(feed.step(2, None, 10, true), FeedChartStep::Wait));
}

/// What the event loop does about a download's chart with `controllers` or none, as
/// `handle_status_event` does it: it asks only while there are any.
fn event_loop_report(
    feed: &StreamFeedChart<u32>,
    state: &mut ItemEventState,
    download: Option<u64>,
    controllers: bool,
    controller_set_changed: bool,
) -> Option<FeedChartStep> {
    follow_feed_download(
        feed,
        false,
        &mut state.feed_chart_download,
        download,
        controllers,
    );
    if !controllers {
        return None;
    }
    ask_feed_chart(
        feed,
        false,
        &mut state.feed_chart_download,
        download?,
        controller_set_changed,
        || None,
        1,
    )
}

#[test]
fn controllers_coming_back_to_the_same_download_get_its_chart_without_a_new_analysis() {
    let feed = StreamFeedChart::<u32>::default();
    let mut event_loop = ItemEventState::default();
    let running = analysis(event_loop_report(&feed, &mut event_loop, Some(1), true, true).unwrap());
    assert_eq!(feed.finish(1, &running, Some(b"chart")), [1]);
    // The last controller goes: the chart stays, and nothing is asked for.
    assert!(event_loop_report(&feed, &mut event_loop, Some(1), false, true).is_none());
    assert_eq!(event_loop.feed_chart_download, None);
    assert!(feed.holds(1));
    // One comes back while the same download plays: the chart goes out as it is.
    assert!(matches!(
        event_loop_report(&feed, &mut event_loop, Some(1), true, true),
        Some(FeedChartStep::Send(chart)) if chart == b"chart"
    ));
}

#[test]
fn controllers_leaving_stop_the_analysis_and_coming_back_start_it_again() {
    let feed = StreamFeedChart::<u32>::default();
    let mut event_loop = ItemEventState::default();
    let first = analysis(event_loop_report(&feed, &mut event_loop, Some(1), true, true).unwrap());
    // The controllers go before the download is whole: the analysis stops.
    assert!(event_loop_report(&feed, &mut event_loop, Some(1), false, true).is_none());
    assert!(first.is_cancelled());
    assert!(!feed.holds(1));
    // They come back: a new analysis of the same download, which the cancelled one cannot end.
    let second = analysis(event_loop_report(&feed, &mut event_loop, Some(1), true, true).unwrap());
    assert!(!second.is_cancelled());
    assert!(feed.finish(1, &first, None).is_empty());
    assert_eq!(feed.finish(1, &second, Some(b"chart")), [1]);
}

#[test]
fn a_session_shown_again_without_controllers_stops_nothing() {
    let feed = StreamFeedChart::<u32>::default();
    let running = analysis(feed.step(1, None, 10, true));
    let mut asked = Some(1);
    // A re-show that sees no controllers, of this download or another: only the event loop
    // decides, so the analysis runs on.
    for playing in [Some(1), Some(2), None] {
        follow_feed_download(&feed, true, &mut asked, playing, false);
        assert!(!running.is_cancelled(), "{playing:?}");
        assert!(feed.holds(1), "{playing:?}");
        assert_eq!(asked, None);
    }
}

#[test]
fn a_kept_chart_is_forgotten_once_another_download_or_none_plays_without_controllers() {
    for next in [Some(2), None] {
        let feed = StreamFeedChart::<u32>::default();
        let mut event_loop = ItemEventState::default();
        let running =
            analysis(event_loop_report(&feed, &mut event_loop, Some(1), true, true).unwrap());
        assert_eq!(feed.finish(1, &running, Some(b"chart")), [1]);
        assert!(event_loop_report(&feed, &mut event_loop, Some(1), false, true).is_none());
        assert!(feed.holds(1));
        // Another download, or none, plays while no controller is there.
        assert!(event_loop_report(&feed, &mut event_loop, next, false, false).is_none());
        assert!(!feed.holds(1), "{next:?}");
    }
}

#[tokio::test]
async fn cancelling_an_analysis_wakes_its_wait_for_the_download() {
    let feed = StreamFeedChart::<u32>::default();
    let running = analysis(feed.step(1, None, 1, true));
    // A download that never ends, as one the player still fetches.
    let waiting = tokio::spawn({
        let running = running.clone();
        async move { running.until_cancelled(std::future::pending::<()>()).await }
    });
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    // No download plays any more: the analysis is cancelled, and its wait ends at once.
    feed.keep_only(None);
    let woken = tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .expect("the wait must end with the cancel")
        .unwrap();
    assert_eq!(woken, None);
    // An analysis not cancelled gives what it waited for.
    let next = analysis(feed.step(2, None, 1, true));
    assert_eq!(next.until_cancelled(async { 5 }).await, Some(5));
}
