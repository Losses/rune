import 'dart:math' as math;
import 'dart:ui';

/// The gap between the bubble's tail and the character's box, in logical
/// pixels.
const double kAssistantBubbleGap = 14;

/// Where the character and its bubble sit inside the assistant window, in logical
/// pixels. The character keeps the bottom of the window; the bubble opens above
/// it, and the window grows to hold both.
class AssistantWindowLayout {
  final Size size;
  final Rect characterBox;
  final Rect? bubbleBox;

  const AssistantWindowLayout({
    required this.size,
    required this.characterBox,
    this.bubbleBox,
  });
}

/// Lay out the assistant window for the character alone, or with a bubble of
/// [bubbleSize] above it. Both boxes center horizontally; the character keeps
/// the bottom so it stands where it stood before the bubble opened.
AssistantWindowLayout assistantWindowLayout({
  required Size characterSize,
  Size? bubbleSize,
  double gap = kAssistantBubbleGap,
}) {
  final width = math.max(characterSize.width, bubbleSize?.width ?? 0);
  final height =
      characterSize.height +
      (bubbleSize == null ? 0 : bubbleSize.height + gap);
  return AssistantWindowLayout(
    size: Size(width, height),
    characterBox: Rect.fromLTWH(
      (width - characterSize.width) / 2,
      height - characterSize.height,
      characterSize.width,
      characterSize.height,
    ),
    bubbleBox: bubbleSize == null
        ? null
        : Rect.fromLTWH(
            (width - bubbleSize.width) / 2,
            0,
            bubbleSize.width,
            bubbleSize.height,
          ),
  );
}

/// Shift [rect] to lie inside [area], keeping its size. A rect wider or taller
/// than the area keeps the area's left or top edge. The drag, the bubble's
/// growth and the character's own travels (MoveTo) all clamp through here.
Rect clampRectToArea(Rect rect, Rect area) {
  double axis(double lo, double hi, double aLo, double aHi) {
    if (hi - lo >= aHi - aLo) return aLo - lo;
    if (lo < aLo) return aLo - lo;
    if (hi > aHi) return aHi - hi;
    return 0;
  }

  return rect.shift(
    Offset(
      axis(rect.left, rect.right, area.left, area.right),
      axis(rect.top, rect.bottom, area.top, area.bottom),
    ),
  );
}

/// The window origin, in native pixels, that keeps the character's center on
/// the screen where [oldLayout] put it while the window takes [newLayout].
Offset originForLayoutChange({
  required Offset oldOrigin,
  required AssistantWindowLayout oldLayout,
  required AssistantWindowLayout newLayout,
  required double scaleFactor,
}) {
  final center = oldOrigin + oldLayout.characterBox.center * scaleFactor;
  return center - newLayout.characterBox.center * scaleFactor;
}

/// The window origin, in native pixels, that puts the character's center at
/// [target] on the screen and keeps the whole window inside [area].
Offset originForCharacterTarget({
  required Offset target,
  required AssistantWindowLayout layout,
  required double scaleFactor,
  required Rect area,
}) {
  final origin = target - layout.characterBox.center * scaleFactor;
  final rect = origin & (layout.size * scaleFactor);
  return clampRectToArea(rect, area).topLeft;
}

/// The window origin, in native pixels, for a place the character runtime
/// carries on its frames. [place] is measured in logical pixels from
/// [restCenter], the screen point where the character rested when the window
/// opened (the runtime starts at (0, 0)). The whole window — the assistant and its
/// bubble — clamps inside [area], the same as the drag path.
Offset originForCommandPlace({
  required Offset restCenter,
  required Offset place,
  required AssistantWindowLayout layout,
  required double scaleFactor,
  required Rect area,
}) => originForCharacterTarget(
  target: (restCenter + place) * scaleFactor,
  layout: layout,
  scaleFactor: scaleFactor,
  area: area,
);