import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';

const String _noiseTextureAsset = 'assets/visualizer/noise.png';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // noise_tex.glsl reads the tile at (fract(p / 16) * 256 + 0.5) / 257 with
  // clamped bilinear filtering, so it wraps only if the texture is 257 texels
  // square and its last column and row repeat its first.
  test('the noise texture is a 257 texel tile whose last row and column wrap',
      () async {
    final bytes = File(_noiseTextureAsset).readAsBytesSync();
    final codec = await ui.instantiateImageCodec(bytes);
    final image = (await codec.getNextFrame()).image;
    expect(image.width, 257);
    expect(image.height, 257);
    final rgba = (await image.toByteData())!;
    int grey(int x, int y) => rgba.getUint8((y * 257 + x) * 4);
    for (var i = 0; i < 257; i++) {
      expect(grey(256, i), grey(0, i), reason: 'column wrap at row $i');
      expect(grey(i, 256), grey(i, 0), reason: 'row wrap at column $i');
    }
    final values = {for (var i = 0; i < 257 * 257; i++) rgba.getUint8(i * 4)};
    expect(values.length, greaterThan(64), reason: 'the tile holds noise');

    // The noise runs on across the wrap: the step from the tile's last texel
    // (255) to the copy of its first (256) is no bigger than steps inside.
    var inside = 0;
    for (var y = 0; y < 257; y++) {
      for (var x = 0; x < 255; x++) {
        final dx = (grey(x + 1, y) - grey(x, y)).abs();
        final dy = (grey(y, x + 1) - grey(y, x)).abs();
        inside = [inside, dx, dy].reduce((a, b) => a > b ? a : b);
      }
    }
    for (var i = 0; i < 257; i++) {
      expect((grey(256, i) - grey(255, i)).abs(), lessThanOrEqualTo(inside),
          reason: 'seam across columns at row $i');
      expect((grey(i, 256) - grey(i, 255)).abs(), lessThanOrEqualTo(inside),
          reason: 'seam across rows at column $i');
    }
  });

  test('visualizer-gl delegates noise to the built-in texture table', () {
    final renderer = File('visualizer-gl/src/renderer.rs').readAsStringSync();
    final assets = File('visualizer/src/assets.rs').readAsStringSync();
    expect(renderer, contains('visualizer::builtin_texture('));
    // The textures! table expands through asset! to include_bytes! in
    // standalone builds and to the shared bundle in macOS releases.
    expect(assets, contains(RegExp(r'textures!\s*\([^)]*"noise\.png"')));
    expect(assets, contains(r'include_bytes!($source)'));
  });
}
