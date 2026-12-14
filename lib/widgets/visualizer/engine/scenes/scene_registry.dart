import '../../../../providers/visualizer_tier.dart';
import '../scene_spec.dart';

/// Declarative catalogue of all 10 built-in GLSL scenes matching the Rust
/// `visualizer` crate preset names and `assets/visualizer/` textures.
class SceneRegistry {
  static const SceneSpec armillary = SceneSpec(
    id: 'armillary',
    displayName: 'Armillary',
    bloomScale: 1.0,
    passes: [
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/armillary.frag',
        liteShaderAsset: 'lib/shaders/visualizer/armillary_lite.frag',
        scale: 0.75,
        inputs: [PassInput.state()],
      ),
    ],
  );

  static const SceneSpec bellamy = SceneSpec(
    id: 'bellamy',
    displayName: 'Bellamy',
    bloomScale: 0.0,
    // Flat colours in final sRGB: no tone mapping, bloom or composite pass.
    bypassToneMap: true,
    passes: [
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/bellamy.frag',
        inputs: [PassInput.state()],
      ),
    ],
  );

  static const SceneSpec cityCraft = SceneSpec(
    id: 'city_craft',
    displayName: 'City Craft',
    bloomScale: 0.0,
    bypassToneMap: true,
    pixelArt: true,
    passes: [
      // The CPU finishes the frame at art resolution; this pass scales it up.
      // It reads only uHead and the surface, so no state texture is packed.
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/pixel_surface_post.frag',
        scale: 1.0,
        inputs: [PassInput.cpuSurface()],
      ),
    ],
  );

  static const SceneSpec crtWall = SceneSpec(
    id: 'crt_wall',
    displayName: 'CRT Wall',
    bloomScale: 1.0,
    assets: [
      'assets/visualizer/crt_wall/plastic.png',
      'assets/visualizer/crt_wall/plastic_tone.png',
    ],
    passes: [
      PassSpec(
        id: 'scope_buf',
        shaderAsset: 'lib/shaders/visualizer/crt_wall_scope.frag',
        scale: 0.3,
        persistent: true,
        inputs: [PassInput.state(), PassInput.prev('scope_buf')],
      ),
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/crt_wall_view.frag',
        liteShaderAsset: 'lib/shaders/visualizer/crt_wall_view_lite.frag',
        t0ShaderAsset: 'lib/shaders/visualizer/crt_wall_view_t0.frag',
        t0Scale: 0.75,
        inputs: [
          PassInput.state(),
          PassInput.buffer('scope_buf'),
          PassInput.coverAtlas(),
          PassInput.asset(0),
          PassInput.asset(1),
        ],
      ),
    ],
  );

  static const SceneSpec emojiTunnel = SceneSpec(
    id: 'emoji_tunnel',
    displayName: 'Emoji Tunnel',
    bloomScale: 1.0,
    assets: [
      'assets/visualizer/emoji_tunnel/emoji.png',
      'assets/visualizer/emoji_tunnel/crests.png',
    ],
    passes: [
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/emoji_tunnel.frag',
        liteShaderAsset: 'lib/shaders/visualizer/emoji_tunnel_lite.frag',
        scale: 1.0,
        t0Scale: 0.75,
        inputs: [
          PassInput.state(),
          PassInput.asset(0),
          PassInput.asset(1),
          PassInput.noise(),
        ],
      ),
    ],
  );

  static const SceneSpec endlessSubway = SceneSpec(
    id: 'endless_subway',
    displayName: 'Endless Subway',
    bloomScale: 0.0,
    bypassToneMap: true,
    pixelArt: true,
    usesCovers: false,
    passes: [
      // The CPU finishes the frame at art resolution; this pass scales it up.
      // Rust reads cover bytes directly, so no GPU cover atlas is needed.
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/pixel_surface_post.frag',
        scale: 1.0,
        inputs: [PassInput.cpuSurface()],
      ),
    ],
  );

  static const SceneSpec growth = SceneSpec(
    id: 'growth',
    displayName: 'Growth',
    bloomScale: 1.0,
    assets: [
      'assets/visualizer/growth/surface.png',
      'assets/visualizer/growth/surface_tone.png',
    ],
    passes: [
      PassSpec(
        id: 'lit',
        shaderAsset: 'lib/shaders/visualizer/growth_view.frag',
        liteShaderAsset: 'lib/shaders/visualizer/growth_view_lite.frag',
        scale: 0.67,
        inputs: [PassInput.state(), PassInput.asset(0), PassInput.asset(1)],
      ),
      PassSpec(
        id: 'depth',
        shaderAsset: 'lib/shaders/visualizer/growth_depth.frag',
        scale: 0.35,
        minTier: VisualizerTier.t2,
        inputs: [PassInput.state()],
      ),
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/growth_dof.frag',
        minTier: VisualizerTier.t2,
        inputs: [
          PassInput.buffer('lit'),
          PassInput.buffer('depth'),
        ],
      ),
    ],
  );

  static const SceneSpec neonStreet = SceneSpec(
    id: 'neon_street',
    displayName: 'Neon Street',
    bloomScale: 1.0,
    assets: [
      'assets/visualizer/neon_street/glyphs.png',
      'assets/visualizer/neon_street/glyphs_a.png',
    ],
    passes: [
      PassSpec(
        id: 'street_ground',
        shaderAsset: 'lib/shaders/visualizer/neon_street_ground.frag',
        scale: 0.75,
        minTier: VisualizerTier.t1,
        inputs: [PassInput.state()],
      ),
      PassSpec(
        id: 'street_arch',
        shaderAsset: 'lib/shaders/visualizer/neon_street_arch.frag',
        scale: 0.75,
        minTier: VisualizerTier.t1,
        inputs: [
          PassInput.state(),
          PassInput.asset(0),
          PassInput.asset(1),
          PassInput.buffer('street_ground'),
        ],
      ),
      PassSpec(
        id: 'street',
        shaderAsset: 'lib/shaders/visualizer/neon_street_street.frag',
        liteShaderAsset: 'lib/shaders/visualizer/neon_street_street_lite.frag',
        t0ShaderAsset: 'lib/shaders/visualizer/neon_street_street_t0.frag',
        scale: 0.75,
        inputs: [
          PassInput.state(),
          PassInput.asset(0),
          PassInput.asset(1),
          PassInput.buffer('street_arch'),
        ],
      ),
      PassSpec(
        id: 'depth',
        shaderAsset: 'lib/shaders/visualizer/neon_street_depth.frag',
        scale: 0.50,
        minTier: VisualizerTier.t1,
        inputs: [PassInput.state()],
      ),
      PassSpec(
        id: 'trail',
        shaderAsset: 'lib/shaders/visualizer/neon_street_compose.frag',
        scale: 0.75,
        minTier: VisualizerTier.t1,
        persistent: true,
        inputs: [
          PassInput.buffer('street'),
          PassInput.buffer('depth'),
          PassInput.prev('trail'),
        ],
      ),
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/neon_street_grade.frag',
        scale: 0.75,
        inputs: [
          PassInput.buffer('trail'),
          PassInput.buffer('street'),
        ],
      ),
    ],
  );

  static const SceneSpec paperclip = SceneSpec(
    id: 'paperclip',
    displayName: 'Paperclip',
    bloomScale: 0.0,
    bypassToneMap: true,
    // Its pixels are four of the screen's render size wide on every tier:
    // the scene is drawn at a quarter of it, one pixel per pixel of the art,
    // already fewer than T0's 0.35 would leave, and drawn up without
    // smoothing. Taken from the tier-scaled size they were 11 screen pixels
    // wide on T0 with blurred edges.
    pixelArt: true,
    passes: [
      PassSpec(
        id: 'lo',
        shaderAsset: 'lib/shaders/visualizer/paperclip_view.frag',
        scale: 0.25,
        scaleOfScreen: true,
        inputs: [PassInput.state()],
      ),
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/paperclip_pixel.frag',
        scale: 0.25,
        scaleOfScreen: true,
        inputs: [PassInput.buffer('lo')],
      ),
    ],
  );

  static const SceneSpec aquarium = SceneSpec(
    id: 'aquarium',
    displayName: 'Aquarium',
    bloomScale: 0.0,
    bypassToneMap: true,
    pixelArt: true,
    passes: [
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/pixel_surface_post.frag',
        scale: 1.0,
        inputs: [PassInput.cpuSurface()],
      ),
    ],
  );

  static const SceneSpec toriiSea = SceneSpec(
    id: 'torii_sea',
    displayName: 'Torii Sea',
    bloomScale: 1.0,
    passes: [
      PassSpec(
        id: 'out',
        shaderAsset: 'lib/shaders/visualizer/torii_sea.frag',
        liteShaderAsset: 'lib/shaders/visualizer/torii_sea_lite.frag',
        t0ShaderAsset: 'lib/shaders/visualizer/torii_sea_t0.frag',
        scale: 0.75,
        inputs: [PassInput.state()],
      ),
    ],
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
