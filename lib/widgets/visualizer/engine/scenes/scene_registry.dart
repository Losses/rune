import '../scene_spec.dart';

/// Declarative catalogue of all 11 built-in visualizer scenes matching the Rust
/// `visualizer` crate preset names.
///
/// The 8 GPU scenes render via the native `visualizer-gl` backend
/// (`RuneGlTextureView`), while the 3 CPU pixel-art scenes (`aquarium`,
/// `city_craft`, `endless_subway`) render via `pixel_surface_post.frag`.
class SceneRegistry {
  static const SceneSpec armillary = SceneSpec(
    id: 'armillary',
    displayName: 'Armillary',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec bellamy = SceneSpec(
    id: 'bellamy',
    displayName: 'Bellamy',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec cityCraft = SceneSpec(
    id: 'city_craft',
    displayName: 'City Craft',
    backend: SceneBackend.cpuSurface,
    pixelArt: true,
  );

  static const SceneSpec crtWall = SceneSpec(
    id: 'crt_wall',
    displayName: 'CRT Wall',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec emojiTunnel = SceneSpec(
    id: 'emoji_tunnel',
    displayName: 'Emoji Tunnel',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec meadow = SceneSpec(
    id: 'meadow',
    displayName: 'Meadow',
    backend: SceneBackend.nativeGl,
    pixelArt: true,
  );

  static const SceneSpec endlessSubway = SceneSpec(
    id: 'endless_subway',
    displayName: 'Endless Subway',
    backend: SceneBackend.cpuSurface,
    pixelArt: true,
  );

  static const SceneSpec growth = SceneSpec(
    id: 'growth',
    displayName: 'Growth',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec neonStreet = SceneSpec(
    id: 'neon_street',
    displayName: 'Neon Street',
    backend: SceneBackend.nativeGl,
  );

  static const SceneSpec paperclip = SceneSpec(
    id: 'paperclip',
    displayName: 'Paperclip',
    backend: SceneBackend.nativeGl,
    pixelArt: true,
  );

  static const SceneSpec aquarium = SceneSpec(
    id: 'aquarium',
    displayName: 'Aquarium',
    backend: SceneBackend.cpuSurface,
    pixelArt: true,
  );

  static const SceneSpec toriiSea = SceneSpec(
    id: 'torii_sea',
    displayName: 'Torii Sea',
    backend: SceneBackend.nativeGl,
  );

  static const List<SceneSpec> all = [
    aquarium,
    armillary,
    bellamy,
    cityCraft,
    crtWall,
    emojiTunnel,
    endlessSubway,
    growth,
    meadow,
    neonStreet,
    paperclip,
    toriiSea,
  ];

  static SceneSpec get defaultScene => armillary;

  static SceneSpec byName(String nameOrId) {
    final norm = nameOrId.trim().toLowerCase().replaceAll(
      RegExp(r'[\s_-]+'),
      '',
    );
    for (final spec in all) {
      final idNorm = spec.id.toLowerCase().replaceAll('_', '');
      final nameNorm = spec.displayName.toLowerCase().replaceAll(
        RegExp(r'[\s_-]+'),
        '',
      );
      if (norm == idNorm || norm == nameNorm || norm.endsWith(idNorm)) {
        return spec;
      }
    }
    return defaultScene;
  }
}
