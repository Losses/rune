/// Rendering backend used for a built-in visualizer scene.
enum SceneBackend {
  /// Rendered natively via `visualizer-gl` (`RuneGlTextureView`).
  nativeGl,

  /// Rasterized on the CPU in Rust and scaled onto the canvas via
  /// `pixel_surface_post.frag`.
  cpuSurface,
}

/// Declarative metadata for one built-in visualizer scene.
class SceneSpec {
  const SceneSpec({
    required this.id,
    required this.displayName,
    required this.backend,
    this.pixelArt = false,
  });

  final String id;
  final String displayName;
  final SceneBackend backend;

  /// Whether the scene's picture is pixel art (sharp integer-scaled pixels).
  final bool pixelArt;

  /// Whether this scene renders via the native OpenGL (`visualizer-gl`)
  /// backend.
  bool get isNativeGl => backend == SceneBackend.nativeGl;

  /// Whether this scene renders via the CPU pixel-art surface path.
  bool get isCpuSurface => backend == SceneBackend.cpuSurface;

  /// Whether this scene's picture is a CPU-rasterized pixel-art surface that
  /// must be drawn at the true physical canvas size so its art scales by whole
  /// physical pixels without non-integer nearest-neighbour crawl.
  bool get rendersAtPhysicalSize => isCpuSurface && pixelArt;
}
