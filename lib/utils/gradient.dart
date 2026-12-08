import 'package:fluent_ui/fluent_ui.dart';

/// Where a fade is sampled along its length: `cubic-bezier(0.45, 0, 0.5, 0.5)`
/// sampled every twelfth, as a design tool writes it.
const List<double> fadeStops = <double>[
  0,
  0.1047,
  0.1956,
  0.2758,
  0.3481,
  0.4157,
  0.4813,
  0.5479,
  0.6185,
  0.6961,
  0.7836,
  0.8839,
  1,
];

/// How much of the colour is left at each of [fadeStops], from none of it to
/// all of it: the same curve, in opacity.
const List<double> fadeLevels = <double>[
  0,
  0.0101,
  0.0394,
  0.0859,
  0.1481,
  0.2242,
  0.3125,
  0.4112,
  0.5185,
  0.6328,
  0.7523,
  0.8753,
  1,
];

/// [color] through [fadeStops], its opacity from [from] to [to] of what the
/// colour already has, or the other way round for [reverse].
///
/// Flutter draws a gradient between two colours at a steady rate, so a colour
/// meeting a clear one greys out halfway and, over a large surface, shows its
/// steps. These stops thin it out the way a design tool does: slowly at first
/// and then quickly, so the fade reads as the colour leaving rather than as
/// two colours mixed.
List<Color> fadeRamp(
  Color color, {
  double from = 0,
  double to = 1,
  bool reverse = false,
}) {
  final ramp = [
    for (final level in fadeLevels)
      color.withValues(alpha: color.a * (from + (to - from) * level)),
  ];
  return reverse ? ramp.reversed.toList() : ramp;
}

/// [color] at [from] at [begin] and at [to] at [end], its opacity eased along
/// [fadeStops]. A colour leaving the page is `from: 1, to: 0`.
LinearGradient fadeGradient(
  Color color, {
  double from = 0,
  double to = 1,
  AlignmentGeometry begin = Alignment.topCenter,
  AlignmentGeometry end = Alignment.bottomCenter,
}) => LinearGradient(
  begin: begin,
  end: end,
  colors: fadeRamp(color, from: from, to: to),
  stops: fadeStops,
);

/// [color] at [solidBegin] to [solidEnd] of the way from [begin] to [end],
/// clear at both ends, its opacity eased along [fadeStops].
LinearGradient fadeThroughGradient(
  Color color, {
  double solidBegin = 0.5,
  double solidEnd = 0.5,
  AlignmentGeometry begin = Alignment.topCenter,
  AlignmentGeometry end = Alignment.bottomCenter,
}) => LinearGradient(
  begin: begin,
  end: end,
  colors: [
    ...fadeRamp(color),
    ...fadeRamp(color, reverse: true),
  ],
  stops: [
    for (final stop in fadeStops) solidBegin * stop,
    for (final stop in fadeStops) solidEnd + (1 - solidEnd) * stop,
  ],
);

/// [color] at [from] at [center] and at [to] at the edge, its opacity eased
/// along [fadeStops]. A scrim that darkens the edges of the page is
/// `from: 0, to: 1`; a light shining from a point is `from: 1, to: 0`.
RadialGradient fadeRadialGradient(
  Color color, {
  double from = 1,
  double to = 0,
  double radius = 0.5,
  AlignmentGeometry center = Alignment.center,
}) => RadialGradient(
  center: center,
  radius: radius,
  colors: fadeRamp(color, from: from, to: to),
  stops: fadeStops,
);
