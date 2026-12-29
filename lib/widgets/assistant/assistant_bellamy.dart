import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui';

import 'assistant_cast.dart';

/// Floats in the sheep's block layout: 64 vec4 blocks of `uHead`, the leading
/// blocks of the Bellamy scene's state (`bellamy_blocks.glsl`).
const int kBellamySheepBlockFloats = 256;

/// The sheep's canvas in the original's pixels, as the assistant shader draws it:
/// wide enough for the head and tail, tall enough for a bounce and a sleep.
const double kBellamyCanvasWidth = 140;
const double kBellamyCanvasHeight = 140;

/// The top of the sheep's head in canvas coordinates, relative to the canvas
/// centre (x left, y down). The bubble's tail aims here so it points at the
/// head rather than the middle of the body.
const Offset kBellamyHeadAnchor = Offset(-36, -20);

/// The letterboxed canvas the sheep shader draws into [box], matching the
/// uniform scale the painter feeds the shader.
Rect bellamyCanvasInBox(Rect box) {
  final scale = math.min(
    box.width / kBellamyCanvasWidth,
    box.height / kBellamyCanvasHeight,
  );
  return Rect.fromCenter(
    center: box.center,
    width: kBellamyCanvasWidth * scale,
    height: kBellamyCanvasHeight * scale,
  );
}

/// The head anchor mapped into [box]'s coordinates.
Offset bellamyHeadInBox(Rect box) {
  final canvas = bellamyCanvasInBox(box);
  final scale = canvas.width / kBellamyCanvasWidth;
  return canvas.center + kBellamyHeadAnchor * scale;
}

/// The default outfit, matching `skin`'s default (`0`) in `scene.toml`.
const AssistantSkin kBellamyClassicSkin = AssistantSkin(name: 'Classic', id: 0);

/// All eight outfits of the Bellamy scene, in `scene.toml` order. The names and ids
/// match `skin_id_named` in Rust.
const List<AssistantSkin> kBellamySkins = [
  kBellamyClassicSkin,
  AssistantSkin(name: 'Pink bow', id: 1),
  AssistantSkin(name: 'Top hat', id: 2),
  AssistantSkin(name: 'Pink with sunglasses', id: 3),
  AssistantSkin(name: 'Red cap', id: 4),
  AssistantSkin(name: 'Peace badge', id: 5),
  AssistantSkin(name: 'Punk', id: 6),
  AssistantSkin(name: 'Cowboy', id: 7),
];

/// Interpolates two packed shader block arrays [a] and [b] by [t] in `[0, 1]`,
/// respecting per-lane jump thresholds in [jumps]: lanes whose delta exceeds
/// `jumps[i]` (or whose jump threshold is `0`) snap directly to `b[i]`, matching
/// the Rust visualizer scene's `write_state` interpolation.
Float32List lerpShaderBlocks(
  List<double> a,
  List<double> b,
  List<double> jumps,
  double t,
) {
  final n = b.length;
  final out = Float32List(n);
  if (n == 0) return out;
  if (t >= 1.0 || a.length != n) {
    for (var i = 0; i < n; i++) {
      out[i] = b[i];
    }
    return out;
  }
  final hasJumps = jumps.length == n;
  for (var i = 0; i < n; i++) {
    final from = a[i];
    final to = b[i];
    final maxJump = hasJumps ? jumps[i] : 0.0;
    if (maxJump > 0.0 && (to - from).abs() <= maxJump) {
      out[i] = from + (to - from) * t;
    } else {
      out[i] = to;
    }
  }
  return out;
}
