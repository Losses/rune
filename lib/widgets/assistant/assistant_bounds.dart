import 'dart:math' as math;
import 'dart:ui';

import 'assistant_bellamy.dart';

/// How far the comic tail reaches below the speech box, in logical pixels.
const double kAssistantTailLength = 12;

/// The gap between the tail's tip and the top of the character's head.
const double kAssistantBubbleTipGap = 4;

/// The fixed size of the assistant overlay, in logical pixels. The window never
/// resizes: it is born large enough for the character plus the tallest bubble,
/// and stays transparent (and click-through) wherever nothing is drawn. Keeping
/// the surface size constant avoids the compositor rescaling the sheep while a
/// bubble opens or the window appears.
const Size kAssistantOverlaySize = Size(340, 360);

/// The content size of the assistant window, in logical pixels. The sheep's canvas
/// (see kBellamyCanvasWidth) is drawn into this box; the window itself is transparent
/// around it.
const Size kAssistantWindowSize = Size(240, 220);

/// Where the character and its bubble sit inside the fixed assistant window, in
/// logical pixels. The character keeps the bottom; the bubble's tail tip rests
/// just above the head, and [tailTipX] carries the head's x so the tail aims at
/// it.
class AssistantWindowLayout {
  final Size size;
  final Rect characterBox;
  final Rect? bubbleBox;
  final double tailTipX;

  const AssistantWindowLayout({
    required this.size,
    required this.characterBox,
    required this.tailTipX,
    this.bubbleBox,
  });
}

/// Lay out the fixed assistant window for the character alone, or with a bubble
/// of [bubbleSize] whose tail points at the head. [headInBox] finds the head in the
/// character's box. A bubble that is too tall for the room above the head comes
/// down over the character.
AssistantWindowLayout assistantWindowLayout({
  required Size characterSize,
  Size? bubbleSize,
  Offset Function(Rect box) headInBox = bellamyHeadInBox,
}) {
  const size = kAssistantOverlaySize;
  final characterBox = Rect.fromLTWH(
    (size.width - characterSize.width) / 2,
    size.height - characterSize.height,
    characterSize.width,
    characterSize.height,
  );
  final head = headInBox(characterBox);
  final bubbleBottom = head.dy - kAssistantBubbleTipGap - kAssistantTailLength;
  return AssistantWindowLayout(
    size: size,
    characterBox: characterBox,
    tailTipX: head.dx,
    bubbleBox: bubbleSize == null
        ? null
        : Rect.fromLTWH(
            (size.width - bubbleSize.width) / 2,
            math.max(0, bubbleBottom - bubbleSize.height),
            bubbleSize.width,
            bubbleSize.height,
          ),
  );
}

/// Shift [rect] to lie inside [area], keeping its size. A rect wider or taller
/// than the area keeps the area's left or top edge. The drag and the character's
/// own travels (MoveTo) all clamp through here.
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
