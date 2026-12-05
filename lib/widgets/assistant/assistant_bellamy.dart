import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui';

import '../../bindings/bindings.dart';

/// Floats in the sheep's block layout: 64 vec4 blocks of `uHead`, the leading
/// blocks of the Bellamy scene's state (`bellamy_blocks.glsl`).
const int kBellamySheepBlockFloats = 256;

/// The sheep's canvas in the original's pixels, as the assistant shader draws it:
/// wide enough for the head and tail, tall enough for a bounce and a sleep.
const double kBellamyCanvasWidth = 124;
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

/// One outfit of the sheep: the wool's colour, the ink of its outlines and
/// face, and the white of its eyes. The blocks carry these to the shader, so
/// switching a skin redraws the same poses in new colours.
class BellamySkin {
  final String name;
  final int wool;
  final int ink;
  final int fleece;

  const BellamySkin({
    required this.name,
    required this.wool,
    required this.ink,
    required this.fleece,
  });
}

/// The sheep's classic outfit: cream wool and dark plum ink.
const BellamySkin kBellamyClassicSkin = BellamySkin(
  name: 'Classic',
  wool: 0xfffaeb,
  ink: 0x3b3047,
  fleece: 0xffffff,
);

/// The outfits the assistant can wear, in the order the skin option cycles.
const List<BellamySkin> kBellamySkins = [
  kBellamyClassicSkin,
  BellamySkin(name: 'Cocoa', wool: 0xc99a76, ink: 0x4a3228, fleece: 0xfff6ec),
  BellamySkin(name: 'Midnight', wool: 0x6b6280, ink: 0x241f31, fleece: 0xf0eef7),
];

/// The skin stored under [name], or the classic one when the name is unknown.
BellamySkin bellamySkinNamed(String? name) => kBellamySkins.firstWhere(
  (skin) => skin.name == name,
  orElse: () => kBellamyClassicSkin,
);

const int _blkClock = 1;
const int _blkSheep = 2;
const int _blkFace = 3;
const int _blkEars = 4;
const int _blkLegs = 5;
const int _blkFeet = 9;
const int _blkWool = 10;
const int _blkMarksBox = 31;
const int _blkMarks = 32;

const int _marks = 16;

const List<int> _woolAngle = [
  268, 293, 317, 341, 366, 414, 439, 463, 488, 0, 24, 49, 73, 98, 121, 171, //
  195, 219, 244, 390, 146,
];
const List<double> _woolRx = [
  5, 5, 5, 6, 7, 6, 5, 5, 5, 5, 5, 5, 6, 6, 7, 6, 5, 5, 5, 6, 6, //
];

const List<double> _hip = [-15, -10, 15, 10];
const List<double> _stand = [-17, -10, 15, 8];
const List<(int, double)> _kick = [
  (512, -8),
  (2048, -8),
  (1024, 8),
  (4096, 8),
];

/// The original's fixed-point product: a 16.16 sine or cosine times [b],
/// rounded the way the original rounds it.
int _fixed(double a, int b) {
  final scaled = (a * 65536.0).round();
  return (scaled * b + 32768) >> 16;
}

double _cos512(int k) => math.cos(math.pi * 2 * (k & 511) / 512);
double _sin512(int k) => math.sin(math.pi * 2 * (k & 511) / 512);

/// One mark of the sheep's face: the shader draws every mark with one loop
/// (`bellamy_sheep.glsl`). The code is `kind + 8 * join + 32 * paint`; a mark
/// with a negative radius keeps its place and is not drawn.
class _Mark {
  final int kind;
  final double ax;
  final double ay;
  final double bx;
  final double by;
  final double r;
  final int join;
  final int paint;
  final int colour;

  const _Mark({
    required this.kind,
    required this.ax,
    required this.ay,
    required this.bx,
    required this.by,
    required this.r,
    this.join = 0,
    this.paint = 1,
    this.colour = 0xffffff,
  });

  _Mark.circle(double x, double y, this.r)
    : kind = 1,
      ax = x,
      ay = y,
      bx = x,
      by = y,
      join = 0,
      paint = 1,
      colour = 0xffffff;

  _Mark.segment(this.ax, this.ay, this.bx, this.by, this.r)
    : kind = 2,
      join = 0,
      paint = 1,
      colour = 0xffffff;

  _Mark coloured(int colour) => _Mark(
    kind: kind,
    ax: ax,
    ay: ay,
    bx: bx,
    by: by,
    r: r,
    join: join,
    paint: paint,
    colour: colour,
  );

  _Mark off() => _Mark(
    kind: kind,
    ax: ax,
    ay: ay,
    bx: bx,
    by: by,
    r: -1,
    join: join,
    paint: paint,
    colour: colour,
  );

  bool get on => r >= 0;

  double get code => on ? (kind + 8 * join + 32 * paint).toDouble() : 0;

  double get reach {
    final base = switch (kind) {
      3 || 4 || 5 => math.max(bx, by) + r,
      6 => math.sqrt((bx - ax) * (bx - ax) + (by - ay) * (by - ay)) + r,
      _ => r,
    };
    return base + 1;
  }
}

/// Lay out the sheep's blocks for one pose of the character runtime, in the
/// outfit [skin] names: the body, the face's expressions, the ears, the legs,
/// the wool and the eyes, as the Bellamy scene's state does for the visualizer
/// (`sheep` and `marks` in `visualizer/src/scene/builtin_states/bellamy.rs`).
///
/// [tick] is the renderer's own count of the poses it has seen; the scene reads
/// its clock for the same purpose.
Float32List bellamySheepBlocks(
  CharacterFrameSignal pose, {
  int tick = 0,
  BellamySkin skin = kBellamyClassicSkin,
}) {
  final blocks = Float32List(kBellamySheepBlockFloats);
  void set(int block, double a, double b, double c, double d) {
    final at = block * 4;
    blocks[at] = a;
    blocks[at + 1] = b;
    blocks[at + 2] = c;
    blocks[at + 3] = d;
  }

  final x = pose.x;
  final y = pose.y;
  final hx = pose.hx;
  final hy = pose.hy;
  final flags = pose.flags;
  double flag(int bit) => flags & bit != 0 ? 1 : 0;

  set(_blkClock, tick.toDouble(), skin.wool.toDouble(), 0, 0);
  set(_blkSheep, x, y, hx, hy);
  set(_blkFace, flag(16), flag(256), skin.ink.toDouble(), 0);
  final ears = pose.ears;
  set(
    _blkEars,
    math.cos(ears[0]),
    math.sin(ears[0]),
    math.cos(ears[1]),
    math.sin(ears[1]),
  );

  final feet = List<double>.filled(4, 0);
  for (var leg = 0; leg < 4; leg++) {
    final topX = x + _hip[leg];
    final double kneeX;
    final double footX;
    final double footY;
    if (flags & _kick[leg].$1 != 0) {
      kneeX = topX + _kick[leg].$2;
      footX = kneeX;
      footY = y + 30;
    } else if (y < 0) {
      kneeX = topX;
      footX = topX;
      footY = y + 35;
    } else {
      footX = _stand[leg];
      footY = 35;
      kneeX = ((footX + topX) * 0.5).floorToDouble() - (y * 0.5).floorToDouble();
    }
    final topY = y + 15;
    final kneeY = ((footY + topY) * 0.5).floorToDouble();
    set(_blkLegs + leg, topX, kneeX, kneeY, footX);
    feet[leg] = footY;
  }
  set(_blkFeet, feet[0], feet[1], feet[2], feet[3]);

  for (var i = 0; i < _woolAngle.length; i++) {
    final a = (_woolAngle[i] + pose.spin) & 511;
    set(
      _blkWool + i,
      _fixed(_cos512(a), 30) + x,
      _fixed(_sin512(a), 15) + y,
      _woolRx[i],
      5,
    );
  }

  final headY = y + hy;
  double atX(double dx) => x + dx + hx;
  final marks = <_Mark>[];
  // Each eye: its white, its lid (while half shut), its pupil. A shut eye shows
  // none of the three, and a wide eye no lid.
  const eyes = [
    (1, 4, -30.0, -27.0, -35.0, -24.0),
    (2, 8, -40.0, -43.0, -45.5, -34.5),
  ];
  for (final (shut, wide, half, open, lidFrom, lidTo) in eyes) {
    final ex = flags & wide != 0 ? open : half;
    final white = _Mark.circle(
      atX(ex),
      headY - 4,
      flags & wide != 0 ? 8.5 : 5.6,
    ).coloured(skin.fleece);
    final lid = _Mark.segment(
      atX(lidFrom),
      headY - 6.5,
      atX(lidTo),
      headY - 6.5,
      0.65,
    ).coloured(skin.ink);
    final pupil = _Mark.circle(atX(ex + 0.3), headY - 3.6, 1.1).coloured(skin.ink);
    if (flags & shut != 0) {
      marks.addAll([white.off(), lid.off(), pupil.off()]);
    } else {
      marks.addAll([white, flags & wide != 0 ? lid.off() : lid, pupil]);
    }
  }
  while (marks.length < _marks) {
    marks.add(_Mark.circle(0, 0, 0).off());
  }

  var loX = double.maxFinite;
  var loY = double.maxFinite;
  var hiX = -double.maxFinite;
  var hiY = -double.maxFinite;
  for (var i = 0; i < _marks; i++) {
    final mark = marks[i];
    if (mark.on) {
      for (final (px, py) in [(mark.ax, mark.ay), (mark.bx, mark.by)]) {
        loX = math.min(loX, px - mark.reach);
        loY = math.min(loY, py - mark.reach);
        hiX = math.max(hiX, px + mark.reach);
        hiY = math.max(hiY, py + mark.reach);
      }
    }
    set(_blkMarks + 2 * i, mark.ax, mark.ay, mark.bx, mark.by);
    set(_blkMarks + 2 * i + 1, mark.r, 0, mark.code, mark.colour.toDouble());
  }
  if (loX > hiX) {
    loX = 0;
    loY = 0;
    hiX = 0;
    hiY = 0;
  }
  set(_blkMarksBox, loX, loY, hiX, hiY);
  return blocks;
}

/// The pose between two ticks of the character clock, as the scene slides its
/// blocks between ticks: the offsets, the ears and the wool's spin travel, the
/// expression flags and the state land with the newer tick.
CharacterFrameSignal lerpCharacterFrame(
  CharacterFrameSignal a,
  CharacterFrameSignal b,
  double t,
) {
  double mix(double from, double to) => from + (to - from) * t;
  return b.copyWith(
    x: mix(a.x, b.x),
    y: mix(a.y, b.y),
    hx: mix(a.hx, b.hx),
    hy: mix(a.hy, b.hy),
    spin: mix(a.spin.toDouble(), b.spin.toDouble()).round(),
    ears: [
      for (var i = 0; i < b.ears.length; i++)
        mix(i < a.ears.length ? a.ears[i] : b.ears[i], b.ears[i]),
    ],
  );
}