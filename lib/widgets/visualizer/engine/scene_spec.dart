import '../../../providers/visualizer_tier.dart';

/// Sampler slot source binding declared by a [PassSpec].
sealed class PassInput {
  const PassInput();

  /// The 128x128 RGBA8 packed CPU state texture (`uState`).
  const factory PassInput.state() = PassInputState;

  /// Previous frame of a named persistent buffer (`prev:<id>`), falling back to
  /// a 1x1 black pixel before frame 1.
  const factory PassInput.prev(String targetId) = PassInputPrev;

  /// Output image of a preceding pass (`<id>`).
  const factory PassInput.buffer(String targetId, {bool linear}) =
      PassInputBuffer;

  /// Static PNG asset index in [SceneSpec.assets].
  const factory PassInput.asset(int assetIndex) = PassInputAsset;

  /// The 8x8 album cover atlas maintained by [CoverAtlas].
  const factory PassInput.coverAtlas() = PassInputCoverAtlas;

  /// The shared tiling noise texture ([kNoiseTextureAsset]), sampled with
  /// bilinear filtering (`uNoise`, read through `noise_tex.glsl`).
  const factory PassInput.noise() = PassInputNoise;

  /// Optional CPU-rasterized RGBA8 texture emitted by Rust for this frame,
  /// uploaded atomically alongside `SceneUniforms` (and `uState` when an
  /// active pass reads it).
  const factory PassInput.cpuSurface() = PassInputCpuSurface;
}

final class PassInputState extends PassInput {
  const PassInputState();
}

final class PassInputPrev extends PassInput {
  const PassInputPrev(this.targetId);
  final String targetId;
}

final class PassInputBuffer extends PassInput {
  const PassInputBuffer(this.targetId, {this.linear = false});
  final String targetId;
  final bool linear;
}

final class PassInputAsset extends PassInput {
  const PassInputAsset(this.assetIndex);
  final int assetIndex;
}

final class PassInputCoverAtlas extends PassInput {
  const PassInputCoverAtlas();
}

final class PassInputNoise extends PassInput {
  const PassInputNoise();
}

final class PassInputCpuSurface extends PassInput {
  const PassInputCpuSurface();
}

/// Gradient noise tile behind [PassInput.noise], written by
/// scripts/visualizer_noise_texture.py.
const String kNoiseTextureAsset = 'assets/visualizer/noise.png';

/// Optional CPU state expansion callback invoked before packing [StatePacker].
typedef SceneStateUpdater = List<double> Function({
  required double time,
  required double dt,
  required double energy,
  required double bass,
  required double mid,
  required double treble,
  required double beat,
  required double phase,
  required double onset,
  required VisualizerTier tier,
  required List<double> inputs,
  required List<double> params,
});

/// Single shader pass in a [SceneSpec] render graph.
class PassSpec {
  const PassSpec({
    required this.id,
    required this.shaderAsset,
    this.liteShaderAsset,
    this.t0ShaderAsset,
    this.scale = 1.0,
    this.t0Scale,
    this.scaleOfScreen = false,
    this.minTier = VisualizerTier.t0,
    this.persistent = false,
    this.frameDivisor = 1,
    this.inputs = const [PassInput.state()],
  });

  /// Logical target buffer id (`'out'` for final scene color output).
  final String id;

  /// Flutter shader asset path registered in `pubspec.yaml`.
  final String shaderAsset;

  /// Optional lightweight shader asset used for T0 and T1 budgets.
  final String? liteShaderAsset;

  /// Optional shader asset for T0 alone, where embedded GPUs leave out the
  /// scene's costliest objects; T0 uses [liteShaderAsset] without it.
  final String? t0ShaderAsset;

  /// Resolution multiplier relative to tier-scaled scene size (`(0, 1]`).
  final double scale;

  /// Optional resolution multiplier for T0 alone, where it replaces [scale].
  final double? t0Scale;

  /// Whether [scale] multiplies the screen's render size
  /// (visualizerRenderSize) instead of the tier-scaled scene size, never
  /// past the latter. A pass of pixel art draws one pixel per pixel of the
  /// art, already fewer than any tier's scale would leave; taken from the
  /// screen, its pixels are as big on every tier.
  final bool scaleOfScreen;

  /// Minimum GPU tier required to run this pass; skipped on lower tiers.
  final VisualizerTier minTier;

  /// Whether this buffer retains ping-pong history across frames (`prev:<id>`).
  final bool persistent;

  /// Update cadence divisor (`1` = every frame, `2` = every 2nd frame, etc.).
  final int frameDivisor;

  /// Ordered `sampler2D` bindings matching the `.frag` uniform declarations.
  final List<PassInput> inputs;

  /// Resolves the shader asset path for [tier]: [t0ShaderAsset] on T0, then
  /// [liteShaderAsset] on T0/T1, else [shaderAsset].
  String shaderAssetForTier(VisualizerTier tier) {
    if (tier == VisualizerTier.t0 && t0ShaderAsset != null) {
      return t0ShaderAsset!;
    }
    if (tier.number <= 1 && liteShaderAsset != null) {
      return liteShaderAsset!;
    }
    return shaderAsset;
  }

  /// Resolves the resolution multiplier for [tier]: [t0Scale] on T0 when set,
  /// else [scale].
  double scaleForTier(VisualizerTier tier) {
    if (tier == VisualizerTier.t0 && t0Scale != null) return t0Scale!;
    return scale;
  }

  /// The size this pass draws at on [tier], for a scene drawn at [sceneSize]
  /// (tier-scaled) on a screen whose render size is [screenSize].
  (int, int) sizeFor(
    VisualizerTier tier, {
    required (int, int) sceneSize,
    required (int, int) screenSize,
  }) {
    final (width, height) = sceneSize;
    final (fromWidth, fromHeight) = scaleOfScreen ? screenSize : sceneSize;
    final passScale = scaleForTier(tier);
    return (
      (fromWidth * passScale).round().clamp(32, width),
      (fromHeight * passScale).round().clamp(32, height),
    );
  }
}

/// Declarative definition of one built-in visualizer scene.
class SceneSpec {
  const SceneSpec({
    required this.id,
    required this.displayName,
    required this.passes,
    this.assets = const [],
    this.bloomScale = 1.0,
    this.usesCovers = false,
    this.bypassToneMap = false,
    this.pixelArt = false,
    this.stateUpdater,
  });

  final String id;
  final String displayName;
  final List<PassSpec> passes;
  final List<String> assets;
  final double bloomScale;
  final bool usesCovers;
  final bool bypassToneMap;

  /// Whether the scene's picture is pixel art: drawn up to the screen without
  /// smoothing, so that its pixels keep their sharp edges.
  final bool pixelArt;

  /// Whether this scene's picture is a CPU-rasterized pixel-art surface that
  /// must be drawn at the true physical canvas size (Pixel City). Its `out`
  /// pass scales the art by a whole number of physical pixels and maps 1:1 onto
  /// the screen, so the tier render-scale budget is bypassed for it: a second
  /// non-integer nearest-neighbour resize would make the art pixels crawl.
  bool get rendersAtPhysicalSize =>
      pixelArt &&
      passes.any(
        (p) => p.inputs.any((input) => input is PassInputCpuSurface),
      );

  final SceneStateUpdater? stateUpdater;
}
