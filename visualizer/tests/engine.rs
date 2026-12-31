//! Pure-CPU visualizer engine integration tests: frame snapshot streaming, built-in scene
//! switching, pause/visibility gating, lab bindings, and inspection.

use std::f32::consts::TAU;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use playback::pcm_tap::PcmTap;
use rtrb::{Producer, RingBuffer};
use visualizer::lyrics::SongLyrics;
use visualizer::{
    DeviceTier, FrameSnapshot, LabCommand, Location, PcmInput, RUNTIME_TOML, Transport, Visualizer,
    VisualizerInputs,
};

const SAMPLE_RATE: u32 = 48_000;

struct Feeder {
    producer: Producer<f32>,
    samples_sent: u64,
    started: Instant,
    noise: u32,
}

impl Feeder {
    fn pump(&mut self) {
        let due = (self.started.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE)) as u64;
        while self.samples_sent < due {
            let t = self.samples_sent as f32 / SAMPLE_RATE as f32;
            self.noise = self
                .noise
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let noise = (self.noise >> 16) as f32 / 65_536.0 - 0.5;
            let beat = (-(t * 4.0).fract() * 6.0).exp();
            let value = 0.8 * beat * (t * 110.0 * TAU).sin() + 0.05 * noise;
            let _ = self.producer.push(value);
            let _ = self.producer.push(value);
            self.samples_sent += 1;
        }
    }
}

fn start() -> (Visualizer, Feeder, Arc<Mutex<Vec<FrameSnapshot>>>) {
    let (producer, consumer) = RingBuffer::new(1 << 16);
    let tap = PcmTap::new();
    tap.restore_consumer(consumer);
    tap.sample_rate().store(SAMPLE_RATE, Ordering::Relaxed);
    tap.channels().store(2, Ordering::Relaxed);
    let on_consumer_abandoned = {
        let tap = Arc::clone(&tap);
        move || {
            tap.take_consumer().map(|consumer| {
                let starts: visualizer::TrackStarts = Box::new(|_, starts| starts.clear());
                (consumer, starts)
            })
        }
    };
    let input = PcmInput {
        consumer: tap.take_consumer().expect("PCM consumer"),
        channels: tap.channels(),
        sample_rate: tap.sample_rate(),
        track_starts: Box::new(|_, starts| starts.clear()),
        on_consumer_abandoned: Box::new(on_consumer_abandoned),
    };
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&snapshots);
    let visualizer = Visualizer::new();
    visualizer.set_inputs(VisualizerInputs::Full);
    visualizer.set_frame_listener(Some(Arc::new(move |snap| {
        captured.lock().unwrap().push(snap);
    })));
    visualizer.start(input, 60).unwrap();
    let feeder = Feeder {
        producer,
        samples_sent: 0,
        started: Instant::now(),
        noise: 0x1234_5678,
    };
    (visualizer, feeder, snapshots)
}

fn wait_for_frames(
    feeder: &mut Feeder,
    snapshots: &Arc<Mutex<Vec<FrameSnapshot>>>,
    target_len: usize,
) -> Vec<FrameSnapshot> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        feeder.pump();
        {
            let guard = snapshots.lock().unwrap();
            if guard.len() >= target_len {
                return guard.clone();
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for frames");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Wait until the worker has processed pending lab commands and `last_error`
/// reaches the wanted state. `last_error` latches until the next command, so
/// polling for it is reliable; a fixed sleep races the worker under CI load.
fn wait_for_error_state(visualizer: &Visualizer, feeder: &mut Feeder, want_error: bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        feeder.pump();
        if visualizer.status().last_error.is_some() == want_error {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for last_error"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn commands_before_start_are_errors() {
    let visualizer = Visualizer::new();
    visualizer.set_inputs(VisualizerInputs::Full);
    assert!(visualizer.next_preset().is_err());
    assert!(
        visualizer
            .load_preset(Location::Builtin("Armillary".into()))
            .is_err()
    );
}

#[test]
fn a_scene_chosen_while_stopped_is_the_one_it_starts_with() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 1);
    let input = visualizer.stop().unwrap();
    // Though it has shown another scene in this run.
    let chosen = Location::Builtin("City Craft".into());
    visualizer.start_with(&chosen).unwrap();
    assert_eq!(visualizer.status().last_error, None);
    snapshots.lock().unwrap().clear();
    visualizer.start(input, 60).unwrap();
    let frames = wait_for_frames(&mut feeder, &snapshots, 1);
    assert_eq!(frames[0].scene_name, "City Craft");
    let _ = visualizer.stop();
}

#[test]
fn frame_listener_receives_changing_snapshots() {
    let (visualizer, mut feeder, snapshots) = start();
    let frames = wait_for_frames(&mut feeder, &snapshots, 5);
    assert_eq!(
        visualizer.status().transport,
        Some(Transport::FlutterShader)
    );
    let first = frames.first().unwrap();
    let last = frames.last().unwrap();
    assert_eq!(first.scene_name, "Aquarium");
    assert_eq!(first.spectrum.len(), 64);
    assert_eq!(first.waveform.len(), 64);
    assert!(last.time > first.time);
    let _ = visualizer.stop();
}

#[test]
fn paused_music_and_hidden_window_hold_clock() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 3);

    visualizer.set_playing(false);
    thread::sleep(Duration::from_millis(80));
    let count_paused = snapshots.lock().unwrap().len();
    thread::sleep(Duration::from_millis(120));
    assert!(
        snapshots.lock().unwrap().len() <= count_paused + 2,
        "frames should settle when paused"
    );

    visualizer.set_playing(true);
    let resumed_target = snapshots.lock().unwrap().len() + 3;
    wait_for_frames(&mut feeder, &snapshots, resumed_target);

    visualizer.set_visible(false);
    thread::sleep(Duration::from_millis(80));
    let count_hidden = snapshots.lock().unwrap().len();
    thread::sleep(Duration::from_millis(120));
    assert!(
        snapshots.lock().unwrap().len() <= count_hidden + 2,
        "frames should settle when hidden"
    );
    let _ = visualizer.stop();
}

#[test]
fn paused_viewport_change_wakes_the_worker_and_redraws_at_the_new_size() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 2);
    visualizer
        .load_preset(Location::Builtin("City Craft".into()))
        .unwrap();
    visualizer.set_viewport(960, 540, 1.0, DeviceTier::T3);
    // City Craft's state floats 5 and 6 are the canvas it rasterized for.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        feeder.pump();
        let ready = snapshots.lock().unwrap().iter().any(|s| {
            s.scene_name == "City Craft"
                && s.state.len() >= 7
                && s.state[5] == 960.0
                && s.state[6] == 540.0
        });
        if ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the 960x540 frame"
        );
        thread::sleep(Duration::from_millis(5));
    }

    visualizer.set_playing(false);
    // Let the worker draw its one still frame and fall asleep.
    thread::sleep(Duration::from_millis(150));
    snapshots.lock().unwrap().clear();

    visualizer.set_viewport(1600, 900, 1.0, DeviceTier::T3);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        feeder.pump();
        let redrawn = snapshots
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.state.len() >= 7 && s.state[5] == 1600.0 && s.state[6] == 900.0);
        if redrawn {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the paused worker never redrew at 1600x900"
        );
        thread::sleep(Duration::from_millis(5));
    }

    // It settles again: one still frame at the new size, not a spin.
    thread::sleep(Duration::from_millis(80));
    let count = snapshots.lock().unwrap().len();
    thread::sleep(Duration::from_millis(150));
    assert!(
        snapshots.lock().unwrap().len() <= count + 2,
        "the paused worker kept drawing after the resize"
    );
    let _ = visualizer.stop();
}

#[test]
fn lyrics_that_come_while_the_music_is_paused_are_drawn() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 2);
    visualizer.set_playing(false);
    // Let the worker draw its one still frame and fall asleep.
    thread::sleep(Duration::from_millis(150));
    // Each time others: a redraw is then due whatever the worker drew last.
    for _ in 0..2 {
        snapshots.lock().unwrap().clear();
        visualizer.set_lyrics(Some(SongLyrics::default()));
        let deadline = Instant::now() + Duration::from_secs(2);
        while snapshots.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "the still was not drawn anew");
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(80));
    }

    // Also when they change while the still is being drawn.
    let visualizer = Arc::new(visualizer);
    let (drawing, drawn) = (Arc::downgrade(&visualizer), Arc::new(AtomicUsize::new(0)));
    let count = Arc::clone(&drawn);
    visualizer.set_frame_listener(Some(Arc::new(move |_| {
        if count.fetch_add(1, Ordering::Relaxed) == 0
            && let Some(visualizer) = drawing.upgrade()
        {
            visualizer.set_lyrics(Some(SongLyrics::default()));
        }
    })));
    visualizer.set_lyrics(Some(SongLyrics::default()));
    let deadline = Instant::now() + Duration::from_secs(2);
    while drawn.load(Ordering::Relaxed) < 2 {
        assert!(Instant::now() < deadline, "the still kept the old lyrics");
        thread::sleep(Duration::from_millis(5));
    }
    let _ = visualizer.stop();
}

#[test]
fn missing_builtin_scene_keeps_running_and_reports_error() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 2);

    assert!(
        visualizer
            .load_preset(Location::Builtin("Does Not Exist".into()))
            .is_err()
    );
    let status = visualizer.status();
    assert!(status.running);
    assert_eq!(status.preset_name, "Aquarium");
    let _ = visualizer.stop();
}

#[test]
fn every_builtin_scene_steps_cleanly() {
    let (visualizer, mut feeder, snapshots) = start();
    wait_for_frames(&mut feeder, &snapshots, 2);
    let names = [
        "Aquarium",
        "Armillary",
        "Bellamy",
        "CRT Wall",
        "City Craft",
        "Emoji Tunnel",
        "Endless Subway",
        "Growth",
        "Meadow",
        "Neon Street",
        "Paperclip",
        "Torii Sea",
    ];
    for name in names {
        snapshots.lock().unwrap().clear();
        visualizer
            .load_preset(Location::Builtin(name.into()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            feeder.pump();
            if snapshots
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.scene_name == name)
            {
                break;
            }
            assert!(Instant::now() < deadline, "timed out switching to {name}");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(visualizer.status().last_error.is_none());
    }
    let _ = visualizer.stop();
}

#[test]
fn the_device_tier_paces_frames_and_changes_without_a_restart() {
    let (visualizer, mut feeder, snapshots) = start();
    // Use a lightweight GPU scene so unoptimized debug-build CPU rasterization
    // does not cap the worker below 60 fps while verifying tier pacing.
    visualizer
        .load_preset(Location::Builtin("Armillary".into()))
        .unwrap();
    wait_for_frames(&mut feeder, &snapshots, 3);

    let count_over = |feeder: &mut Feeder, window: Duration| {
        snapshots.lock().unwrap().clear();
        let until = Instant::now() + window;
        while Instant::now() < until {
            feeder.pump();
            thread::sleep(Duration::from_millis(5));
        }
        snapshots.lock().unwrap().len()
    };

    // T0 draws at 30 fps even though the engine was started at 60.
    visualizer.set_viewport(640, 480, 0.15, DeviceTier::T0);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(visualizer.status().target_fps, 30);
    let slow = count_over(&mut feeder, Duration::from_millis(600));
    // 30 fps for 600 ms is 18 frames; allow scheduling slack but stay far below 60 fps.
    assert!(slow <= 25, "T0 drew {slow} frames in 600 ms");

    // A tier upgrade re-paces the running worker: no restart, back to the start fps.
    visualizer.set_viewport(1280, 720, 1.0, DeviceTier::T3);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(visualizer.status().target_fps, 60);
    let fast = count_over(&mut feeder, Duration::from_millis(600));
    // 60 fps for 600 ms is 36 frames.
    assert!(fast >= 25, "T3 drew only {fast} frames in 600 ms");
    assert!(fast > slow, "the tier change did not raise the rate");
    let _ = visualizer.stop();
}

#[test]
fn runtime_bindings_and_inspect_work() {
    let (visualizer, mut feeder, snapshots) = start();
    visualizer.set_inspecting(true);
    wait_for_frames(&mut feeder, &snapshots, 4);

    let inspect = visualizer.inspect().expect("inspect data");
    assert_eq!(inspect.scene, "Aquarium");

    visualizer
        .lab(LabCommand::RuntimeBindings(RUNTIME_TOML.to_string()))
        .unwrap();
    wait_for_error_state(&visualizer, &mut feeder, false);
    assert!(visualizer.status().last_error.is_none());

    visualizer
        .lab(LabCommand::RuntimeBindings("invalid = [toml".to_string()))
        .unwrap();
    wait_for_error_state(&visualizer, &mut feeder, true);
    assert!(visualizer.status().last_error.is_some());
    let _ = Path::new("");
    let _ = visualizer.stop();
}
