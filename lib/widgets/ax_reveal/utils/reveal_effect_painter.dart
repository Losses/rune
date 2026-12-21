import 'dart:ui' as ui;
import 'package:fluent_ui/fluent_ui.dart';

import 'reveal_config.dart';

class RevealEffectPainter extends CustomPainter {
  final Offset? mousePosition;
  final Offset? mouseDownPosition;
  final bool mouseReleased;
  final double logicFrame;
  final RevealConfig config;

  RevealEffectPainter({
    this.mousePosition,
    this.mouseDownPosition,
    this.mouseReleased = false,
    this.logicFrame = 0,
    this.config = const RevealConfig(),
  });

  @override
  void paint(Canvas canvas, Size size) {
    if (mousePosition == null) return;

    final drawHover =
        config.hoverLight &&
        mousePosition!.dx >= 0 &&
        mousePosition!.dx <= size.width &&
        mousePosition!.dy >= 0 &&
        mousePosition!.dy <= size.height;
    final drawBorder = config.borderWidth > 0 && config.diffuse;
    final drawPress =
        config.pressAnimation &&
        mouseDownPosition != null &&
        logicFrame < 1 &&
        logicFrame > 0;

    if (!drawHover && !drawBorder && !drawPress) return;

    final rrect = config.borderRadius
        .resolve(TextDirection.ltr)
        .toRRect(Offset.zero & size);

    if (drawHover) {
      _drawHoverLight(canvas, size, rrect);
    }

    if (drawBorder) {
      _drawBorderLight(canvas, size, rrect);
    }

    if (drawPress) {
      _drawPressAnimation(canvas, size, rrect);
    }
  }

  void _drawHoverLight(Canvas canvas, Size size, RRect rrect) {
    final radius = size.longestSide * config.hoverLightFillRadius;
    final gradient = ui.Gradient.radial(mousePosition!, radius, [
      config.hoverLightColor.withValues(alpha: config.opacity * 0.5),
      config.hoverLightColor.withValues(alpha: 0),
    ]);

    canvas.save();
    canvas.clipRRect(rrect);
    canvas.drawPaint(Paint()..shader = gradient);
    canvas.restore();
  }

  void _drawBorderLight(Canvas canvas, Size size, RRect rrect) {
    final radius = size.shortestSide * config.borderFillRadius;
    final gradient = ui.Gradient.radial(mousePosition!, radius, [
      config.borderColor.withValues(alpha: config.opacity),
      config.borderColor.withValues(alpha: 0),
    ]);

    canvas.save();
    canvas.clipRRect(rrect);
    canvas.drawRRect(
      rrect,
      Paint()
        ..shader = gradient
        ..style = PaintingStyle.stroke
        ..strokeWidth = config.borderWidth * 2,
    );
    canvas.restore();
  }

  void _drawPressAnimation(Canvas canvas, Size size, RRect rrect) {
    final position = mouseDownPosition;

    if (position == null) return;
    if (logicFrame == 0) return;

    final radius =
        config.pressAnimationFillMode ==
            AxRevealPressAnimationFillMode.constrained
        ? size.shortestSide
        : size.longestSide;

    final innerAlpha = (0.2 - logicFrame) * config.opacity;
    final outerAlpha = (0.1 - logicFrame * 0.07) * config.opacity;
    final outerBorder = (0.1 + logicFrame * 0.8).clamp(0.0, 1.0);

    final gradient = ui.Gradient.radial(
      position,
      radius,
      [
        config.pressAnimationColor.withValues(
          alpha: innerAlpha.clamp(0.0, 1.0),
        ),
        config.pressAnimationColor.withValues(
          alpha: outerAlpha.clamp(0.0, 1.0),
        ),
        config.pressAnimationColor.withValues(alpha: 0),
      ],
      [0, outerBorder * 0.55, outerBorder],
    );

    canvas.save();
    canvas.clipRRect(rrect);
    canvas.drawPaint(Paint()..shader = gradient);
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant RevealEffectPainter oldDelegate) {
    return mousePosition != oldDelegate.mousePosition ||
        mouseReleased != oldDelegate.mouseReleased ||
        mouseDownPosition != oldDelegate.mouseDownPosition ||
        logicFrame != oldDelegate.logicFrame;
  }
}
