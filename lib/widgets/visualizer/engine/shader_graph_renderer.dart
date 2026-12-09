import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter/services.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/visualizer_tier.dart';
import '../../../utils/rune_log.dart';
import '../visualizer_render_size.dart';
import 'cover_atlas.dart';
import 'scene_spec.dart';
import 'scene_uniforms.dart';
import 'state_packer.dart';
import 'tier_frame_pace.dart';

const String kBloomShaderAsset = 'lib/shaders/visualizer/bloom_pass.frag';
const String kBloomUpShaderAsset = 'lib/shaders/visualizer/bloom_up.frag';
const String kCompositeShaderAsset = 'lib/shaders/visualizer/composite.frag';

/// Default upper bound for loading a single shader asset before recording it as
/// failed so a stalled asset load cannot leave the renderer wedged forever.
const Duration kDefaultShaderLoadTimeout = Duration(seconds: 30);

/// The composite pass's fade (`KIND_FADE` in `visualizer/src/transition.rs`).
const int _kTransitionFade = 0;

/// Whether a frame needs `composite.frag`, or the scene's image can be shown
/// as it is. A scene that did not write display colours always needs it. A
/// fade that has not started (`transitionProgress` 0) changes nothing: scenes
/// whose cuts can be dressed send one every frame between transitions
/// (`Plan::Keep`), and drawing those through the pass would run it over the
/// whole screen for nothing.
bool compositePassNeeded({
  required bool sceneAlreadySdr,
  required int transitionKind,
  required double transitionProgress,
}) {
  if (!sceneAlreadySdr) return true;
  if (transitionKind < 0) return false;
  return transitionKind != _kTransitionFade || transitionProgress > 0.0;
}

/// Immutable snapshot of textures and uniforms needed to composite the latest
/// visualizer frame directly onto Flutter's [ui.Canvas] without an extra
/// `toImageSync` round-trip.
///
/// The snapshot owns its images: it holds clones of the frame's handles, so
/// the renderer retiring a buffer or [CoverAtlas] replacing the playing cover
/// does not dispose an image it still paints or carries into a transition.
/// [dispose] releases them when the next snapshot replaces it.
class _CompositeSnapshot {
  const _CompositeSnapshot({
    required this.sceneOut,
    required this.bloomTex,
    required this.heldImage,
    required this.playingCover,
    required this.sceneWidth,
    required this.sceneHeight,
    required this.exposure,
    required this.bloomIntensity,
    required this.vignette,
    required this.saturation,
    required this.contrast,
    required this.grain,
    required this.rcasStrength,
    required this.chromatic,
    required this.transKind,
    required this.transProgress,
    required this.transSeed,
    required this.hasCover,
    required this.transColor,
    required this.transCutin,
    required this.transExtra,
    required this.flare,
    required this.leak,
    required this.leakX,
    required this.leakY,
    required this.bypassToneMap,
    required this.useCompositeShader,
    required this.pixelArt,
  });

  final ui.Image sceneOut;
  final ui.Image bloomTex;
  final ui.Image heldImage;
  final ui.Image playingCover;
  final int sceneWidth;
  final int sceneHeight;
  final double exposure;
  final double bloomIntensity;
  final double vignette;
  final double saturation;
  final double contrast;
  final double grain;
  final double rcasStrength;
  final double chromatic;
  final int transKind;
  final double transProgress;
  final double transSeed;
  final bool hasCover;
  final List<double> transColor;
  final List<double> transCutin;
  final List<double> transExtra;
  final double flare;
  final double leak;
  final double leakX;
  final double leakY;
  final bool bypassToneMap;
  final bool useCompositeShader;

  /// Whether the scene is pixel art ([SceneSpec.pixelArt]).
  final bool pixelArt;

  void dispose() {
    sceneOut.dispose();
    bloomTex.dispose();
    heldImage.dispose();
    playingCover.dispose();
  }
}

/// What a drawn frame was made of: two frames with the same key draw the same
/// picture, so the second need not run the passes again. The images compare by
/// identity, a new state texture or cover is a new picture.
typedef _DrawnKey = ({
  int frameIndex,
  String sceneId,
  ui.Image? stateImage,
  ui.Image? surfaceImage,
  int width,
  int height,
  VisualizerTier tier,
  int transKind,
  int transSeed,
  double transProgress,
  ui.Image? atlas,
  ui.Image? cover,
});

/// Executes any declarative [SceneSpec] render graph using Flutter
/// [ui.FragmentProgram] shaders and [TierProfile] complexity budgets, painting
/// the final composite pass directly to a [ui.Canvas] to avoid a full-screen
/// `toImageSync` pipeline stall per frame.
class ShaderGraphRenderer {
  ShaderGraphRenderer({
    required this.onFrameReady,
    required this.onPerfStats,
    this.onShaderError,
    this.shaderLoadTimeout = kDefaultShaderLoadTimeout,
    this.loadProgram,
    TierFramePace? pace,
  }) : _pace = pace ?? TierFramePace.shared;

  final void Function(double aspect) onFrameReady;
  final void Function(VisualizerPerfStats stats) onPerfStats;

  /// Invoked once when a shader asset fails to load or times out, receiving the
  /// failing asset path and human-readable error message.
  final void Function(String assetPath, String message)? onShaderError;

  /// Maximum time to wait for a single shader asset load before marking it as
  /// failed.
  final Duration shaderLoadTimeout;

  /// Optional shader loader override (defaults to [ui.FragmentProgram.fromAsset]).
  final Future<ui.FragmentProgram> Function(String assetPath)? loadProgram;

  final StatePacker _statePacker = StatePacker();
  final SceneUniforms _sceneUniforms = SceneUniforms();
  final CoverAtlas _coverAtlas = CoverAtlas();

  final Map<String, ui.FragmentProgram> _programs = {};
  final Set<String> _loadingPrograms = {};
  final Map<String, String> _failedPrograms = {};

  /// Programs whose GPU pipeline has been compiled by a 1x1 warm draw
  /// ([_warmProgram]). A loaded program is not compiled yet: the first
  /// full-size `toImageSync` of an uncompiled program blocks the UI thread
  /// for the whole driver compile (minutes on ANGLE/FXC).
  final Set<String> _gpuReadyPrograms = {};
  final Set<String> _gpuWarmingPrograms = {};
  final Map<String, int> _programSamplerCounts = {};
  final Map<String, ui.Image> _assets = {};
  final Set<String> _loadingAssets = {};
  final Set<String> _failedAssets = {};

  final Map<String, ui.FragmentShader> _offscreenShaders = {};
  ui.FragmentShader? _surfaceCompositeShader;
  ui.FragmentShader? _previewCompositeShader;
  ui.FragmentShader? _heldCompositeShader;

  final Map<String, ui.Image> _currentBuffers = {};

  /// A persistent pass's last output as the next frame reads it: a copy made
  /// with [ui.Picture.toImage] ([_copyForNextFrame]). An image from
  /// `toImageSync` keeps the drawing it came from, inputs and all, for as
  /// long as it lives, so a pass that read its own last `toImageSync` image
  /// held every frame before it: on Neon Street at T3 on an AMD Radeon 780M
  /// that took 730 MB of GPU memory a second until the memory ran out and
  /// the frame rate fell to 20. A copy from `toImage` holds no drawing.
  final Map<String, ui.Image> _prevBuffers = {};

  /// Copies for [_prevBuffers] under way, by [_bufferGeneration] and pass.
  final Set<String> _copiesUnderWay = {};

  /// Counts [resetBuffers], so that a copy finishing after one is dropped.
  int _bufferGeneration = 0;

  /// Counts [prepareScene] / [clearVisualState] calls so switching scenes
  /// cancels any remaining serialized pass warmups from the previous scene.
  int _prepareGeneration = 0;
  final Map<String, int> _bufferFrameCounts = {};

  /// For tests: called with each pass's id and the images bound to its
  /// inputs, before it draws.
  @visibleForTesting
  void Function(String passId, List<ui.Image> inputs)? debugOnPassInputs;

  /// For tests: called with each image a pass draws.
  @visibleForTesting
  void Function(ui.Image image)? debugOnPassImage;

  /// For tests: called right before a pass's synchronous `toImageSync`
  /// readback, on the thread producing the frame.
  @visibleForTesting
  void Function()? debugOnSyncReadback;

  /// For tests: awaited before a program's GPU warm draw, so a test can hold
  /// a program uncompiled after it loaded, like a slow ANGLE/FXC compile.
  @visibleForTesting
  Future<void> Function(String asset)? debugGpuCompileDelay;

  /// For tests: overrides [ui.FragmentProgram.fromAsset] so tests can simulate
  /// failing shader loads and count load attempts.
  @visibleForTesting
  Future<ui.FragmentProgram> Function(String assetPath)? debugLoadProgram;

  /// Read-only map of shader asset paths that failed to load to their error
  /// descriptions.
  Map<String, String> get failedPrograms => Map.unmodifiable(_failedPrograms);

  /// Returns the error description if any shader required to render [spec] at
  /// [tier] failed to load, or `null` otherwise.
  String? sceneError(SceneSpec spec, {required VisualizerTier tier}) {
    final profile = TierProfile.forTier(tier);
    final compositeErr = _failedPrograms[kCompositeShaderAsset];
    if (compositeErr != null) return compositeErr;
    if (profile.enableHdrPipeline && profile.bloomLevels > 0) {
      final bloomErr =
          _failedPrograms[kBloomShaderAsset] ??
          _failedPrograms[kBloomUpShaderAsset];
      if (bloomErr != null) return bloomErr;
    }
    for (final pass in spec.passes) {
      if (pass.minTier.number > tier.number) continue;
      final passErr = _failedPrograms[pass.shaderAssetForTier(tier)];
      if (passErr != null) return passErr;
    }
    return null;
  }

  /// For tests: the packer whose counters show what a frame packed and
  /// uploaded (a state texture, a CPU surface, or only uniforms).
  @visibleForTesting
  StatePacker get debugStatePacker => _statePacker;
  final List<ui.Image> _retiredImages = [];

  ui.Image? _activeBloomImage;
  ui.Image? _heldImage;
  int? _lastTransitionKind;
  int? _lastTransitionSeed;
  double _lastTransitionProgress = -1.0;
  String? _activeSceneId;
  _CompositeSnapshot? _composite;

  double _smoothedFrameMs = 0.0;
  int _windowFrames = 0;
  int _lastFpsWindowUs = 0;

  /// Which frames draw at the tier's rate, shared with the spectrum.
  final TierFramePace _pace;
  bool _disposed = false;

  /// The key of the last frame drawn, to skip drawing the same picture twice.
  _DrawnKey? _drawnKey;

  /// The engine frame whose state was last packed into [_statePacker], so a
  /// frame presented again (a clock beat, a high-refresh tick) is not packed
  /// and uploaded anew.
  int? _packedFrameIndex;
  String? _packedSceneId;

  CoverAtlas get coverAtlas => _coverAtlas;

  double get _latestAspect {
    final c = _composite;
    if (c == null || c.sceneHeight == 0) return 16.0 / 9.0;
    return c.sceneWidth / c.sceneHeight;
  }

  /// Preload common post/bloom shaders and a scene's pass programs + assets,
  /// then compile each program's GPU pipeline with a 1x1 warm draw
  /// ([_warmProgram]) so the first full-size frame does not pay the driver
  /// compile on the UI thread.
  ///
  /// The loads are independent, so they run together: awaiting them one by one
  /// made a scene switch wait for each program and texture in series.
  Future<void> prepareScene(
    SceneSpec spec, {
    VisualizerTier tier = VisualizerTier.t3,
  }) async {
    final generation = ++_prepareGeneration;
    final profile = TierProfile.forTier(tier);
    final loads = <Future<void>>[
      _coverAtlas.ensureFallbackPixel(),
      _ensureProgram(kCompositeShaderAsset),
    ];
    final programAssets = <String>[kCompositeShaderAsset];
    _programSamplerCounts[kCompositeShaderAsset] = 4;
    if (profile.enableHdrPipeline && profile.bloomLevels > 0) {
      loads.add(_ensureProgram(kBloomShaderAsset));
      loads.add(_ensureProgram(kBloomUpShaderAsset));
      programAssets.addAll([kBloomShaderAsset, kBloomUpShaderAsset]);
      _programSamplerCounts[kBloomShaderAsset] = 1;
      _programSamplerCounts[kBloomUpShaderAsset] = 2;
    }
    for (final pass in spec.passes) {
      if (pass.minTier.number > tier.number) continue;
      final asset = pass.shaderAssetForTier(tier);
      loads.add(_ensureProgram(asset));
      programAssets.add(asset);
      _programSamplerCounts[asset] = pass.inputs.length;
    }
    for (final asset in spec.assets) {
      loads.add(_ensureAsset(asset));
    }
    if (spec.passes.any((p) => p.inputs.any((i) => i is PassInputNoise))) {
      loads.add(_ensureAsset(kNoiseTextureAsset));
    }
    await Future.wait(loads);
    // Warm passes sequentially so multi-pass scenes (such as Neon Street) do
    // not flood the raster thread simultaneously, and abort remaining passes
    // if the caller switched scenes or disposed the renderer.
    for (final asset in programAssets) {
      if (_disposed || generation != _prepareGeneration) return;
      if (!_failedPrograms.containsKey(asset)) {
        await _warmProgram(asset);
      }
    }
  }

  /// Draws [asset]'s program once at 1x1 through [ui.Picture.toImage], which
  /// makes the GPU compile its pipeline without blocking the UI thread, and
  /// marks it ready for the synchronous full-size draws of [renderFrame].
  Future<void> _warmProgram(String asset) async {
    if (_disposed ||
        _gpuReadyPrograms.contains(asset) ||
        !_gpuWarmingPrograms.add(asset)) {
      return;
    }
    try {
      final program = _programs[asset];
      final fallback = _coverAtlas.fallbackPixel;
      if (program == null || fallback == null) return;
      final delay = debugGpuCompileDelay;
      if (delay != null) await delay(asset);
      if (_disposed) return;
      final shader = program.fragmentShader();
      final samplerCount = _programSamplerCounts[asset] ?? 1;
      for (var s = 0; s < samplerCount; s++) {
        shader.setImageSampler(s, fallback);
      }
      final recorder = ui.PictureRecorder();
      ui.Canvas(recorder).drawRect(
        const ui.Rect.fromLTWH(0, 0, 1, 1),
        ui.Paint()
          ..shader = shader
          ..blendMode = ui.BlendMode.src,
      );
      final picture = recorder.endRecording();
      try {
        final img = await picture.toImage(1, 1);
        img.dispose();
      } finally {
        picture.dispose();
        shader.dispose();
      }
      if (!_disposed) _gpuReadyPrograms.add(asset);
    } catch (e) {
      // A failed warm draw must not block the scene forever: the full-size
      // draw then reports whatever it would have without the warm draw.
      warn$('Could not warm the GPU pipeline of $asset: $e');
      if (!_disposed) _gpuReadyPrograms.add(asset);
    } finally {
      _gpuWarmingPrograms.remove(asset);
    }
  }

  /// Update album covers asynchronously from Rust `VisualizerCoversSignal`.
  void updateCovers(VisualizerCoversSignal signal) {
    unawaited(
      _coverAtlas.update(
        playingCoverBytes: signal.playingCover == null
            ? null
            : Uint8List.fromList(signal.playingCover!),
        coverBytes: Uint8List.fromList(signal.coverBytes),
        coverLengths: signal.coverLengths,
        onReady: () {
          if (!_disposed && _composite != null) {
            onFrameReady(_latestAspect);
          }
        },
      ),
    );
  }

  /// Makes the copy of [image], the last output of the persistent pass
  /// [passId], that the pass reads on later frames ([_prevBuffers]). The copy
  /// comes from [ui.Picture.toImage], which holds no drawing; it is usually
  /// done before the next frame, and until it is the pass reads the copy
  /// before it. One copy per pass is under way at a time.
  void _copyForNextFrame(String passId, ui.Image image) {
    final generation = _bufferGeneration;
    final key = '$generation:$passId';
    if (!_copiesUnderWay.add(key)) return;
    final recorder = ui.PictureRecorder();
    final shader = ui.ImageShader(
      image,
      ui.TileMode.clamp,
      ui.TileMode.clamp,
      Float64List(16)
        ..[0] = 1.0
        ..[5] = 1.0
        ..[10] = 1.0
        ..[15] = 1.0,
      filterQuality: ui.FilterQuality.none,
    );
    ui.Canvas(recorder).drawRect(
      ui.Rect.fromLTWH(0, 0, image.width.toDouble(), image.height.toDouble()),
      ui.Paint()
        ..shader = shader
        ..blendMode = ui.BlendMode.src,
    );
    shader.dispose();
    final picture = recorder.endRecording();
    unawaited(
      picture
          .toImage(image.width, image.height)
          .then(
            (copy) {
              if (_disposed || generation != _bufferGeneration) {
                copy.dispose();
                return;
              }
              _retireImage(_prevBuffers[passId]);
              _prevBuffers[passId] = copy;
            },
            onError: (Object e) =>
                error$('Could not keep the last frame of $passId: $e'),
          )
          .whenComplete(() {
            picture.dispose();
            _copiesUnderWay.remove(key);
          }),
    );
  }

  void _replaceComposite(_CompositeSnapshot? next) {
    _composite?.dispose();
    _composite = next;
  }

  void _retireImage(ui.Image? img) {
    if (img == null) return;
    _retiredImages.add(img);
  }

  void _drainRetiredImages() {
    if (_retiredImages.isEmpty) return;
    for (final img in _retiredImages) {
      img.dispose();
    }
    _retiredImages.clear();
  }

  ui.FragmentShader _acquireOffscreenShader(
    String shaderKey,
    ui.FragmentProgram program,
  ) {
    return _offscreenShaders.putIfAbsent(shaderKey, program.fragmentShader);
  }

  /// Begins packing and asynchronously decoding [frame]'s state and optional
  /// CPU surface textures immediately upon receipt from Rust (before the next
  /// Flutter VSync), so GPU images are already ready when [renderFrame] runs.
  void prefetchFrame({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    Uint8List? surfaceBytes,
    required ui.Size size,
    required double devicePixelRatio,
    required TierProfile profile,
  }) {
    if (_disposed || size.width < 2 || size.height < 2) return;
    final (width, height) = spec.rendersAtPhysicalSize
        ? visualizerPhysicalSize(size, devicePixelRatio)
        : profile.resolveRenderSize(size, devicePixelRatio);
    if (width <= 0 || height <= 0) return;
    _packAndUploadIfNew(
      spec: spec,
      frame: frame,
      surfaceBytes: surfaceBytes,
      profile: profile,
      scale: profile.renderScale.clamp(0.25, 1.0),
      aspect: width / height,
    );
  }

  void _packAndUploadIfNew({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    Uint8List? surfaceBytes,
    required TierProfile profile,
    required double scale,
    required double aspect,
  }) {
    final frameIsNew =
        frame.frameIndex != _packedFrameIndex || spec.id != _packedSceneId;
    if (!frameIsNew) return;
    final rawPost = frame.post;
    final normalizedPost = <double>[
      rawPost.isNotEmpty ? rawPost[0] : 0.0,
      rawPost.length > 1 ? rawPost[1] : 0.25,
      rawPost.length > 2 ? rawPost[2] : 0.72,
      rawPost.length > 3 ? rawPost[3] : 0.0,
      rawPost.length > 4 ? rawPost[4] : 0.0,
      rawPost.length > 5 ? rawPost[5] : 0.22,
      rawPost.length > 6 ? rawPost[6] : 0.0,
      rawPost.length > 7 ? rawPost[7] : 1.0,
      rawPost.length > 8 ? rawPost[8] : 1.0,
      rawPost.length > 9 ? rawPost[9] : 0.0,
      rawPost.length > 10 ? rawPost[10] : 0.0,
      rawPost.length > 11 ? rawPost[11] : 0.0,
      rawPost.length > 12 ? rawPost[12] : 0.0,
      rawPost.length > 13 ? rawPost[13] : 0.5,
      rawPost.length > 14 ? rawPost[14] : 0.5,
      rawPost.length > 15 ? rawPost[15] : 0.0,
    ];
    final seedNorm = (frame.seed & 0xFFFF) / 65535.0;
    final songSeedNorm = (frame.songSeed & 0xFFFF) / 65535.0;
    final customState = frame.state.isNotEmpty
        ? frame.state
        : (spec.stateUpdater != null
              ? spec.stateUpdater!(
                  time: frame.time,
                  dt: frame.dt,
                  energy: frame.energy,
                  bass: frame.bass,
                  mid: frame.mid,
                  treble: frame.treble,
                  beat: frame.beat,
                  phase: frame.phase,
                  onset: frame.onset,
                  tier: profile.tier,
                  inputs: frame.inputs,
                  params: frame.params,
                )
              : const <double>[]);
    _sceneUniforms.write(
      params: frame.params,
      inputs: frame.inputs,
      shot: frame.shot,
      look: frame.look,
      post: normalizedPost,
      core: [
        frame.time,
        frame.dt,
        frame.songTime,
        seedNorm,
        frame.accentR,
        frame.accentG,
        frame.accentB,
        frame.hasAccent ? 1.0 : 0.0,
        frame.energy,
        frame.bass,
        frame.mid,
        frame.treble,
        frame.beat,
        frame.phase,
        frame.bpm,
        frame.onset,
        profile.tier.number.toDouble(),
        profile.maxRaymarchSteps.toDouble(),
        scale,
        aspect,
        frame.frameIndex.toDouble(),
        frame.firstFrame ? 1.0 : 0.0,
        songSeedNorm,
        frame.coversCount.toDouble(),
        frame.quality,
      ],
      state: customState,
    );
    final needsStateTexture = spec.passes.any(
      (p) =>
          p.minTier.number <= profile.tier.number &&
          p.inputs.any((input) => input is PassInputState),
    );
    if (needsStateTexture) {
      _statePacker.writeFrame(
        spectrum: frame.spectrum,
        waveform: frame.waveform,
        music: frame.musicFloats,
        customState: customState,
      );
      _statePacker.scheduleUpload(
        () {},
        uniforms: _sceneUniforms.values,
        sceneId: spec.id,
        surfaceBytes: surfaceBytes,
        surfaceWidth: frame.surfaceWidth,
        surfaceHeight: frame.surfaceHeight,
      );
    } else {
      // No active pass reads uState (City Craft): skip packing the state
      // bytes and decoding a state texture; upload only the CPU surface,
      // atomically with the same frame's uniforms.
      _statePacker.scheduleSurfaceUpload(
        () {},
        uniforms: _sceneUniforms.values,
        sceneId: spec.id,
        surfaceBytes: surfaceBytes,
        surfaceWidth: frame.surfaceWidth,
        surfaceHeight: frame.surfaceHeight,
      );
    }
    _packedFrameIndex = frame.frameIndex;
    _packedSceneId = spec.id;
  }

  /// Render one frame for [spec] and [frame] at logical viewport [size] and
  /// [devicePixelRatio] under [profile]. T0 and T1 draw only on the frames
  /// [frameTime] (its vsync time, `SchedulerBinding.currentFrameTimeStamp`)
  /// picks at the tier's rate; T2 and T3 draw whenever the frame, its state
  /// texture or the covers differ from the last one drawn, so a frame presented
  /// twice is not drawn twice and a new one is drawn on the next refresh.
  void renderFrame({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    Uint8List? surfaceBytes,
    required ui.Size size,
    required double devicePixelRatio,
    required TierProfile profile,
    required Duration frameTime,
  }) {
    if (_disposed) return;
    if (size.width < 2 || size.height < 2) return;

    // Images retired during the previous frame have now finished any in-flight
    // DisplayList submission and can be safely disposed.
    _drainRetiredImages();

    // Never let FPS throttling skip clearing a stale transition-held frame.
    final transKind = frame.transitionKind;
    if (transKind < 0 && _heldImage != null) {
      _retireImage(_heldImage);
      _heldImage = null;
      _lastTransitionKind = -1;
      _lastTransitionSeed = null;
      _lastTransitionProgress = -1.0;
    }

    // The frames this tier draws (TierFramePace), the same ones the player
    // bar's spectrum draws on T0 and T1. T2 and T3 draw at the engine's own
    // rate: they draw whenever a new frame or state texture arrives (the key
    // below), not on the pace's period, which beats against both the engine's
    // clock and the screen's refresh (60 fps drawn as 48 on a 144 Hz screen).
    final due = _pace.due(frameTime, profile.targetFps);
    if (!due && profile.targetFps < 60) {
      return;
    }
    final nowUs = DateTime.now().microsecondsSinceEpoch;

    final (width, height) = spec.rendersAtPhysicalSize
        ? visualizerPhysicalSize(size, devicePixelRatio)
        : profile.resolveRenderSize(size, devicePixelRatio);
    final drawnKey = (
      frameIndex: frame.frameIndex,
      sceneId: spec.id,
      stateImage: _statePacker.image,
      surfaceImage: _statePacker.surfaceImage,
      width: width,
      height: height,
      tier: profile.tier,
      transKind: transKind,
      transSeed: frame.transitionSeed,
      transProgress: frame.transitionProgress,
      atlas: _coverAtlas.atlasImage,
      cover: _coverAtlas.playingCoverImage,
    );
    // Nothing new since the last frame drawn: the same engine frame, state
    // texture, covers and size. Drawing it again would run every pass over
    // the same picture, the repeated frames of a clock beat, for nothing.
    if (drawnKey == _drawnKey) {
      return;
    }

    // Stop retrying once a shader required by this scene/tier has failed.
    if (sceneError(spec, tier: profile.tier) != null) {
      return;
    }

    final fallback = _coverAtlas.fallbackPixel;
    if (fallback == null) {
      unawaited(prepareScene(spec, tier: profile.tier));
      return;
    }

    // Ensure programs & assets are loaded cleanly without blocking the UI thread.
    if (!_programs.containsKey(kCompositeShaderAsset) ||
        (profile.enableHdrPipeline &&
            profile.bloomLevels > 0 &&
            (!_programs.containsKey(kBloomShaderAsset) ||
                !_programs.containsKey(kBloomUpShaderAsset)))) {
      unawaited(prepareScene(spec, tier: profile.tier));
      return;
    }
    for (final pass in spec.passes) {
      if (pass.minTier.number <= profile.tier.number &&
          !_programs.containsKey(pass.shaderAssetForTier(profile.tier))) {
        unawaited(prepareScene(spec, tier: profile.tier));
        return;
      }
    }
    var assetsPending = false;
    for (final asset in spec.assets) {
      if (!_assets.containsKey(asset) && !_failedAssets.contains(asset)) {
        unawaited(_ensureAsset(asset));
        assetsPending = true;
      }
    }
    if (assetsPending) {
      return;
    }

    // A loaded program is not a compiled one: the first full-size
    // toImageSync of an uncompiled pipeline blocks the UI thread for the
    // whole driver compile. Until every program this frame draws has been
    // warm-drawn on the GPU, keep the picture already on screen and let the
    // ticker tick again.
    final gpuPending =
        !_gpuReadyPrograms.contains(kCompositeShaderAsset) ||
        (profile.enableHdrPipeline &&
            profile.bloomLevels > 0 &&
            (!_gpuReadyPrograms.contains(kBloomShaderAsset) ||
                !_gpuReadyPrograms.contains(kBloomUpShaderAsset))) ||
        spec.passes.any(
          (pass) =>
              pass.minTier.number <= profile.tier.number &&
              !_gpuReadyPrograms.contains(pass.shaderAssetForTier(profile.tier)),
        );
    if (gpuPending) {
      unawaited(prepareScene(spec, tier: profile.tier));
      return;
    }

    final sw = Stopwatch()..start();

    final scale = profile.renderScale.clamp(0.25, 1.0);
    final screenSize = visualizerRenderSize(size, devicePixelRatio);
    final aspect = width / height;

    final rawPost = frame.post;
    final normalizedPost = <double>[
      rawPost.isNotEmpty ? rawPost[0] : 0.0,
      rawPost.length > 1 ? rawPost[1] : 0.25,
      rawPost.length > 2 ? rawPost[2] : 0.72,
      rawPost.length > 3 ? rawPost[3] : 0.0,
      rawPost.length > 4 ? rawPost[4] : 0.0,
      rawPost.length > 5 ? rawPost[5] : 0.22,
      rawPost.length > 6 ? rawPost[6] : 0.0,
      rawPost.length > 7 ? rawPost[7] : 1.0,
      rawPost.length > 8 ? rawPost[8] : 1.0,
      rawPost.length > 9 ? rawPost[9] : 0.0,
      rawPost.length > 10 ? rawPost[10] : 0.0,
      rawPost.length > 11 ? rawPost[11] : 0.0,
      rawPost.length > 12 ? rawPost[12] : 0.0,
      rawPost.length > 13 ? rawPost[13] : 0.5,
      rawPost.length > 14 ? rawPost[14] : 0.5,
      rawPost.length > 15 ? rawPost[15] : 0.0,
    ];
    final seedNorm = (frame.seed & 0xFFFF) / 65535.0;

    // Pack and upload only a frame the engine has not sent before (skipped if
    // `prefetchFrame` already kicked off the async upload on signal arrival).
    _packAndUploadIfNew(
      spec: spec,
      frame: frame,
      surfaceBytes: surfaceBytes,
      profile: profile,
      scale: scale,
      aspect: aspect,
    );
    // The texture and the uniform block that went with it: the same frame.
    final stateImage = _statePacker.image;
    final stateUniforms = _statePacker.uniforms;
    final surfaceImage = _statePacker.surfaceImage;
    final stateSceneId = _statePacker.sceneId;
    final needsStateTexture = spec.passes.any(
      (p) =>
          p.minTier.number <= profile.tier.number &&
          p.inputs.any((input) => input is PassInputState),
    );
    final needsCpuSurface = spec.passes.any(
      (p) =>
          p.minTier.number <= profile.tier.number &&
          p.inputs.any((input) => input is PassInputCpuSurface),
    );
    final frameHasSurface =
        surfaceBytes != null &&
        frame.surfaceWidth > 0 &&
        frame.surfaceHeight > 0 &&
        surfaceBytes.length == frame.surfaceWidth * frame.surfaceHeight * 4;
    if (stateSceneId != spec.id ||
        (needsStateTexture && stateImage == null) ||
        stateUniforms == null ||
        (needsCpuSurface && frameHasSurface && surfaceImage == null)) {
      // Wait for this scene's RGBA8 upload rather than drawing the new scene
      // with the previous scene's state texture/uniforms or 0x000000 state.
      return;
    }

    // An instant scene cut with no active transition invalidates any previous
    // scene snapshot — but only once the new scene's first frame is drawable:
    // clearing the composite before the surface/state upload lands would flash
    // black for a frame or two on an instant cut (City Craft).
    if (_activeSceneId != spec.id && transKind < 0) {
      _replaceComposite(null);
      _retireImage(_heldImage);
      _heldImage = null;
      _lastTransitionKind = -1;
      _lastTransitionSeed = null;
      _lastTransitionProgress = -1.0;
    }

    // Capture the outgoing scene snapshot right before switching scene buffers.
    final bool newTransition =
        transKind >= 0 &&
        (_lastTransitionKind != transKind ||
            _lastTransitionSeed != frame.transitionSeed ||
            frame.transitionProgress + 0.05 < _lastTransitionProgress);
    if (newTransition) {
      _retireImage(_heldImage);
      _heldImage = _composite != null
          ? _drawCompositeToImage(_composite!)
          : null;
    } else if (transKind < 0 && _heldImage != null) {
      _retireImage(_heldImage);
      _heldImage = null;
    }
    _lastTransitionKind = transKind;
    _lastTransitionSeed = frame.transitionSeed;
    _lastTransitionProgress = frame.transitionProgress;

    if (_activeSceneId != spec.id) {
      resetBuffers();
      _activeSceneId = spec.id;
    }

    var activePasses = 0;
    ui.Image? sceneOut;
    ui.Image? lastRendered;

    for (var i = 0; i < spec.passes.length; i++) {
      final pass = spec.passes[i];
      if (pass.minTier.number > profile.tier.number) continue;
      if (activePasses >= profile.maxPassCount) break;

      final passAsset = pass.shaderAssetForTier(profile.tier);
      final prog = _programs[passAsset];
      if (prog == null) continue;

      final count = _bufferFrameCounts[pass.id] ?? 0;
      _bufferFrameCounts[pass.id] = count + 1;
      if (pass.frameDivisor > 1 &&
          count % pass.frameDivisor != 0 &&
          _currentBuffers.containsKey(pass.id)) {
        activePasses++;
        lastRendered = _currentBuffers[pass.id];
        if (pass.id == 'out') {
          sceneOut = _currentBuffers[pass.id];
        }
        continue;
      }

      final (passW, passH) = pass.sizeFor(
        profile.tier,
        sceneSize: (width, height),
        screenSize: screenSize,
      );
      final shader = _acquireOffscreenShader('${pass.id}:$passAsset', prog);

      // Standard uniform layout (22 floats):
      // uSize(2), uTimeInfo(4), uAudio(4), uBeat(4), uTierInfo(4), uAccent(4)
      shader
        ..setFloat(0, passW.toDouble())
        ..setFloat(1, passH.toDouble())
        ..setFloat(2, frame.time)
        ..setFloat(3, frame.dt)
        ..setFloat(4, frame.songTime)
        ..setFloat(5, seedNorm)
        ..setFloat(6, frame.energy)
        ..setFloat(7, frame.bass)
        ..setFloat(8, frame.mid)
        ..setFloat(9, frame.treble)
        ..setFloat(10, frame.beat)
        ..setFloat(11, frame.phase)
        ..setFloat(12, frame.bpm)
        ..setFloat(13, frame.onset)
        ..setFloat(14, profile.tier.number.toDouble())
        ..setFloat(15, profile.maxRaymarchSteps.toDouble())
        ..setFloat(16, scale)
        ..setFloat(17, (stateImage?.height ?? 32).toDouble())
        ..setFloat(18, frame.accentR)
        ..setFloat(19, frame.accentG)
        ..setFloat(20, frame.accentB)
        ..setFloat(21, frame.hasAccent ? 1.0 : 0.0);
      // Every scene shader includes state_helpers.glsl, so uFrame and uHead
      // follow the standard uniforms whether or not the pass reads uState.
      SceneUniforms.bind(shader, stateUniforms);

      final bindings = debugOnPassInputs == null ? null : <ui.Image>[];
      for (var s = 0; s < pass.inputs.length; s++) {
        final input = pass.inputs[s];
        final ui.Image bound = switch (input) {
          PassInputState() => stateImage ?? fallback,
          // Never the pass's own last image: see [_prevBuffers].
          PassInputPrev(:final targetId) => _prevBuffers[targetId] ?? fallback,
          PassInputBuffer(:final targetId) =>
            _currentBuffers[targetId] ?? _prevBuffers[targetId] ?? fallback,
          PassInputAsset(:final assetIndex) =>
            assetIndex < spec.assets.length
                ? (_assets[spec.assets[assetIndex]] ?? fallback)
                : fallback,
          PassInputCoverAtlas() => _coverAtlas.atlasImage ?? fallback,
          PassInputNoise() => _assets[kNoiseTextureAsset] ?? fallback,
          PassInputCpuSurface() => surfaceImage ?? fallback,
        };
        bindings?.add(bound);
        // The noise texture is read between texels; everything else is
        // read texel for texel.
        shader.setImageSampler(
          s,
          bound,
          filterQuality:
              (input is PassInputNoise ||
                  (input is PassInputBuffer && input.linear))
              ? ui.FilterQuality.low
              : ui.FilterQuality.none,
        );
      }

      if (bindings != null) debugOnPassInputs!(pass.id, bindings);

      final rendered = _drawToImage(shader, passW, passH);
      if (rendered == null) continue;
      debugOnPassImage?.call(rendered);

      activePasses++;
      lastRendered = rendered;
      _retireImage(_currentBuffers[pass.id]);
      if (pass.persistent && profile.enableTrailPasses) {
        _copyForNextFrame(pass.id, rendered);
      } else {
        _retireImage(_prevBuffers.remove(pass.id));
      }
      _currentBuffers[pass.id] = rendered;
      if (pass.id == 'out') {
        sceneOut = rendered;
      }
    }

    sceneOut ??= lastRendered ?? _currentBuffers['out'] ?? fallback;

    // Optional Dual Kawase Bloom pyramid starting at quarter resolution (T2/T3 only).
    final exposure = normalizedPost[0];
    final bloomIntensity = normalizedPost[1] * spec.bloomScale;
    final bloomThreshold = normalizedPost[2];
    final chromatic = normalizedPost[4];
    final vignette = normalizedPost[5];
    final grain = normalizedPost[6];
    final contrast = normalizedPost[7];
    final saturation = normalizedPost[8];
    final flare = normalizedPost[9];
    final leak = normalizedPost[12];
    final leakX = normalizedPost[13];
    final leakY = normalizedPost[14];

    final bool sceneAlreadySdr =
        spec.bypassToneMap || !profile.enableHdrPipeline;
    final bool useCompositeShader = compositePassNeeded(
      sceneAlreadySdr: sceneAlreadySdr,
      transitionKind: transKind,
      transitionProgress: frame.transitionProgress,
    );
    final bloomLevels = (!sceneAlreadySdr && bloomIntensity > 0.01)
        ? profile.bloomLevels
        : 0;
    ui.Image? nextBloomImage;
    if (bloomLevels > 0) {
      final bloomProg = _programs[kBloomShaderAsset];
      final bloomUpProg = _programs[kBloomUpShaderAsset];
      if (bloomProg != null) {
        final downMips = <(ui.Image, int, int)>[];
        ui.Image prev = sceneOut;
        var bw = (width ~/ 4).clamp(32, 480);
        var bh = (height ~/ 4).clamp(32, 270);
        final bShader = _acquireOffscreenShader(kBloomShaderAsset, bloomProg);
        for (var lvl = 0; lvl < bloomLevels; lvl++) {
          bShader
            ..setFloat(0, bw.toDouble())
            ..setFloat(1, bh.toDouble())
            ..setFloat(2, lvl == 0 ? bloomThreshold : 0.0)
            ..setFloat(3, 1.0 + lvl * 0.5)
            ..setImageSampler(0, prev);
          final nextDown = _drawToImage(bShader, bw, bh);
          if (nextDown == null) break;
          downMips.add((nextDown, bw, bh));
          prev = nextDown;
          bw = (bw ~/ 2).clamp(16, 240);
          bh = (bh ~/ 2).clamp(16, 135);
          activePasses++;
        }

        if (downMips.length == 1) {
          nextBloomImage = downMips[0].$1;
        } else if (downMips.length > 1 && bloomUpProg != null) {
          final uShader = _acquireOffscreenShader(
            kBloomUpShaderAsset,
            bloomUpProg,
          );
          var curHigher = downMips.last;
          for (var lvl = downMips.length - 2; lvl >= 0; lvl--) {
            final lower = downMips[lvl];
            uShader
              ..setFloat(0, lower.$2.toDouble())
              ..setFloat(1, lower.$3.toDouble())
              ..setFloat(2, 1.0)
              ..setFloat(3, 0.85)
              ..setImageSampler(0, curHigher.$1)
              ..setImageSampler(1, lower.$1);
            final merged = _drawToImage(uShader, lower.$2, lower.$3);
            curHigher.$1.dispose();
            lower.$1.dispose();
            if (merged == null) {
              for (var rem = lvl - 1; rem >= 0; rem--) {
                downMips[rem].$1.dispose();
              }
              curHigher = (fallback, 1, 1);
              break;
            }
            activePasses++;
            curHigher = (merged, lower.$2, lower.$3);
          }
          if (!identical(curHigher.$1, fallback)) {
            nextBloomImage = curHigher.$1;
          }
        } else if (downMips.isNotEmpty) {
          for (var lvl = 0; lvl < downMips.length - 1; lvl++) {
            downMips[lvl].$1.dispose();
          }
          nextBloomImage = downMips.last.$1;
        }
      }
    }

    _retireImage(_activeBloomImage);
    _activeBloomImage = nextBloomImage;
    final ui.Image bloomTex = nextBloomImage ?? fallback;

    _replaceComposite(
      _CompositeSnapshot(
        sceneOut: sceneOut.clone(),
        bloomTex: bloomTex.clone(),
        heldImage: (_heldImage ?? sceneOut).clone(),
        playingCover: (_coverAtlas.playingCoverImage ?? fallback).clone(),
        sceneWidth: width,
        sceneHeight: height,
        exposure: exposure,
        bloomIntensity: bloomLevels > 0 ? bloomIntensity : 0.0,
        vignette: vignette,
        saturation: saturation,
        contrast: contrast,
        grain: grain,
        rcasStrength: profile.rcasStrength,
        chromatic: profile.enableDoF ? chromatic : 0.0,
        transKind: transKind,
        transProgress: frame.transitionProgress,
        transSeed: (frame.transitionSeed & 0xFFFF).toDouble(),
        hasCover: _coverAtlas.playingCoverImage != null,
        transColor: List<double>.from(frame.transitionColor),
        transCutin: List<double>.from(frame.transitionCutin),
        transExtra: List<double>.from(frame.transitionExtra),
        flare: flare,
        leak: leak,
        leakX: leakX,
        leakY: leakY,
        bypassToneMap: sceneAlreadySdr,
        useCompositeShader: useCompositeShader,
        pixelArt: spec.pixelArt,
      ),
    );

    _drawnKey = drawnKey;
    onFrameReady(aspect);

    sw.stop();
    final frameMs = sw.elapsedMicroseconds / 1000.0;
    _smoothedFrameMs = _smoothedFrameMs == 0.0
        ? frameMs
        : _smoothedFrameMs * 0.85 + frameMs * 0.15;

    _windowFrames++;
    if (_lastFpsWindowUs == 0) {
      _lastFpsWindowUs = nowUs;
    } else if (nowUs - _lastFpsWindowUs >= 500000) {
      final secs = (nowUs - _lastFpsWindowUs) / 1000000.0;
      final fps = _windowFrames / secs;
      _windowFrames = 0;
      _lastFpsWindowUs = nowUs;
      onPerfStats(
        VisualizerPerfStats(
          fps: fps,
          frameMs: _smoothedFrameMs,
          renderScale: scale,
          activePasses: activePasses + (useCompositeShader ? 1 : 0),
          effectiveTier: profile.tier,
        ),
      );
    }
  }

  /// Paints the latest composited visualizer frame directly onto [canvas]
  /// within `0, 0, size.width, size.height`. Skips `composite.frag` when the
  /// scene already output final sRGB and no transition changes the picture.
  void paintComposite(ui.Canvas canvas, ui.Size size, {bool preview = false}) {
    final c = _composite;
    if (_disposed || c == null || size.width < 1 || size.height < 1) {
      return;
    }
    if (!c.useCompositeShader) {
      // A rect filled through an ImageShader rather than drawImageRect: on the
      // RK3566 (Mali-G52, Panfrost) drawing any image with drawImageRect here
      // made each frame's fragment job about four times longer whatever the
      // size of the rect, while the same image through an ImageShader costs
      // what a solid fill does. The scene is drawn at most at its own size, so
      // bilinear filtering matches mipmapped filtering; the Lab preview can
      // be smaller than the scene and keeps mipmaps. Pixel art is drawn up
      // texel for texel, its pixels as blocks with sharp edges.
      final matrix = Float64List(16)
        ..[0] = size.width / c.sceneOut.width
        ..[5] = size.height / c.sceneOut.height
        ..[10] = 1.0
        ..[15] = 1.0;
      final sceneShader = ui.ImageShader(
        c.sceneOut,
        ui.TileMode.clamp,
        ui.TileMode.clamp,
        matrix,
        filterQuality: c.pixelArt
            ? ui.FilterQuality.none
            : (preview ? ui.FilterQuality.medium : ui.FilterQuality.low),
      );
      canvas.drawRect(
        ui.Offset.zero & size,
        ui.Paint()
          ..shader = sceneShader
          ..blendMode = ui.BlendMode.src,
      );
      sceneShader.dispose();
      return;
    }
    final compProg = _programs[kCompositeShaderAsset];
    if (compProg == null) return;

    final shader = preview
        ? (_previewCompositeShader ??= compProg.fragmentShader())
        : (_surfaceCompositeShader ??= compProg.fragmentShader());

    _bindCompositeShader(shader, c, size.width, size.height);
    canvas.drawRect(
      ui.Offset.zero & size,
      ui.Paint()
        ..shader = shader
        ..blendMode = ui.BlendMode.src,
    );
  }

  ui.Image? _drawCompositeToImage(_CompositeSnapshot c) {
    if (!c.useCompositeShader) {
      final recorder = ui.PictureRecorder();
      final canvas = ui.Canvas(recorder);
      canvas.drawImage(
        c.sceneOut,
        ui.Offset.zero,
        ui.Paint()..blendMode = ui.BlendMode.src,
      );
      final picture = recorder.endRecording();
      try {
        return picture.toImageSync(c.sceneOut.width, c.sceneOut.height);
      } finally {
        picture.dispose();
      }
    }
    final compProg = _programs[kCompositeShaderAsset];
    if (compProg == null) return null;
    final shader = _heldCompositeShader ??= compProg.fragmentShader();
    _bindCompositeShader(
      shader,
      c,
      c.sceneWidth.toDouble(),
      c.sceneHeight.toDouble(),
    );
    return _drawToImage(shader, c.sceneWidth, c.sceneHeight);
  }

  void _bindCompositeShader(
    ui.FragmentShader shader,
    _CompositeSnapshot c,
    double outWidth,
    double outHeight,
  ) {
    final tColor = c.transColor;
    final tCutin = c.transCutin;
    final tExtra = c.transExtra;

    shader
      ..setFloat(0, outWidth)
      ..setFloat(1, outHeight)
      ..setFloat(2, c.sceneWidth.toDouble())
      ..setFloat(3, c.sceneHeight.toDouble())
      ..setFloat(4, c.exposure)
      ..setFloat(5, c.bloomIntensity)
      ..setFloat(6, c.vignette)
      ..setFloat(7, c.saturation)
      ..setFloat(8, c.contrast)
      ..setFloat(9, c.grain)
      ..setFloat(10, c.rcasStrength)
      ..setFloat(11, c.chromatic)
      ..setFloat(12, c.transKind.toDouble())
      ..setFloat(13, c.transProgress)
      ..setFloat(14, c.transSeed)
      ..setFloat(15, c.hasCover ? 1.0 : 0.0)
      ..setFloat(16, tColor.isNotEmpty ? tColor[0] : 0.0)
      ..setFloat(17, tColor.length > 1 ? tColor[1] : 0.0)
      ..setFloat(18, tColor.length > 2 ? tColor[2] : 0.0)
      ..setFloat(19, tColor.length > 3 ? tColor[3] : 1.0)
      ..setFloat(20, tCutin.isNotEmpty ? tCutin[0] : 0.0)
      ..setFloat(21, tCutin.length > 1 ? tCutin[1] : 0.0)
      ..setFloat(22, tCutin.length > 2 ? tCutin[2] : 0.0)
      ..setFloat(23, tCutin.length > 3 ? tCutin[3] : 0.0)
      ..setFloat(24, tExtra.isNotEmpty ? tExtra[0] : 0.0)
      ..setFloat(25, tExtra.length > 1 ? tExtra[1] : 0.0)
      ..setFloat(26, tExtra.length > 2 ? tExtra[2] : 0.0)
      ..setFloat(27, tExtra.length > 3 ? tExtra[3] : 0.0)
      ..setFloat(28, c.flare)
      ..setFloat(29, c.leak)
      ..setFloat(30, c.leakX)
      ..setFloat(31, c.leakY)
      ..setFloat(32, c.bypassToneMap ? 1.0 : 0.0)
      ..setImageSampler(0, c.sceneOut)
      ..setImageSampler(1, c.bloomTex)
      ..setImageSampler(2, c.heldImage)
      ..setImageSampler(3, c.playingCover);
  }

  ui.Image? _drawToImage(ui.FragmentShader shader, int width, int height) {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(
      ui.Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()),
      ui.Paint()
        ..shader = shader
        ..blendMode = ui.BlendMode.src,
    );
    final picture = recorder.endRecording();
    try {
      debugOnSyncReadback?.call();
      return picture.toImageSync(width, height);
    } finally {
      picture.dispose();
    }
  }

  Future<void> _ensureProgram(String assetPath) async {
    if (_disposed ||
        _programs.containsKey(assetPath) ||
        _failedPrograms.containsKey(assetPath) ||
        _loadingPrograms.contains(assetPath)) {
      return;
    }
    _loadingPrograms.add(assetPath);
    try {
      final loader =
          debugLoadProgram ?? loadProgram ?? ui.FragmentProgram.fromAsset;
      final prog = await loader(assetPath).timeout(shaderLoadTimeout);
      if (!_disposed) {
        _programs[assetPath] = prog;
      }
    } catch (e) {
      if (!_disposed) {
        final message = 'Failed to load visualizer shader $assetPath: $e';
        _failedPrograms[assetPath] = message;
        warn$(message);
        onShaderError?.call(assetPath, message);
      }
    } finally {
      _loadingPrograms.remove(assetPath);
    }
  }

  Future<void> _ensureAsset(String assetPath) async {
    if (_disposed ||
        _assets.containsKey(assetPath) ||
        _failedAssets.contains(assetPath) ||
        _loadingAssets.contains(assetPath)) {
      return;
    }
    _loadingAssets.add(assetPath);
    ui.Codec? codec;
    try {
      final data = await rootBundle.load(assetPath);
      codec = await ui.instantiateImageCodec(Uint8List.sublistView(data));
      final frame = await codec.getNextFrame();
      if (_disposed) {
        frame.image.dispose();
        return;
      }
      _assets[assetPath] = frame.image;
    } catch (_) {
      // Missing optional texture falls back cleanly to 1x1 black pixel.
      _failedAssets.add(assetPath);
    } finally {
      codec?.dispose();
      _loadingAssets.remove(assetPath);
    }
  }

  void clearVisualState() {
    _prepareGeneration++;
    _replaceComposite(null);
    _retireImage(_heldImage);
    _heldImage = null;
    _lastTransitionKind = null;
    _lastTransitionSeed = null;
    _lastTransitionProgress = -1.0;
    _activeSceneId = null;
    _drawnKey = null;
    _packedFrameIndex = null;
    _packedSceneId = null;
    _statePacker.clearVisualState();
    resetBuffers();
  }

  void resetBuffers() {
    _bufferGeneration++;
    for (final img in _currentBuffers.values) {
      _retireImage(img);
    }
    _currentBuffers.clear();
    for (final img in _prevBuffers.values) {
      _retireImage(img);
    }
    _prevBuffers.clear();
    _bufferFrameCounts.clear();
    _retireImage(_activeBloomImage);
    _activeBloomImage = null;
  }

  void dispose() {
    _disposed = true;
    _replaceComposite(null);
    resetBuffers();
    _retireImage(_heldImage);
    _heldImage = null;
    _drainRetiredImages();

    for (final shader in _offscreenShaders.values) {
      shader.dispose();
    }
    _offscreenShaders.clear();
    _surfaceCompositeShader?.dispose();
    _surfaceCompositeShader = null;
    _previewCompositeShader?.dispose();
    _previewCompositeShader = null;
    _heldCompositeShader?.dispose();
    _heldCompositeShader = null;

    for (final img in _assets.values) {
      img.dispose();
    }
    _assets.clear();
    _programs.clear();
    _failedPrograms.clear();
    _gpuReadyPrograms.clear();
    _gpuWarmingPrograms.clear();
    _programSamplerCounts.clear();
    _statePacker.dispose();
    _coverAtlas.dispose();
  }
}
