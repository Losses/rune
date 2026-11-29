import 'dart:async';
import 'dart:collection';
import 'dart:ui' as ui;

import 'package:flutter/services.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/visualizer_tier.dart';
import 'cover_atlas.dart';
import 'scene_spec.dart';
import 'state_packer.dart';

const String kBloomShaderAsset =
    'lib/shaders/visualizer/bloom_pass.frag';
const String kCompositeShaderAsset =
    'lib/shaders/visualizer/composite.frag';

/// Executes any declarative [SceneSpec] render graph into a composited RGBA8
/// [ui.Image] using Flutter [ui.FragmentProgram] shaders and [TierProfile]
/// complexity budgets.
class ShaderGraphRenderer {
  ShaderGraphRenderer({
    required this.onImageUpdated,
    required this.onPerfStats,
  });

  final void Function(ui.Image? image, double aspect) onImageUpdated;
  final void Function(VisualizerPerfStats stats) onPerfStats;

  final StatePacker _statePacker = StatePacker();
  final CoverAtlas _coverAtlas = CoverAtlas();

  final Map<String, ui.FragmentProgram> _programs = {};
  final Set<String> _loadingPrograms = {};
  final Map<String, ui.Image> _assets = {};
  final Set<String> _loadingAssets = {};

  final Map<String, ui.Image> _currentBuffers = {};
  final Map<String, ui.Image> _prevBuffers = {};
  final Map<String, int> _bufferFrameCounts = {};

  ui.Image? _heldImage;
  int? _lastTransitionKind;
  String? _activeSceneId;
  ui.Image? _latestOutput;
  ui.Image? _retiredOutput;

  double _smoothedFrameMs = 0.0;
  int _windowFrames = 0;
  int _lastFpsWindowUs = 0;
  int _lastRenderUs = 0;
  bool _disposed = false;

  ui.Image? get latestOutput => _latestOutput;
  CoverAtlas get coverAtlas => _coverAtlas;

  /// Preload common post/bloom shaders and a scene's pass programs + assets.
  Future<void> prepareScene(SceneSpec spec) async {
    await _coverAtlas.ensureFallbackPixel();
    await _ensureProgram(kBloomShaderAsset);
    await _ensureProgram(kCompositeShaderAsset);
    for (final pass in spec.passes) {
      await _ensureProgram(pass.shaderAsset);
    }
    for (final asset in spec.assets) {
      await _ensureAsset(asset);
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
          if (!_disposed && _latestOutput != null) {
            onImageUpdated(_latestOutput, _latestAspect);
          }
        },
      ),
    );
  }

  double get _latestAspect {
    final img = _latestOutput;
    if (img == null || img.height == 0) return 16.0 / 9.0;
    return img.width / img.height;
  }

  /// Render one frame for [spec] and [frame] at logical viewport [size] and
  /// [devicePixelRatio] under [profile].
  void renderFrame({
    required SceneSpec spec,
    required VisualizerFrameSignal frame,
    required ui.Size size,
    required double devicePixelRatio,
    required TierProfile profile,
  }) {
    if (_disposed) return;
    if (size.width < 2 || size.height < 2) return;

    if (_activeSceneId != spec.id) {
      resetBuffers();
      _activeSceneId = spec.id;
    }

    final nowUs = DateTime.now().microsecondsSinceEpoch;
    final minIntervalUs = (1000000 / profile.targetFps).round();
    if (_lastRenderUs != 0 && nowUs - _lastRenderUs < minIntervalUs * 0.85) {
      return;
    }

    final fallback = _coverAtlas.fallbackPixel;
    if (fallback == null) {
      unawaited(prepareScene(spec));
      return;
    }

    // Ensure programs & assets are loaded cleanly without blocking the UI thread.
    if (!_programs.containsKey(kCompositeShaderAsset) ||
        !_programs.containsKey(kBloomShaderAsset)) {
      unawaited(prepareScene(spec));
      return;
    }
    for (final pass in spec.passes) {
      if (pass.minTier.number <= profile.tier.number &&
          !_programs.containsKey(pass.shaderAsset)) {
        unawaited(prepareScene(spec));
        return;
      }
    }
    for (final asset in spec.assets) {
      if (!_assets.containsKey(asset)) {
        unawaited(_ensureAsset(asset));
      }
    }

    final sw = Stopwatch()..start();
    _lastRenderUs = nowUs;

    final scale = profile.renderScale.clamp(0.25, 1.0);
    final (width, height) = profile.resolveRenderSize(size, devicePixelRatio);
    final aspect = width / height;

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

    final seedNorm = (frame.seed & 0xFFFF) / 65535.0;
    final songSeedNorm = (frame.songSeed & 0xFFFF) / 65535.0;
    _statePacker.writeFrame(
      spectrum: frame.spectrum,
      waveform: frame.waveform,
      music: frame.musicFloats,
      inputs: frame.inputs,
      params: frame.params,
      shot: frame.shot,
      look: frame.look,
      post: frame.post,
      coreScalars: [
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
      customState: customState,
    );
    _statePacker.scheduleUpload(() {});
    final stateImage = _statePacker.image;
    if (stateImage == null) {
      // Wait for initial RGBA8 upload rather than feeding 0x000000 (-16.0) state.
      return;
    }

    var activePasses = 0;
    ui.Image? sceneOut;

    for (var i = 0; i < spec.passes.length; i++) {
      final pass = spec.passes[i];
      if (pass.minTier.number > profile.tier.number) continue;
      if (activePasses >= profile.maxPassCount) break;

      final prog = _programs[pass.shaderAsset];
      if (prog == null) continue;

      final count = (_bufferFrameCounts[pass.id] ?? 0);
      _bufferFrameCounts[pass.id] = count + 1;
      if (pass.frameDivisor > 1 &&
          count % pass.frameDivisor != 0 &&
          _currentBuffers.containsKey(pass.id)) {
        activePasses++;
        if (pass.id == 'out') {
          sceneOut = _currentBuffers[pass.id];
        }
        continue;
      }

      final passW = (width * pass.scale).round().clamp(32, width);
      final passH = (height * pass.scale).round().clamp(32, height);
      final shader = prog.fragmentShader();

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
        ..setFloat(17, i.toDouble())
        ..setFloat(18, frame.accentR)
        ..setFloat(19, frame.accentG)
        ..setFloat(20, frame.accentB)
        ..setFloat(21, frame.hasAccent ? 1.0 : 0.0);

      for (var s = 0; s < pass.inputs.length; s++) {
        final input = pass.inputs[s];
        final ui.Image bound = switch (input) {
          PassInputState() => stateImage,
          PassInputPrev(:final targetId) =>
            _prevBuffers[targetId] ?? _currentBuffers[targetId] ?? fallback,
          PassInputBuffer(:final targetId) =>
            _currentBuffers[targetId] ?? _prevBuffers[targetId] ?? fallback,
          PassInputAsset(:final assetIndex) =>
            assetIndex < spec.assets.length
                ? (_assets[spec.assets[assetIndex]] ?? fallback)
                : fallback,
          PassInputCoverAtlas() => _coverAtlas.atlasImage ?? fallback,
        };
        shader.setImageSampler(s, bound);
      }

      final rendered = _drawToImage(shader, passW, passH);
      shader.dispose();
      if (rendered == null) continue;

      activePasses++;
      final oldCurr = _currentBuffers[pass.id];
      if (pass.persistent && profile.enableTrailPasses) {
        final oldPrev = _prevBuffers[pass.id];
        if (oldCurr != null) {
          _prevBuffers[pass.id] = oldCurr;
          oldPrev?.dispose();
        }
      } else {
        oldCurr?.dispose();
        _prevBuffers.remove(pass.id)?.dispose();
      }
      _currentBuffers[pass.id] = rendered;
      if (pass.id == 'out') {
        sceneOut = rendered;
      }
    }

    sceneOut ??= _currentBuffers['out'] ?? fallback;

    // Optional Bloom chain
    final post = frame.post;
    final exposure = post.isNotEmpty ? post[0] : 0.0;
    final bloomIntensity =
        (post.length > 1 ? post[1] : 0.25) * spec.bloomScale;
    final bloomThreshold = post.length > 2 ? post[2] : 0.72;
    final chromatic = post.length > 4 ? post[4] : 0.0;
    final vignette = post.length > 5 ? post[5] : 0.22;
    final grain = post.length > 6 ? post[6] : 0.0;
    final contrast = post.length > 7 ? post[7] : 1.0;
    final saturation = post.length > 8 ? post[8] : 1.0;
    final flare = post.length > 9 ? post[9] : 0.0;
    final leak = post.length > 12 ? post[12] : 0.0;
    final leakX = post.length > 13 ? post[13] : 0.5;
    final leakY = post.length > 14 ? post[14] : 0.5;

    ui.Image bloomTex = fallback;
    final bloomLevels =
        (!spec.bypassToneMap && bloomIntensity > 0.01) ? profile.bloomLevels : 0;
    final ownedBloom = Queue<ui.Image>();
    if (bloomLevels > 0) {
      final bloomProg = _programs[kBloomShaderAsset];
      if (bloomProg != null) {
        ui.Image prev = sceneOut;
        var bw = (width ~/ 2).clamp(32, 960);
        var bh = (height ~/ 2).clamp(32, 540);
        for (var lvl = 0; lvl < bloomLevels; lvl++) {
          final bShader = bloomProg.fragmentShader();
          bShader
            ..setFloat(0, bw.toDouble())
            ..setFloat(1, bh.toDouble())
            ..setFloat(2, lvl == 0 ? bloomThreshold : 0.0)
            ..setFloat(3, 1.0 + lvl * 0.6)
            ..setImageSampler(0, prev);
          final nextBloom = _drawToImage(bShader, bw, bh);
          bShader.dispose();
          if (nextBloom == null) break;
          ownedBloom.add(nextBloom);
          prev = nextBloom;
          bloomTex = nextBloom;
          bw = (bw ~/ 2).clamp(16, 480);
          bh = (bh ~/ 2).clamp(16, 270);
          activePasses++;
        }
      }
    }

    // Capture held transition frame on transition entry
    final transKind = frame.transitionKind;
    if (transKind >= 0 && _lastTransitionKind != transKind && _latestOutput != null) {
      // Keep snapshot for dissolve/glitch/mosaic
      if (_heldImage == null && _latestOutput != null) {
        _heldImage = _cloneImage(_latestOutput!);
      }
    } else if (transKind < 0 && _heldImage != null) {
      _heldImage?.dispose();
      _heldImage = null;
    }
    _lastTransitionKind = transKind;

    // Final composite + post-process + transition + fused RCAS pass
    final compProg = _programs[kCompositeShaderAsset]!;
    final compShader = compProg.fragmentShader();
    final tColor = frame.transitionColor;
    final tCutin = frame.transitionCutin;
    final tExtra = frame.transitionExtra;

    compShader
      ..setFloat(0, width.toDouble())
      ..setFloat(1, height.toDouble())
      ..setFloat(2, exposure)
      ..setFloat(3, bloomLevels > 0 ? bloomIntensity : 0.0)
      ..setFloat(4, vignette)
      ..setFloat(5, saturation)
      ..setFloat(6, contrast)
      ..setFloat(7, grain)
      ..setFloat(8, profile.rcasStrength)
      ..setFloat(9, profile.enableDoF ? chromatic : 0.0)
      ..setFloat(10, transKind.toDouble())
      ..setFloat(11, frame.transitionProgress)
      ..setFloat(12, (frame.transitionSeed & 0xFFFF).toDouble())
      ..setFloat(13, _coverAtlas.playingCoverImage != null ? 1.0 : 0.0)
      ..setFloat(14, tColor.isNotEmpty ? tColor[0] : frame.accentR)
      ..setFloat(15, tColor.length > 1 ? tColor[1] : frame.accentG)
      ..setFloat(16, tColor.length > 2 ? tColor[2] : frame.accentB)
      ..setFloat(17, tColor.length > 3 ? tColor[3] : 1.0)
      ..setFloat(18, tCutin.isNotEmpty ? tCutin[0] : 0.0)
      ..setFloat(19, tCutin.length > 1 ? tCutin[1] : 0.0)
      ..setFloat(20, tCutin.length > 2 ? tCutin[2] : 0.0)
      ..setFloat(21, tCutin.length > 3 ? tCutin[3] : 0.0)
      ..setFloat(22, tExtra.isNotEmpty ? tExtra[0] : 0.0)
      ..setFloat(23, tExtra.length > 1 ? tExtra[1] : 0.0)
      ..setFloat(24, tExtra.length > 2 ? tExtra[2] : 0.0)
      ..setFloat(25, tExtra.length > 3 ? tExtra[3] : 0.0)
      ..setFloat(26, flare)
      ..setFloat(27, leak)
      ..setFloat(28, leakX)
      ..setFloat(29, leakY)
      ..setFloat(30, spec.bypassToneMap ? 1.0 : 0.0)
      ..setImageSampler(0, sceneOut)
      ..setImageSampler(1, bloomTex)
      ..setImageSampler(2, _heldImage ?? sceneOut)
      ..setImageSampler(3, _coverAtlas.playingCoverImage ?? fallback);

    final finalImage = _drawToImage(compShader, width, height);
    compShader.dispose();

    for (final b in ownedBloom) {
      b.dispose();
    }

    if (finalImage != null) {
      final oldRetired = _retiredOutput;
      _retiredOutput = _latestOutput;
      _latestOutput = finalImage;
      onImageUpdated(finalImage, aspect);
      oldRetired?.dispose();
    }

    sw.stop();
    final frameMs = sw.elapsedMicroseconds / 1000.0;
    _smoothedFrameMs =
        _smoothedFrameMs == 0.0 ? frameMs : _smoothedFrameMs * 0.85 + frameMs * 0.15;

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
          activePasses: activePasses + 1,
          effectiveTier: profile.tier,
        ),
      );
    }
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
      return picture.toImageSync(width, height);
    } finally {
      picture.dispose();
    }
  }

  ui.Image? _cloneImage(ui.Image src) {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawImage(src, ui.Offset.zero, ui.Paint());
    final picture = recorder.endRecording();
    try {
      return picture.toImageSync(src.width, src.height);
    } finally {
      picture.dispose();
    }
  }

  Future<void> _ensureProgram(String assetPath) async {
    if (_disposed ||
        _programs.containsKey(assetPath) ||
        _loadingPrograms.contains(assetPath)) {
      return;
    }
    _loadingPrograms.add(assetPath);
    try {
      final prog = await ui.FragmentProgram.fromAsset(assetPath);
      if (!_disposed) {
        _programs[assetPath] = prog;
      }
    } finally {
      _loadingPrograms.remove(assetPath);
    }
  }

  Future<void> _ensureAsset(String assetPath) async {
    if (_disposed ||
        _assets.containsKey(assetPath) ||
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
    } finally {
      codec?.dispose();
      _loadingAssets.remove(assetPath);
    }
  }

  void resetBuffers() {
    for (final img in _currentBuffers.values) {
      img.dispose();
    }
    _currentBuffers.clear();
    for (final img in _prevBuffers.values) {
      img.dispose();
    }
    _prevBuffers.clear();
    _bufferFrameCounts.clear();
  }

  void dispose() {
    _disposed = true;
    resetBuffers();
    _heldImage?.dispose();
    _heldImage = null;
    _latestOutput?.dispose();
    _latestOutput = null;
    _retiredOutput?.dispose();
    _retiredOutput = null;
    for (final img in _assets.values) {
      img.dispose();
    }
    _assets.clear();
    _programs.clear();
    _statePacker.dispose();
    _coverAtlas.dispose();
  }
}
