use crate::node::NodeContext;
use std::sync::Arc;
use tokio::sync::OnceCell;
use uuid::Uuid;

use anyhow::{Context, Result};
use tokio::sync::Mutex;

use ::playback::player::Playable;
use ::visualizer::lyrics::{
    LINE_LETTERS, LyricLine, LyricStyle, LyricWord, SONG_LINES, SongLyrics,
};
use ::visualizer::{
    Inspect, LabCommand, LabEvent, LabEventKind, LabTransition, Level, Location, PcmInput,
    SceneInputs,
};
use rinf::{RustSignal, RustSignalBinary};

use crate::{
    Session, Signal,
    messages::*,
    utils::{GlobalParams, LocalLibrary, ParamsExtractor},
    visualizer::provide_covers,
};
use std::result;
use tokio::sync as tokio_sync;
use tokio::task;

fn message_runtime_status(status: &::visualizer::Status) -> VisualizerRuntimeStatus {
    match status.transport {
        Some(transport) if status.running => VisualizerRuntimeStatus::Running {
            adapter: status.adapter.clone(),
            transport: transport.into(),
        },
        Some(transport) => VisualizerRuntimeStatus::Stopped {
            adapter: status.adapter.clone(),
            transport: transport.into(),
        },
        None => VisualizerRuntimeStatus::NotRunningYet,
    }
}

fn message_support(result: &Result<String, String>) -> VisualizerSupport {
    match result {
        Ok(adapter) => VisualizerSupport::Supported {
            adapter: adapter.clone(),
        },
        Err(problem) => VisualizerSupport::Unsupported {
            problem: problem.clone(),
        },
    }
}

/// Errors of the visualizer controls go to the status (`last_error`) and the Log page, under
/// `operation`, instead of crashing the request loop, since a missing scene or GPU is an ordinary
/// condition.
fn report(
    operation: &'static str,
    result: Result<()>,
    visualizer: &::visualizer::Visualizer,
) -> Result<Option<()>> {
    if let Err(e) = result {
        visualizer.report_error(operation, format!("{e:#}"));
    }
    Ok(Some(()))
}

/// Held through a start, a stop and a resize, which are handled concurrently: a surface that
/// replaces another sends a stop and then a start, and the start must wait for the stop to give
/// the audio back; a resize that lands while a start prepares its window must wait for the start,
/// or it finds nothing to resize and is lost.
static STARTING_OR_STOPPING: Mutex<()> = Mutex::const_new(());

impl ParamsExtractor for StartVisualizerRequest {
    type Params = (
        Arc<Mutex<dyn Playable>>,
        LocalLibrary,
        Option<Uuid>,
        Arc<NodeContext>,
    );

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        (
            Arc::clone(&all_params.player),
            LocalLibrary::from_global(all_params),
            all_params.library_id,
            all_params.node.clone(),
        )
    }
}

impl Signal for StartVisualizerRequest {
    type Params = (
        Arc<Mutex<dyn Playable>>,
        LocalLibrary,
        Option<Uuid>,
        Arc<NodeContext>,
    );
    type Response = ();

    async fn handle(
        &self,
        (player, library, library_id, node): Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = library.or_service()?;
        let _turn = STARTING_OR_STOPPING.lock().await;
        let library_id = match &library {
            Some(library) => {
                crate::visualizer_log::write_to(Arc::clone(&library.main_db));
                library.library_id
            }
            // A service library keeps no log on this device, and the binding of the playing
            // track's library finds the covers.
            None => {
                crate::visualizer_log::detach();
                library_id.context("The open service library has no id")?
            }
        };
        provide_covers(&node, library_id, player.lock().await.get_status().item);
        let tap = player.lock().await.pcm_tap();
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        // A restart: take the audio back from the running visualizer first.
        if let Some(input) = visualizer.stop() {
            // Restore the consumer back to the tap, just like StopVisualizerRequest does.
            // The callback (on_consumer_abandoned) is no longer used for restarting.
            tap.restore_consumer(input.consumer);
        }
        let Some((consumer, marks)) = tap.take_consumer_with_marks() else {
            return report(
                "start",
                Err(anyhow::anyhow!("The PCM tap is in use")),
                &visualizer,
            );
        };
        tap.set_enabled(true);
        let on_consumer_abandoned = {
            let tap = Arc::clone(&tap);
            move || {
                // The new ring has marks of its own.
                tap.take_consumer_with_marks().map(|(consumer, marks)| {
                    let starts: visualizer::TrackStarts =
                        Box::new(move |count, starts| marks.consume(count, starts));
                    (consumer, starts)
                })
            }
        };
        let input = PcmInput {
            consumer,
            channels: tap.channels(),
            sample_rate: tap.sample_rate(),
            track_starts: Box::new(move |count, starts| marks.consume(count, starts)),
            on_consumer_abandoned: Box::new(on_consumer_abandoned),
        };
        visualizer.set_frame_listener(Some(Arc::new(|snapshot| {
            // Publish GPU-scene snapshots unconditionally (not gated on
            // `has_active_renderers()`) so the initial still frame emitted
            // while paused is already present when `RuneGlTextureView` mounts.
            if !snapshot.is_cover_wall && snapshot.surface.is_none() {
                visualizer_gl::state::publish_snapshot(Arc::new(snapshot.clone()));
            }
            let (signal, surface_rgba) = VisualizerFrameSignal::from_snapshot(snapshot);
            signal.send_signal_to_dart(surface_rgba);
        })));
        visualizer.set_music_listener(Some(Arc::new(|music| {
            VisualizerMusicSignal { music }.send_signal_to_dart();
        })));
        visualizer.set_covers_listener(Some(Arc::new(|payload| {
            visualizer_gl::state::publish_covers(Arc::new(payload));
        })));
        let result = visualizer.start(input, dart_signal.fps);
        if result.is_err() {
            visualizer.set_frame_listener(None);
            visualizer.set_music_listener(None);
            visualizer.set_covers_listener(None);
            tap.set_enabled(false);
            return report("start", result, &visualizer);
        }
        Ok(Some(()))
    }
}

impl ParamsExtractor for StopVisualizerRequest {
    type Params = (Arc<Mutex<dyn Playable>>, Arc<NodeContext>);

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        (Arc::clone(&all_params.player), all_params.node.clone())
    }
}

impl Signal for StopVisualizerRequest {
    type Params = (Arc<Mutex<dyn Playable>>, Arc<NodeContext>);
    type Response = ();

    async fn handle(
        &self,
        (player, node): Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let _turn = STARTING_OR_STOPPING.lock().await;
        let tap = player.lock().await.pcm_tap();
        tap.set_enabled(false);
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        visualizer.set_frame_listener(None);
        visualizer.set_music_listener(None);
        visualizer.set_covers_listener(None);
        visualizer_gl::state::clear_snapshot();
        visualizer_gl::state::clear_covers();
        if let Some(input) = visualizer.stop() {
            tap.restore_consumer(input.consumer);
        }
        Ok(Some(()))
    }
}

impl ParamsExtractor for SetVisualizerAccentRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerAccentRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        visualizer.set_accent(dart_signal.argb);
        Ok(Some(()))
    }
}

impl ParamsExtractor for SetVisualizerLyricsRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerLyricsRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        node.node_visualizer()
            .visualizer()
            .set_lyrics(song_lyrics(dart_signal));
        Ok(Some(()))
    }
}

/// The lyrics of `request` as the visualizer takes them; none without a line that has a time.
fn song_lyrics(request: &SetVisualizerLyricsRequest) -> Option<SongLyrics> {
    let seconds = |ms: i32| ms as f32 / 1000.0;
    let lines: Vec<LyricLine> = request
        .lines
        .iter()
        .take(SONG_LINES)
        .map(|line| {
            let mut left = LINE_LETTERS;
            let words = line.sections.iter().take(LINE_LETTERS).map(|word| {
                let text: String = word.content.chars().take(left).collect();
                left -= text.chars().count();
                LyricWord {
                    start: seconds(word.start_time),
                    end: seconds(word.end_time),
                    text,
                }
            });
            LyricLine {
                start: seconds(line.start_time),
                end: seconds(line.end_time),
                words: words.collect(),
            }
        })
        .collect();
    let timed = lines.iter().any(|l| l.start > 0.0 || l.end > 0.0);
    timed.then_some(SongLyrics {
        style: if request.standing {
            LyricStyle::Standing
        } else {
            LyricStyle::Projected
        },
        lines,
    })
}

impl ParamsExtractor for SetVisualizerVisibleRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerVisibleRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        visualizer.set_visible(dart_signal.visible);
        visualizer.set_followed(dart_signal.followed);
        Ok(Some(()))
    }
}

impl ParamsExtractor for SetVisualizerViewportRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerViewportRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        visualizer.set_viewport(
            dart_signal.width,
            dart_signal.height,
            dart_signal.quality,
            dart_signal.tier.into(),
        );
        Ok(Some(()))
    }
}

impl ParamsExtractor for LoadVisualizerPresetRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for LoadVisualizerPresetRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        let location = Location::parse(&dart_signal.path);
        // A page may choose the scene just before it starts the visualizer.
        let _turn = STARTING_OR_STOPPING.lock().await;
        let loaded = if visualizer.status().running {
            visualizer.load_preset(location)
        } else {
            visualizer.start_with(&location)
        };
        report("load_scene", loaded, &visualizer)
    }
}

impl ParamsExtractor for NextVisualizerPresetRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for NextVisualizerPresetRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        report("switch_scene", visualizer.next_preset(), &visualizer)
    }
}

impl ParamsExtractor for PreviousVisualizerPresetRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for PreviousVisualizerPresetRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        report("switch_scene", visualizer.previous_preset(), &visualizer)
    }
}

impl ParamsExtractor for RandomVisualizerPresetRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for RandomVisualizerPresetRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        report("switch_scene", visualizer.random_preset(), &visualizer)
    }
}

impl ParamsExtractor for VisualizerStatusRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for VisualizerStatusRequest {
    type Params = Arc<NodeContext>;
    type Response = VisualizerStatusResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        let status = visualizer.status();
        Ok(Some(VisualizerStatusResponse {
            call_id: None,
            runtime: message_runtime_status(&status),
            target_fps: status.target_fps,
            measured_fps: status.measured_fps,
            preset_name: status.preset_name,
            preset_path: status.preset_path,
            preset_count: u32::try_from(status.preset_count).unwrap_or(u32::MAX),
            inputs: status.inputs.into(),
            last_error: status.last_error,
        }))
    }
}

impl ParamsExtractor for ListVisualizerCreditsRequest {
    type Params = ();

    fn extract_params(&self, _all_params: &GlobalParams) -> Self::Params {}
}

impl Signal for ListVisualizerCreditsRequest {
    type Params = ();
    type Response = ListVisualizerCreditsResponse;

    async fn handle(
        &self,
        _: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let credits = ::visualizer::builtin_credits()
            .into_iter()
            .map(|credit| VisualizerCredit {
                scene: credit.scene,
                assets: credit.assets,
            })
            .collect();
        Ok(Some(ListVisualizerCreditsResponse {
            call_id: None,
            credits,
        }))
    }
}

impl ParamsExtractor for SetVisualizerScenesRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerScenesRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        let parse = |paths: &[String]| paths.iter().map(|path| Location::parse(path)).collect();
        visualizer.set_scene_choice(parse(&dart_signal.order), parse(&dart_signal.disabled));
        if let Some(last) = &dart_signal.last {
            visualizer.resume_from(Location::parse(last));
        }
        Ok(Some(()))
    }
}

/// Every scene the visualizer lists now.
fn scene_entries(visualizer: &::visualizer::Visualizer) -> Vec<VisualizerPresetEntry> {
    visualizer
        .list_presets()
        .into_iter()
        .map(|info| VisualizerPresetEntry {
            name: info.name,
            path: info.location.to_string(),
            group: info.group,
            builtin: matches!(info.location, Location::Builtin(_)),
            inputs: match info.inputs {
                SceneInputs::Spectrum => VisualizerSceneInputs::Spectrum,
                SceneInputs::SpectrumAndChart => VisualizerSceneInputs::SpectrumAndChart,
            },
        })
        .collect()
}

impl ParamsExtractor for SetVisualizerLogRequest {
    type Params = LocalLibrary;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        LocalLibrary::from_global(all_params)
    }
}

impl Signal for SetVisualizerLogRequest {
    type Params = LocalLibrary;
    type Response = ();

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = library.or_service()?;
        crate::visualizer_log::set_diagnostics(dart_signal.enabled);
        match library {
            Some(library) => crate::visualizer_log::write_to(Arc::clone(&library.main_db)),
            None => crate::visualizer_log::detach(),
        }
        Ok(Some(()))
    }
}

/// What [`visualizer::probe_gpu`] found, once: the GPU does not change while the app runs.
static GPU: tokio_sync::OnceCell<result::Result<String, String>> = OnceCell::const_new();

impl ParamsExtractor for VisualizerSupportRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for VisualizerSupportRequest {
    type Params = Arc<NodeContext>;
    type Response = VisualizerSupportResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        let gpu = GPU
            .get_or_init(|| async {
                let probed = task::spawn_blocking(::visualizer::probe_gpu).await;
                let gpu = match probed {
                    Ok(Ok(adapter)) => Ok(adapter),
                    Ok(Err(e)) => Err(format!("{e:#}")),
                    Err(e) => Err(format!("The GPU probe failed: {e}")),
                };
                match &gpu {
                    Ok(adapter) => {
                        log::info!("The visualizer can run on {adapter}");
                        crate::visualizer_log::diagnostic(
                            "probe_gpu",
                            format!("The visualizer can run on {adapter}"),
                        );
                    }
                    Err(problem) => {
                        log::error!("The visualizer cannot run: {problem}");
                        crate::visualizer_log::error("probe_gpu", problem.clone());
                    }
                }
                gpu
            })
            .await;
        Ok(Some(VisualizerSupportResponse {
            call_id: None,
            support: message_support(gpu),
            inputs: visualizer.status().inputs.into(),
        }))
    }
}

impl ParamsExtractor for ListVisualizerPresetsRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for ListVisualizerPresetsRequest {
    type Params = Arc<NodeContext>;
    type Response = ListVisualizerPresetsResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        Ok(Some(ListVisualizerPresetsResponse {
            call_id: None,
            presets: scene_entries(&Arc::clone(node.node_visualizer().visualizer())),
        }))
    }
}

impl ParamsExtractor for SetVisualizerLabRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetVisualizerLabRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        visualizer.set_inspecting(dart_signal.enabled);
        Ok(Some(()))
    }
}

impl From<VisualizerLabLevel> for Level {
    fn from(level: VisualizerLabLevel) -> Self {
        match level {
            VisualizerLabLevel::A => Self::A,
            VisualizerLabLevel::B => Self::B,
            VisualizerLabLevel::C => Self::C,
        }
    }
}

impl From<Level> for VisualizerLabLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::A => Self::A,
            Level::B => Self::B,
            Level::C => Self::C,
        }
    }
}

impl From<VisualizerLabTransition> for LabTransition {
    fn from(transition: VisualizerLabTransition) -> Self {
        match transition {
            VisualizerLabTransition::Fade => Self::Fade,
            VisualizerLabTransition::Dissolve => Self::Dissolve,
            VisualizerLabTransition::Flash => Self::Flash,
            VisualizerLabTransition::Glitch => Self::Glitch,
            VisualizerLabTransition::Mosaic => Self::Mosaic,
        }
    }
}

impl From<VisualizerLabCommand> for LabCommand {
    fn from(command: VisualizerLabCommand) -> Self {
        match command {
            VisualizerLabCommand::Cut => Self::Cut,
            VisualizerLabCommand::Shot { index } => Self::Shot(index),
            VisualizerLabCommand::Look { index } => Self::Look(index),
            VisualizerLabCommand::CutDressed { transition } => Self::CutDressed(transition.into()),
            VisualizerLabCommand::Flare => Self::Flare,
            VisualizerLabCommand::Leak => Self::Leak,
            VisualizerLabCommand::LensGlitch => Self::LensGlitch,
            VisualizerLabCommand::LensMosaic => Self::LensMosaic,
            VisualizerLabCommand::ForceLevel { level } => Self::ForceLevel(level.map(Into::into)),
            VisualizerLabCommand::Burst => Self::Burst,
        }
    }
}

impl ParamsExtractor for VisualizerLabCommandRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for VisualizerLabCommandRequest {
    type Params = Arc<NodeContext>;
    type Response = ();

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        // A visualizer that is not running has nothing to tell.
        if let Err(e) = visualizer.lab(dart_signal.command.clone().into()) {
            log::warn!("The visualizer lab command was dropped: {e:#}");
        }
        Ok(Some(()))
    }
}

/// The lab's events as messages; an event of a kind this build does not know is left out.
fn lab_event(event: LabEvent) -> Option<VisualizerLabEvent> {
    let kind = match event.kind {
        LabEventKind::Cut {
            shot,
            size,
            fill,
            strong,
            dress,
            first,
            ..
        } => VisualizerLabEventKind::Cut {
            shot,
            size: size.into(),
            fill,
            strong,
            dress,
            first,
        },
        LabEventKind::Look { look } => VisualizerLabEventKind::Look { look },
        LabEventKind::Moment { strength, effect } => VisualizerLabEventKind::Moment {
            strength: strength.into(),
            effect,
        },
        _ => return None,
    };
    Some(VisualizerLabEvent {
        time: event.time,
        kind,
    })
}

/// The live readout of a frame the visualizer saw.
fn lab_now(inspect: Inspect) -> VisualizerLabNow {
    let overrides = inspect.overrides;
    VisualizerLabNow {
        director: inspect.director.map(|director| VisualizerLabDirector {
            shot_index: director.shot_index,
            held: director.held,
            shots: director
                .shots
                .into_iter()
                .map(|shot| VisualizerLabShot {
                    name: shot.name,
                    size: shot.size.into(),
                })
                .collect(),
        }),
        looks: inspect.looks.map(|looks| VisualizerLabLooks {
            names: looks.names,
            on: looks.on,
            held: looks.held,
        }),
        effects: VisualizerLabEffects {
            cut: inspect.effects.cut,
            lens: inspect.effects.lens,
        },
        forced_level: overrides.level.map(Into::into),
    }
}

fn message_plan(plan: &::visualizer::SongPlan) -> VisualizerPlan {
    VisualizerPlan {
        length: plan.length,
        sections: plan
            .sections
            .iter()
            .zip(facts_of_sections(plan.sections.len(), &plan.profile))
            .map(|(section, facts)| VisualizerPlanSection {
                start: section.start,
                end: section.end,
                label: section.label.clone(),
                tier: section.tier.into(),
                facts,
            })
            .collect(),
        cuts: plan
            .cuts
            .iter()
            .map(|cut| VisualizerPlanCut {
                time: cut.time,
                shot: cut.shot.clone(),
                size: cut.size.into(),
                fill: cut.fill,
                strong: cut.strong,
                dress: cut.dress.clone(),
                first: cut.first,
            })
            .collect(),
        looks: plan
            .looks
            .iter()
            .map(|look| VisualizerPlanLook {
                time: look.time,
                look: look.look.clone(),
            })
            .collect(),
        moments: plan
            .moments
            .iter()
            .map(|moment| VisualizerPlanMoment {
                time: moment.time,
                strength: moment.strength.into(),
                effect: moment.effect.clone(),
            })
            .collect(),
        series: plan.series.as_ref().map(|series| VisualizerPlanSeries {
            columns_version: series.columns_version,
            rate: ::visualizer::LAB_RATE,
            buckets: series.buckets,
            values: series.values.clone(),
        }),
        profile: Some(message_profile(&plan.profile)),
    }
}

/// The facts of each of `count` sections of a plan, in order; none for a section that the
/// profile has no entry for.
fn facts_of_sections(
    count: usize,
    profile: &::visualizer::SongProfile,
) -> Vec<Option<VisualizerSectionFacts>> {
    (0..count)
        .map(|index| profile.sections.get(index).map(message_section_facts))
        .collect()
}

fn message_section_facts(facts: &::visualizer::SectionFacts) -> VisualizerSectionFacts {
    VisualizerSectionFacts {
        bpm: facts.bpm,
        bpm_start: facts.bpm_start,
        bpm_end: facts.bpm_end,
        meter: facts.meter.map(|meter| meter.to_string()),
        meter_changes: facts.meter_changes,
        loudness_lu: facts.loudness_lu,
        energy: facts.energy,
        drums: facts.drums,
        lift: facts.lift,
        tempo_shift: facts.tempo_shift,
        meter_shift: facts.meter_shift,
        roll: facts.roll.as_ref().map(message_kick_roll),
        feel_hz: facts.feel_hz,
        visual_pace_divisor: facts.visual_pace_divisor,
    }
}

fn message_kick_roll(roll: &::visualizer::KickRollFact) -> VisualizerKickRoll {
    VisualizerKickRoll {
        start: roll.start as f32,
        end: roll.end as f32,
        k: u32::from(roll.k),
        bpm: roll.bpm as f32,
        measured_bpm: roll.measured_bpm as f32,
        strength: roll.strength as f32,
    }
}

fn message_profile(profile: &::visualizer::SongProfile) -> VisualizerSongProfile {
    use ::visualizer::TempoState;
    VisualizerSongProfile {
        bpm: profile.bpm,
        tempo_state: match profile.tempo_state {
            TempoState::Free => VisualizerTempoState::Free,
            TempoState::Steady => VisualizerTempoState::Steady,
            TempoState::Shifting => VisualizerTempoState::Shifting,
        },
        tempo_confidence: profile.tempo_confidence,
        meter: profile.meter.map(|meter| meter.to_string()),
        meter_variable: profile.meter_variable,
        feel_hz: profile.feel_hz,
        dynamics: profile.dynamics,
        lra_lu: profile.lra_lu,
        drum_weight: profile.drum_weight,
        drumless: profile.drumless,
        visual_pace_divisor: profile.visual_pace_divisor,
        percussive: profile.percussive,
        kick_rolls: profile.kick_rolls.iter().map(message_kick_roll).collect(),
    }
}

fn message_song_info(info: &crate::visualizer::LabSongInfo) -> VisualizerSongInfo {
    let value = |(name, value): &(String, f64)| VisualizerToneValue {
        name: name.clone(),
        value: *value as f32,
    };
    VisualizerSongInfo {
        tone: info.tone.as_ref().map(|tone| VisualizerSongTone {
            tones: tone.tones.iter().map(value).collect(),
            channels: tone
                .channels
                .iter()
                .map(|channel| VisualizerToneChannel {
                    slug: channel.slug.clone(),
                    name: channel.name.clone(),
                    mood: channel.mood,
                    score: channel.score as f32,
                    threshold: channel.threshold as f32,
                })
                .collect(),
            tags: tone.tags.iter().map(value).collect(),
            calibrated_model: tone.calibrated_model,
        }),
        prior: match info.prior {
            crate::visualizer::LabPriorState::DspOnly => VisualizerPriorState::DspOnly,
            crate::visualizer::LabPriorState::Given {
                acoustic_solo,
                confidence,
                used,
            } => VisualizerPriorState::Given {
                acoustic_solo,
                confidence,
                used,
            },
        },
    }
}

impl ParamsExtractor for VisualizerLabRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for VisualizerLabRequest {
    type Params = Arc<NodeContext>;
    type Response = VisualizerLabResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        let inspect = visualizer.inspect();
        // The samples are drained before the catalogue is read: a switch between the two calls
        // leaves samples of the old catalogue, which the app resets, not ones it would drop.
        let samples = visualizer.drain_lab_samples();
        let columns = visualizer
            .lab_columns()
            .filter(|columns| columns.version != dart_signal.columns_version)
            .map(|columns| VisualizerLabColumns {
                version: columns.version,
                rate: ::visualizer::LAB_RATE,
                columns: columns
                    .columns
                    .iter()
                    .map(|column| VisualizerLabColumn {
                        id: column.id.clone(),
                        name: column.name.clone(),
                        group: column.group.into(),
                        kind: column.kind.into(),
                        lo: column.lo,
                        hi: column.hi,
                        unit: column.unit.clone(),
                        categories: column.categories.clone(),
                        plan: column.plan.into(),
                        binds: column.binds.clone(),
                        rest: column.rest,
                    })
                    .collect(),
            });
        Ok(Some(VisualizerLabResponse {
            call_id: None,
            inspecting: visualizer.is_inspecting(),
            song_time: inspect
                .as_ref()
                .map_or(0.0, |inspect| f64::from(inspect.music.time)),
            plan_version: node.node_visualizer().lab_version(),
            events: visualizer
                .drain_lab_events()
                .into_iter()
                .filter_map(lab_event)
                .collect(),
            now: inspect.map(lab_now),
            columns,
            samples: samples
                .into_iter()
                .map(|sample| VisualizerLabSample {
                    bucket: sample.bucket,
                    columns_version: sample.columns_version,
                    values: sample.values,
                })
                .collect(),
        }))
    }
}

impl ParamsExtractor for VisualizerPlanRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for VisualizerPlanRequest {
    type Params = Arc<NodeContext>;
    type Response = VisualizerPlanResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        _dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let visualizer = Arc::clone(node.node_visualizer().visualizer());
        // The version first: a plan made in between is then fetched again for its own version.
        // The version is the plan's and the song info's together (see `lab_version`).
        let version = node.node_visualizer().lab_version();
        let plan = visualizer.plan().map(|plan| message_plan(&plan));
        let song = node
            .node_visualizer()
            .song_info_for(visualizer.playing_song_name().as_deref())
            .map(|info| message_song_info(&info));
        Ok(Some(VisualizerPlanResponse {
            call_id: None,
            version,
            plan,
            song,
        }))
    }
}

#[cfg(test)]
mod tests {
    use visualizer::Status;
    use visualizer::Transport;
    use visualizer::{ColumnGroup, ColumnKind, ColumnPlan, DeviceTier, ShotSize, Strength, Tier};

    use crate::Signal;
    use crate::messages::{
        LyricContentLine, LyricContentLineSection, SetVisualizerLyricsRequest,
        VisualizerDeviceTier, VisualizerLabColumnGroup, VisualizerLabColumnKind,
        VisualizerLabColumnPlan, VisualizerMomentStrength, VisualizerRuntimeStatus,
        VisualizerSectionTier, VisualizerShotSize, VisualizerSupport, VisualizerTransport,
    };
    use crate::node::NodeContext;

    use super::Arc;
    use super::{
        LINE_LETTERS, LyricStyle, VisualizerStatusRequest, message_runtime_status, message_support,
    };

    #[test]
    fn lyrics_are_taken_in_seconds_and_only_with_times() {
        let line = |start_time, end_time| LyricContentLine {
            start_time,
            end_time,
            sections: vec![LyricContentLineSection {
                start_time,
                end_time,
                content: "words".into(),
            }],
        };
        let taken = |lines, standing| {
            super::song_lyrics(&SetVisualizerLyricsRequest {
                lines,
                standing,
                call_id: None,
            })
        };
        let lyrics = taken(vec![line(0, 1500), line(1500, 2250)], true).unwrap();
        assert_eq!(lyrics.style, LyricStyle::Standing);
        assert_eq!((lyrics.lines[1].start, lyrics.lines[1].end), (1.5, 2.25));
        assert_eq!(lyrics.lines[1].words[0].text, "words");
        assert_eq!(
            taken(vec![line(10, 20)], false).unwrap().style,
            LyricStyle::Projected
        );
        let mut long = line(1, 2);
        long.sections[0].content = "a".repeat(LINE_LETTERS - 1);
        long.sections = vec![long.sections[0].clone(); LINE_LETTERS + 9];
        let words = &taken(vec![long], false).unwrap().lines[0].words;
        let letters: Vec<usize> = words.iter().map(|w| w.text.len()).collect();
        assert_eq!(letters[..3], [LINE_LETTERS - 1, 1, 0]);
        assert_eq!(letters.len(), LINE_LETTERS);
        assert!(taken(Vec::new(), false).is_none());
        assert!(taken(vec![line(0, 0), line(0, 0)], false).is_none());
    }

    #[test]
    fn visualizer_support_handler_encodes_each_case() {
        assert_eq!(
            message_support(&Ok("Adapter".into())),
            VisualizerSupport::Supported {
                adapter: "Adapter".into()
            }
        );
        assert_eq!(
            message_support(&Err("No GPU".into())),
            VisualizerSupport::Unsupported {
                problem: "No GPU".into()
            }
        );
    }

    #[test]
    fn hub_choice_messages_follow_visualizer_enums() {
        for (source, message) in [
            (ShotSize::Wide, VisualizerShotSize::Wide),
            (ShotSize::Medium, VisualizerShotSize::Medium),
            (ShotSize::Close, VisualizerShotSize::Close),
            (ShotSize::Detail, VisualizerShotSize::Detail),
            (ShotSize::Top, VisualizerShotSize::Top),
        ] {
            assert_eq!(VisualizerShotSize::from(source), message);
        }
        for (source, message) in [
            (Strength::Medium, VisualizerMomentStrength::Medium),
            (Strength::Strong, VisualizerMomentStrength::Strong),
        ] {
            assert_eq!(VisualizerMomentStrength::from(source), message);
        }
        for (source, message) in [
            (ColumnGroup::Director, VisualizerLabColumnGroup::Director),
            (ColumnGroup::Looks, VisualizerLabColumnGroup::Looks),
            (ColumnGroup::Signals, VisualizerLabColumnGroup::Signals),
            (ColumnGroup::Inputs, VisualizerLabColumnGroup::Inputs),
        ] {
            assert_eq!(VisualizerLabColumnGroup::from(source), message);
        }
        for (source, message) in [
            (ColumnKind::Number, VisualizerLabColumnKind::Number),
            (ColumnKind::Event, VisualizerLabColumnKind::Event),
            (ColumnKind::Bool, VisualizerLabColumnKind::Bool),
            (ColumnKind::Category, VisualizerLabColumnKind::Category),
            (ColumnKind::Phase, VisualizerLabColumnKind::Phase),
        ] {
            assert_eq!(VisualizerLabColumnKind::from(source), message);
        }
        for (source, message) in [
            (ColumnPlan::Yes, VisualizerLabColumnPlan::Yes),
            (ColumnPlan::No, VisualizerLabColumnPlan::No),
        ] {
            assert_eq!(VisualizerLabColumnPlan::from(source), message);
        }
        for (source, message) in [
            (Tier::Quiet, VisualizerSectionTier::Quiet),
            (Tier::Normal, VisualizerSectionTier::Normal),
            (Tier::High, VisualizerSectionTier::High),
        ] {
            assert_eq!(VisualizerSectionTier::from(source), message);
        }
        for (source, message) in [
            (DeviceTier::T0, VisualizerDeviceTier::T0),
            (DeviceTier::T1, VisualizerDeviceTier::T1),
            (DeviceTier::T2, VisualizerDeviceTier::T2),
            (DeviceTier::T3, VisualizerDeviceTier::T3),
        ] {
            assert_eq!(VisualizerDeviceTier::from(source), message);
            assert_eq!(DeviceTier::from(message), source);
        }
    }

    #[test]
    fn visualizer_status_handler_encodes_started_runtime_states() {
        let status = |running, transport| visualizer::Status {
            running,
            adapter: "Adapter".into(),
            transport: Some(transport),
            ..Default::default()
        };
        let (engine_transport, wire_transport) =
            (Transport::FlutterShader, VisualizerTransport::FlutterShader);
        assert_eq!(
            message_runtime_status(&status(true, engine_transport)),
            VisualizerRuntimeStatus::Running {
                adapter: "Adapter".into(),
                transport: wire_transport,
            }
        );
        assert_eq!(
            message_runtime_status(&status(false, engine_transport)),
            VisualizerRuntimeStatus::Stopped {
                adapter: "Adapter".into(),
                transport: wire_transport,
            }
        );
        assert_eq!(
            message_runtime_status(&Status::default()),
            VisualizerRuntimeStatus::NotRunningYet
        );
    }

    #[tokio::test]
    async fn visualizer_status_handler_returns_the_render_thread_state() {
        // For this test to work with the node-based handler, we need a node.
        // Since we're in a test and don't have a full node setup, we use the global VISUALIZER
        // which is what the app node uses in production.
        // The handler will use the node's visualizer, which for the app node is VISUALIZER.
        // So we can create a minimal node for testing.
        use crate::node::NodeContext;
        use crate::server::utils::device::RunMode;
        use crate::utils::Broadcaster;

        #[derive(Default)]
        struct TestBroadcaster;
        impl Broadcaster for TestBroadcaster {
            fn broadcast(&self, _message: &dyn crate::utils::RinfRustSignal) {}
        }

        // Create a test node with the global visualizer
        // This simulates the app node in production
        let dir = tempfile::tempdir().unwrap();
        crate::test_node::disable_media_server(dir.path()).ok();
        let path = dir.path().to_string_lossy();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(TestBroadcaster),
            false,
            RunMode::App,
            Arc::clone(&crate::visualizer::VISUALIZER),
        )
        .await
        .unwrap();

        let request = VisualizerStatusRequest { call_id: None };
        let response = request.handle(node, None, &request).await.unwrap().unwrap();
        assert_eq!(
            response.runtime,
            message_runtime_status(&crate::visualizer::VISUALIZER.status())
        );
    }

    /// Regression test for issue #497: handlers route through the node's visualizer,
    /// not the global VISUALIZER. Each node maintains its own inspecting state, and the
    /// SetVisualizerLabRequest handler affects only the targeted node's visualizer.
    #[tokio::test]
    async fn visualizer_controls_use_node_instance() {
        use crate::server::utils::device::RunMode;
        use crate::utils::Broadcaster;
        use ::visualizer::Visualizer;

        #[derive(Default)]
        struct TestBroadcaster;
        impl Broadcaster for TestBroadcaster {
            fn broadcast(&self, _message: &dyn crate::utils::RinfRustSignal) {}
        }

        // Save the original global VISUALIZER state to verify it remains unchanged
        let original_global_inspecting = crate::visualizer::VISUALIZER.is_inspecting();
        let original_global_preset_dirs = crate::visualizer::VISUALIZER.list_presets();

        // Create two separate visualizers
        let visualizer1 = Arc::new(Visualizer::new());
        let visualizer2 = Arc::new(Visualizer::new());

        // Create nodes with different visualizers and separate folders
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        crate::test_node::disable_media_server(dir1.path()).ok();
        crate::test_node::disable_media_server(dir2.path()).ok();
        let path1 = dir1.path().to_string_lossy();
        let path2 = dir2.path().to_string_lossy();

        let node1 = NodeContext::new(
            &path1,
            &path1,
            Arc::new(TestBroadcaster),
            false,
            RunMode::App,
            Arc::clone(&visualizer1),
        )
        .await
        .unwrap();

        let node2 = NodeContext::new(
            &path2,
            &path2,
            Arc::new(TestBroadcaster),
            false,
            RunMode::App,
            Arc::clone(&visualizer2),
        )
        .await
        .unwrap();

        // Verify that the nodes have different visualizers
        let node1_vis = Arc::clone(node1.node_visualizer().visualizer());
        let node2_vis = Arc::clone(node2.node_visualizer().visualizer());
        assert!(!Arc::ptr_eq(&node1_vis, &node2_vis));

        // Test: different values per node - inspecting state
        node1_vis.set_inspecting(true);
        node2_vis.set_inspecting(true);
        assert!(node1_vis.is_inspecting());
        assert!(node2_vis.is_inspecting());

        // Test: SetVisualizerLabRequest through handler affects only node1
        // Node1 starts true, node2 starts true
        let request = crate::messages::SetVisualizerLabRequest {
            enabled: false,
            call_id: None,
        };
        request
            .handle(Arc::clone(&node1), None, &request)
            .await
            .unwrap();
        // Node1 should now be false, node2 should remain unchanged (true)
        assert!(!node1_vis.is_inspecting());
        assert!(node2_vis.is_inspecting());

        // Now set node1 to false and node2 to true
        node1_vis.set_inspecting(false);
        node2_vis.set_inspecting(true);
        assert!(!node1_vis.is_inspecting());
        assert!(node2_vis.is_inspecting());

        // Apply request to node2
        let request2 = crate::messages::SetVisualizerLabRequest {
            enabled: false,
            call_id: None,
        };
        request2
            .handle(Arc::clone(&node2), None, &request2)
            .await
            .unwrap();
        // Node2 should now be false, node1 should remain unchanged (false)
        assert!(!node1_vis.is_inspecting());
        assert!(!node2_vis.is_inspecting());

        // Test: global VISUALIZER remains unchanged
        assert_eq!(
            crate::visualizer::VISUALIZER.is_inspecting(),
            original_global_inspecting
        );
        assert_eq!(
            crate::visualizer::VISUALIZER.list_presets(),
            original_global_preset_dirs
        );
    }

    fn profile_of(sections: usize) -> ::visualizer::SongProfile {
        let mut profile = ::visualizer::SongProfile::default();
        profile.sections = (0..sections)
            .map(|i| {
                let mut facts = ::visualizer::SectionFacts::default();
                facts.energy = 0.25 * (i + 1) as f32;
                facts.bpm = Some(100.0 + i as f32);
                facts
            })
            .collect();
        profile
    }

    #[test]
    fn message_plan_carries_each_sections_facts_in_order() {
        let facts = super::facts_of_sections(2, &profile_of(2));
        let read: Vec<_> = facts
            .iter()
            .map(|f| f.as_ref().map(|f| (f.energy, f.bpm)))
            .collect();
        assert_eq!(read, [Some((0.25, Some(100.0))), Some((0.5, Some(101.0)))]);
        let profile = super::message_profile(&profile_of(2));
        assert_eq!(
            profile.tempo_state,
            crate::messages::VisualizerTempoState::Free
        );
    }

    #[test]
    fn kick_rolls_reach_the_message_of_the_song_and_of_its_section() {
        let mut roll = ::visualizer::KickRollFact::default();
        roll.start = 1.5;
        roll.end = 9.0;
        roll.k = 4;
        roll.bpm = 667.0;
        roll.measured_bpm = 661.0;
        roll.strength = 0.75;
        let mut profile = profile_of(2);
        profile.kick_rolls = vec![roll.clone()];
        profile.sections[1].roll = Some(roll);
        let message = super::message_profile(&profile);
        assert_eq!(message.kick_rolls.len(), 1);
        assert_eq!(message.kick_rolls[0].k, 4);
        assert_eq!(message.kick_rolls[0].measured_bpm, 661.0);
        let facts = super::facts_of_sections(2, &profile);
        assert_eq!(facts[0].as_ref().unwrap().roll, None);
        let roll = facts[1].as_ref().unwrap().roll.as_ref().unwrap();
        assert_eq!((roll.start, roll.end, roll.bpm), (1.5, 9.0, 667.0));
    }

    #[test]
    fn a_plan_without_profile_sections_leaves_facts_out() {
        let facts = super::facts_of_sections(2, &profile_of(1));
        assert!(facts[0].is_some() && facts[1].is_none());
        assert!(
            super::facts_of_sections(2, &Default::default())
                .iter()
                .all(Option::is_none)
        );
    }
}
