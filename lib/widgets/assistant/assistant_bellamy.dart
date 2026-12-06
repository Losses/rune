import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui';

import '../../bindings/bindings.dart';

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

/// Crest spike override bits set by `BellamyDriver` during `Wink` (`pose == 7`)
/// so the pink and punk outfits flash all three spikes in random order instead
/// of only lighting the right spike from `flags & 8`.
const int _crestOverrideFlag = 1 << 13;
const int _crestRightFlag = 1 << 14;
const int _crestLeftFlag = 1 << 15;
const int _crestMidFlag = 1 << 16;

/// The crest of the pink and the punk outfits turns yellow on shock (both eyes
/// wide), or flashes each of its 3 spikes once in random order during `Wink`.
(bool, bool, bool) _crestLit(int flags) {
  if (flags & 4 != 0 && flags & 8 != 0) {
    return (true, true, true);
  }
  if (flags & _crestOverrideFlag != 0) {
    return (
      flags & _crestRightFlag != 0,
      flags & _crestLeftFlag != 0,
      flags & _crestMidFlag != 0,
    );
  }
  return (flags & 8 != 0, flags & 4 != 0, false);
}

/// The style's ink: the dark of the sheep's head, its lids and pupils
/// (`INK` in `visualizer/src/scene/builtin_states/bellamy.rs`).
const int _ink = 0x3b3047;

/// The white of the sheep's eyes (`WHITE` in bellamy.rs).
const int _white = 0xffffff;

/// The yellow the crest turns where an eye is wide (`YELLOW` in bellamy.rs).
const int _yellow = 0xffff00;

/// One outfit of the sheep, as the scene's skin parameter names it
/// (`visualizer/scenes/bellamy/scene.toml`). The [id] picks the outfit's marks
/// (glasses, crest, earring, hat, bow or badge), its boots and its colours; the
/// blocks carry all of these to the shader, so switching a skin redraws the
/// same poses in the scene's own outfit.
class BellamySkin {
  final String name;
  final int id;

  const BellamySkin({required this.name, required this.id});

  /// The wool's colour (`blocks::CLOCK`'s second lane in bellamy.rs).
  int get wool => switch (id) {
    3 => 0xff70ed,
    6 => 0xff80ff,
    _ => 0xfffaeb,
  };

  /// The ink of the lids and pupils; the scene keeps it in every outfit.
  int get ink => _ink;

  /// The white of the eyes; the scene keeps it in every outfit.
  int get fleece => _white;

  /// The crest's and the earring's accent colour (`accent` in `marks`).
  int get accent => switch (id) {
    3 => 0xff70ed,
    6 => 0xff0080,
    7 => 0x804000,
    _ => _ink,
  };

  /// The colour of the lower legs: the punk's and the cowboy's boots, else ink.
  int get boot => switch (id) {
    6 => 0xff0080,
    7 => 0x804000,
    _ => _ink,
  };

  /// Whether the outfit wears spurred boots (the punk and the cowboy).
  bool get boots => id == 6 || id == 7;
}

/// The sheep's classic outfit: cream wool and dark plum ink.
const BellamySkin kBellamyClassicSkin = BellamySkin(name: 'Classic', id: 0);

/// The outfits the assistant can wear, in the order the skin option cycles:
/// the scene's skin ids 0..7.
const List<BellamySkin> kBellamySkins = [
  kBellamyClassicSkin,
  BellamySkin(name: 'Pink bow', id: 1),
  BellamySkin(name: 'Top hat', id: 2),
  BellamySkin(name: 'Pink with sunglasses', id: 3),
  BellamySkin(name: 'Red cap', id: 4),
  BellamySkin(name: 'Peace badge', id: 5),
  BellamySkin(name: 'Punk', id: 6),
  BellamySkin(name: 'Cowboy', id: 7),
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

double _cos512(int k) => math.cos(math.pi * 2 * (k & 511) / 512);
double _sin512(int k) => math.sin(math.pi * 2 * (k & 511) / 512);

/// The point that the shader's turn about [pivot] by [angle] (`bTurn`) takes to
/// [p] (`unturn` in bellamy.rs).
(double, double) _unturn(
  (double, double) p,
  (double, double) pivot,
  double angle,
) {
  final c = math.cos(angle);
  final s = math.sin(angle);
  final dx = p.$1 - pivot.$1;
  final dy = p.$2 - pivot.$2;
  return (pivot.$1 + dx * c - dy * s, pivot.$2 + dx * s + dy * c);
}

/// How a mark joins the shape made so far (`Join` in bellamy.rs): it begins a
/// shape, unions with it, cuts it away, or keeps only where both are.
const int _joinStart = 0;
const int _joinUnion = 1;
const int _joinCut = 2;
const int _joinWithin = 3;

/// Whether the shape is drawn after this mark, and how (`Paint` in bellamy.rs):
/// not yet, a flat colour, or a flat colour with the style's grain at its rim.
const int _paintLater = 0;
const int _paintFlat = 1;
const int _paintGrain = 2;

/// One mark of the sheep's face or outfit: the shader draws every mark with one
/// loop (`bellamy_sheep.glsl`). The kind is 1 circle, 2 segment, 3 box,
/// 4 ellipse above its cut, 5 ellipse below its cut, 6 triangle (`MarkKind` in
/// bellamy.rs). The code is `kind + 8 * join + 32 * paint`; a mark with a
/// negative radius keeps its place and is not drawn.
class _Mark {
  final int kind;
  final double ax;
  final double ay;
  final double bx;
  final double by;
  final double r;

  /// The line the shape is cut at (the ellipse kinds).
  final double cut;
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
    this.cut = 0,
    this.join = _joinStart,
    this.paint = _paintFlat,
    this.colour = _white,
  });

  _Mark.circle(double x, double y, this.r)
    : kind = 1,
      ax = x,
      ay = y,
      bx = x,
      by = y,
      cut = 0,
      join = _joinStart,
      paint = _paintFlat,
      colour = _white;

  _Mark.segment(this.ax, this.ay, this.bx, this.by, this.r)
    : kind = 2,
      cut = 0,
      join = _joinStart,
      paint = _paintFlat,
      colour = _white;

  _Mark coloured(int colour) => _Mark(
    kind: kind,
    ax: ax,
    ay: ay,
    bx: bx,
    by: by,
    r: r,
    cut: cut,
    join: join,
    paint: paint,
    colour: colour,
  );

  _Mark joined(int join, int paint) => _Mark(
    kind: kind,
    ax: ax,
    ay: ay,
    bx: bx,
    by: by,
    r: r,
    cut: cut,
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
    cut: cut,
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
  // The sheep cannot stick its tongue out and grin at once; the grin wins.
  // The punk and the cowboy wear spurred boots in their colour.
  final grin = flag(256);
  final tongue = grin > 0.5 ? 0.0 : flag(16);
  set(
    _blkFace,
    tongue,
    grin,
    skin.boot.toDouble(),
    skin.boots ? 1 : 0,
  );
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
      30.0 * _cos512(a) + x,
      15.0 * _sin512(a) + y,
      _woolRx[i],
      5,
    );
  }

  final headX = x - 35 + hx;
  final headY = y + hy;
  double atX(double dx) => x + dx + hx;
  final marks = <_Mark>[];
  final none = _Mark.circle(0, 0, 0);
  _Mark segment((double, double) a, (double, double) b, double r) =>
      _Mark.segment(a.$1, a.$2, b.$1, b.$2, r);

  // The eyes always take six marks, so that a mark moves between ticks as the
  // same mark: the outfit's glasses, or each eye's white, lid and pupil.
  switch (skin.id) {
    case 3:
      // Sunglasses: two flat-topped lenses and their bar.
      _Mark lens(double dx) => _Mark(
        kind: 5,
        ax: atX(dx),
        ay: headY - 4,
        bx: 5.8,
        by: 5.8,
        r: 0,
        cut: headY - 6.2,
      );
      const grey = 0x858a94;
      marks.add(lens(-30).joined(_joinStart, _paintLater));
      marks.add(lens(-40).joined(_joinUnion, _paintFlat).coloured(grey));
      marks.add(
        _Mark.segment(atX(-46), headY - 6.2, atX(-22), headY - 6.2, 0.65)
            .coloured(grey),
      );
      marks.addAll([none.off(), none.off(), none.off()]);
    case 5:
      // Round glasses: two rims and their bar.
      const grey = 0xcccccc;
      marks.add(
        _Mark.circle(atX(-30), headY - 4, 4.8).joined(_joinStart, _paintLater),
      );
      marks.add(
        _Mark.circle(atX(-40), headY - 4, 4.8)
            .joined(_joinUnion, _paintFlat)
            .coloured(grey),
      );
      marks.add(
        _Mark.segment(atX(-46), headY - 6, atX(-22), headY - 6, 0.55)
            .coloured(grey),
      );
      marks.addAll([none.off(), none.off(), none.off()]);
    default:
      // Each eye: its white, its lid (while half shut), its pupil. A shut eye
      // shows none of the three, and a wide eye no lid.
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
        final pupil = _Mark.circle(
          atX(ex + 0.3),
          headY - 3.6,
          1.1,
        ).coloured(skin.ink);
        if (flags & shut != 0) {
          marks.addAll([white.off(), lid.off(), pupil.off()]);
        } else {
          marks.addAll([white, flags & wide != 0 ? lid.off() : lid, pupil]);
        }
      }
  }

  // The crest of the pink and the punk outfits turns yellow on shock (both
  // eyes wide), or flashes each of its 3 spikes in random order during Wink.
  if (skin.id == 3 || skin.id == 6) {
    final base = (headX + 1.0, headY - 12.0);
    (double, double) plus(double dx, double dy) =>
        (base.$1 + dx, base.$2 + dy);
    final (rightLit, leftLit, midLit) = _crestLit(flags);
    final right = rightLit ? _yellow : skin.accent;
    final left = leftLit ? _yellow : skin.accent;
    final middle = midLit ? _yellow : skin.accent;
    marks.add(segment(base, plus(4, -10), 0.75).coloured(right));
    marks.add(segment(base, plus(-3, -12), 0.75).coloured(left));
    marks.add(segment(base, plus(1, -16), 0.75).coloured(middle));
    if (skin.id == 6) {
      marks.add(segment(plus(4, -10), plus(8, -6), 0.75).coloured(right));
      marks.add(segment(plus(-3, -12), plus(-6, -7), 0.75).coloured(left));
    }
    // The earring hangs from the left ear and swings back by a third of its
    // turn. Its two bars are turned back into the canvas through the ear's
    // turn and its own.
    final ear = pose.ears[1];
    final earPivot = (headX - 3.5, headY - 11.2);
    final attach = (headX - 18.8, headY - 7.5);
    final swing = -ear / 1.05 * 0.35;
    (double, double) place((double, double) p) =>
        _unturn(_unturn(p, attach, swing), earPivot, ear);
    const gold = 0xffeb0d;
    (double, double) rel(double dx, double dy) =>
        place((attach.$1 + dx, attach.$2 + dy));
    marks.add(
      segment(rel(0, 0), rel(0, 5.8), 0.85).joined(_joinStart, _paintLater),
    );
    marks.add(
      segment(rel(-1.2, 5.5), rel(1.5, 5.5), 0.85)
          .joined(_joinUnion, _paintFlat)
          .coloured(gold),
    );
  }

  // The hat, the bow or the badge.
  final crown = x - 34 + hx;
  final flip = flags & 128 != 0;
  switch (skin.id) {
    case 1:
      // The bow turns on the flip flag every other two ticks.
      final c = (crown, headY - 16.0);
      final turned = flip && (tick & 2) == 0;
      final wings = turned
          ? [(c.$1, c.$2 - 9.0), (c.$1, c.$2 + 9.0)]
          : [(c.$1 - 9.0, c.$2), (c.$1 + 9.0, c.$2)];
      _Mark bow((double, double) b) =>
          _Mark(kind: 6, ax: c.$1, ay: c.$2, bx: b.$1, by: b.$2, r: 3);
      marks.add(bow(wings[0]).joined(_joinStart, _paintLater));
      marks.add(bow(wings[1]).joined(_joinUnion, _paintLater));
      marks.add(
        _Mark.circle(c.$1, c.$2, 2.2)
            .joined(_joinUnion, _paintGrain)
            .coloured(0xff99a8),
      );
    case 2:
      // The top hat: its crown, its brim and its red band.
      _Mark hat(double cy, double halfX, double halfY) => _Mark(
        kind: 3,
        ax: crown,
        ay: headY + cy,
        bx: halfX,
        by: halfY,
        r: 0,
      );
      marks.add(hat(-23, 8.5, 9).joined(_joinStart, _paintLater));
      marks.add(
        hat(-13.5, 17, 1.2).joined(_joinUnion, _paintFlat).coloured(skin.ink),
      );
      marks.add(hat(-15.8, 8.5, 1.25).coloured(0xe03d33));
    case 4:
      // The red cap: its dome and a visor that turns with the flip flag.
      final dome = _Mark(
        kind: 4,
        ax: atX(-33.5),
        ay: headY - 13,
        bx: 11.2,
        by: 7.5,
        r: 0,
        cut: headY - 12.2,
      );
      final visor = flip
          ? _Mark.segment(atX(-30), headY - 13.2, atX(-13.5), headY - 11, 1.4)
          : _Mark.segment(atX(-37), headY - 13.2, atX(-53.5), headY - 11, 1.4);
      marks.add(dome.joined(_joinStart, _paintLater));
      marks.add(visor.joined(_joinUnion, _paintGrain).coloured(0xf02929));
    case 5:
      // The peace badge on the body.
      final c = (x + 20.0, y - 3.0);
      (double, double) plus(double dx, double dy) => (c.$1 + dx, c.$2 + dy);
      marks.add(_Mark.circle(c.$1, c.$2, 5.6));
      marks.add(
        segment(plus(0, -5.2), plus(0, 5.2), 0.65)
            .joined(_joinStart, _paintLater),
      );
      marks.add(
        segment(plus(0, -1), plus(3.8, 3.5), 0.65)
            .joined(_joinUnion, _paintLater),
      );
      marks.add(
        segment(plus(0, -1), plus(-3.8, 3.5), 0.65)
            .joined(_joinUnion, _paintFlat)
            .coloured(skin.ink),
      );
    case 7:
      // The cowboy hat: its dented dome, its brim that tips with the flip
      // flag, and its band.
      final c = (crown, headY - 13.0);
      final dome = _Mark(
        kind: 4,
        ax: c.$1,
        ay: c.$2,
        bx: 11.2,
        by: 14.5,
        r: 0,
        cut: headY - 12.5,
      );
      final dent = _Mark.circle(crown, headY - 28, 2.8);
      final tip = flip ? 3.0 : -3.0;
      _Mark brim(double from, double to, double rise) => _Mark.segment(
        crown + from,
        c.$2 - 0.5,
        crown + to,
        c.$2 - 0.5 + rise,
        1.3,
      );
      const brown = 0x8c470a;
      marks.add(dome.joined(_joinStart, _paintLater));
      marks.add(dent.joined(_joinCut, _paintLater));
      marks.add(brim(-10, -25, tip).joined(_joinUnion, _paintLater));
      marks.add(brim(10, 25, tip).joined(_joinUnion, _paintLater));
      marks.add(
        brim(-10.5, 10.5, 0).joined(_joinUnion, _paintGrain).coloured(brown),
      );
      // The band stays within the dome.
      marks.add(
        _Mark.segment(crown - 10.5, headY - 14.8, crown + 10.5, headY - 14.8, 0.8)
            .joined(_joinStart, _paintLater),
      );
      marks.add(
        _Mark.segment(crown - 4.5, headY - 24, crown - 6.5, headY - 20, 0.75)
            .joined(_joinUnion, _paintLater),
      );
      marks.add(dome.joined(_joinWithin, _paintLater));
      marks.add(dent.joined(_joinCut, _paintFlat).coloured(0x522400));
  }
  assert(marks.length <= _marks, '${marks.length} marks');
  while (marks.length < _marks) {
    marks.add(none.off());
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
    set(_blkMarks + 2 * i + 1, mark.r, mark.cut, mark.code, mark.colour.toDouble());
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