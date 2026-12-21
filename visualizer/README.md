# Visualizer engine

The `visualizer` crate drives Rune's eleven built-in music visualizers (`Aquarium`, `Armillary`, `Bellamy`, `City Craft`, `CRT Wall`, `Emoji Tunnel`, `Endless Subway`, `Growth`, `Neon Street`, `Paperclip`, `Torii Sea`) using a pure-CPU analysis, choreography, and camera director pipeline. All GPU shading runs directly inside Flutter via cross-platform `FragmentProgram` shaders (`lib/shaders/visualizer/`).

## Architecture

- **Pure-CPU `visualizer` crate**:
  - Reads built-in scene manifests from `visualizer/scenes/<name>/scene.toml` (embedded at build time via `build.rs` in `builtin.rs`).
  - Evaluates audio spectrum/waveform features, rhythm/beat tracking (`src/rhythm.rs`), offline chart analysis (`chart_analyzer`), `[[input]]`/`[[bind]]` curves, `[[shot]]`/`[[burst]]` camera framing, `[[look]]` palettes, `[post]` curves, and transition state machines (`src/transition.rs`).
  - Publishes compact per-frame snapshots (`FrameSnapshot` -> `VisualizerFrameSignal`) and album cover payloads (`CoverPayload` -> `VisualizerCoversSignal`) over `rinf` (`native/hub/src/handlers/visualizer.rs`).
- **Flutter `ShaderGraphRenderer` (`lib/widgets/visualizer/engine/`)**:
  - Encodes per-frame CPU scalars, spectrum/waveform, inputs, params, shot, and look rows into a `128x128` `RGBA8` fixed-point texture (`StatePacker`, 24 bits per cell in `[-16, 16]`, `A = 255`).
  - Decodes library album covers into a `512x512` `4x4` `RGBA8` cover atlas (`CoverAtlas`).
  - Executes multi-pass `SceneSpec` render graphs (`SceneRegistry`) with `FragmentProgram` shaders compiled ahead-of-time for SkSL, GLES2/3, Vulkan, and Metal.
  - Applies optional bloom downsampling (`bloom_pass.frag`) and single-pass tone mapping, lens accents, transitions, and fused 5-tap RCAS sharpening (`composite.frag`).
- **GPU Performance Tiering (`VisualizerTierProvider`)**:
  - Uses `GpuInfo` / platform defaults to select `T0..T3` (scaling resolution from `0.45x` at `30fps` on `T0` embedded GPUs up to `1.0x` at `60fps` on `T3` discrete GPUs, gating bloom/trail/DoF passes and raymarching step budgets).
  - Supports persisted overrides under **Settings → Laboratory** and live `Auto / T0 / T1 / T2 / T3` switching in the **Visualizer Lab** Play card.

## Scene presets and switching

- The built-in presets live under `visualizer/scenes/<kebab-name>/scene.toml`; static image textures (`plastic.png`, `emoji.webp`, `emoji_sdf.webp`, `crests.png`, `surface.png`, `glyphs.png`; the emoji atlas is Fluent Emoji (3D) under the MIT licence, see `assets/NOTICE`) live under `assets/visualizer/`.
- `Location::CoverWall` (`app:cover-wall`) keeps the Flutter cover wall visible with shader rendering paused; built-in scenes use `builtin:<name>`.
- Switching scenes triggers short fade/cut transitions or Lab-requested transitions (`LabCommand::NextScene`). When the visualizer reopens, it resumes the last selected scene (`Visualizer::resume_from`).

## The beat & chart signals

Rune runs both a live onset/beat tracker (`src/rhythm.rs`) and background offline chart analysis (`chart_analyzer`). When a chart is available, `bpm`, `beat`, `phase`, sections, and percussive/harmonic streams come directly from the chart; without a chart, `inputs_required = "spectrum_and_chart"` scenes fall back cleanly to live audio energy/onsets (or remain gated depending on the audio source capabilities). See [`docs/music.md`](docs/music.md) and [`docs/scenes.md`](docs/scenes.md) for signal and manifest details.
