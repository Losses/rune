//! Test support for the built-in scenes' states: the inputs, params and shot a scene really gets in
//! its first frames with no music, and a hand-made [`UpdateContext`] to step a state with the
//! `build` input set to a value of the test's choosing.

use std::time::{Duration, Instant};

use crate::rhythm::Rhythm;
use crate::scene::inputs::MusicValues;
use crate::scene::rv::{
    CpuSurface, DeviceTier, FrameInfo, LookInfo, ShotInfo, UpdateContext, v2, v4,
};
use crate::scene::{FrameInput, Scene};

/// What a scene's state gets, but for the frame itself.
pub(crate) struct Parts {
    pub(crate) name: String,
    pub(crate) music: MusicValues,
    /// The inputs of a frame with no music. The last is `build`.
    pub(crate) inputs: Vec<f32>,
    pub(crate) params: Vec<f32>,
    pub(crate) shot: Vec<f32>,
    pub(crate) look: Vec<f32>,
    /// The `post` a scene starts each frame with.
    pub(crate) post: Vec<f32>,
}

/// The frame `index` of a run with no music: 60 frames a second on a small screen.
pub(crate) fn frame_input<'a>(
    rhythm: &'a Rhythm,
    base: Instant,
    index: u32,
    resolution: [f32; 2],
    tier: DeviceTier,
) -> FrameInput<'a> {
    let time = f64::from(index) / 60.0;
    FrameInput {
        time,
        rhythm,
        chart: None,
        song: (0.0, false),
        song_chart: None,
        song_seed: Some(42),
        accent: None,
        resolution,
        tier,
        covers_count: 0,
        wall: base + Duration::from_secs_f64(time),
        local_time: Some(12.0),
        cover_bytes: None,
        lyrics: None,
    }
}

impl Parts {
    /// The parts of the built-in scene `name`, as its first cold frame makes them.
    pub(crate) fn of(name: &str) -> Self {
        let source = crate::builtin::find(name).expect("a built-in scene").source;
        let mut scene = Scene::load_from(source, 48_000).expect("the scene loads");
        let rhythm = Rhythm::default();
        let step = scene.step(
            &frame_input(&rhythm, Instant::now(), 0, [480.0, 270.0], DeviceTier::T0),
            1.0,
        );
        Self {
            name: name.to_string(),
            music: step.music,
            inputs: step.inputs,
            params: step.params,
            shot: step.shot,
            look: step.look,
            post: step.post,
        }
    }

    /// The index of the `build` input.
    pub(crate) fn build_index(&self) -> usize {
        self.inputs.len() - 1
    }

    /// The inputs with `build` at `b`.
    pub(crate) fn inputs_at(&self, b: f32) -> Vec<f32> {
        let mut inputs = self.inputs.clone();
        let last = self.build_index();
        inputs[last] = b;
        inputs
    }

    /// The context of frame `index`, with `inputs` and a `post` to write in.
    pub(crate) fn ctx<'a>(
        &'a self,
        inputs: &'a [f32],
        post: &'a mut [f32],
        index: u32,
    ) -> UpdateContext<'a> {
        let dt = 1.0 / 60.0;
        let resolution = (480.0, 270.0);
        UpdateContext {
            frame: FrameInfo {
                time: index as f32 * dt,
                dt,
                index,
                first: index == 0,
                resolution: v2(resolution.0, resolution.1),
                aspect: resolution.0 / resolution.1,
                seed: 7,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier: DeviceTier::T0,
                song: 0.0,
                song_seed: 42,
            },
            music: &self.music,
            inputs,
            params: &self.params,
            shot: ShotInfo::from_floats(&self.shot),
            look: LookInfo::from_floats(&self.look),
            spectrum: &[],
            waveform: &[],
            post,
            chart: None,
            surface: None,
            cover_bytes: None,
            lyrics: None,
        }
    }
}

/// One frame of a run: what the state wrote out.
pub(crate) struct Out {
    pub(crate) state: Vec<f32>,
    pub(crate) post: Vec<f32>,
    pub(crate) surface: Option<CpuSurface>,
}

/// Steps `state` for `frames` frames. `plan` gives, for each frame, the value of `build` and the
/// number of cuts the shot has made by then.
pub(crate) fn run<S>(
    parts: &Parts,
    mut state: S,
    plan: impl Fn(u32) -> (f32, u32),
    frames: u32,
    update: impl Fn(&mut S, &mut UpdateContext) -> Vec<f32>,
) -> (S, Vec<Out>) {
    let mut outs = Vec::new();
    for index in 0..frames {
        let (b, cuts) = plan(index);
        let inputs = parts.inputs_at(b);
        let mut post = parts.post.clone();
        let mut ctx = parts.ctx(&inputs, &mut post, index);
        ctx.shot.cuts += cuts;
        let state_floats = update(&mut state, &mut ctx);
        let surface = ctx.surface.take();
        outs.push(Out {
            state: state_floats,
            post,
            surface,
        });
    }
    (state, outs)
}
