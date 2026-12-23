import 'dart:math';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';

import './fancy_cover_config.dart';

class FancyCoverPainter extends CustomPainter {
  final List<String> texts;
  final List<FancyCoverConfig> configs;
  final Color color;

  FancyCoverPainter({
    required this.texts,
    required this.configs,
    required this.color,
  }) : assert(texts.length == configs.length);

  @override
  void paint(Canvas canvas, Size size) {
    for (int i = 0; i < texts.length; i++) {
      _drawText(canvas, size, texts[i], configs[i]);
    }
  }

  void _drawText(
    Canvas canvas,
    Size size,
    String text,
    FancyCoverConfig config,
  ) {
    final scaledFontSize = max((size.width / 256) * config.fontSize, 1.0);
    final scaledTextBoxWidth = config.textBoxWidth * size.width;

    final textStyle = TextStyle(
      color: color,
      fontSize: max(scaledFontSize, 1),
      fontWeight: config.fontWeight,
      height: 1,
    );

    final textSpan = TextSpan(
      text: config.toUpperCase ? text.toUpperCase() : text,
      style: textStyle,
    );

    final textPainter = TextPainter(
      text: textSpan,
      textDirection: TextDirection.ltr,
      textAlign: config.textAlign,
      textHeightBehavior:
          const TextHeightBehavior(applyHeightToFirstAscent: false),
    );

    textPainter.layout(
      minWidth: 0,
      maxWidth: scaledTextBoxWidth,
    );

    final xCenter = size.width * config.position.dx -
        textPainter.width / 2 -
        textPainter.width * config.transformOrigin.dx;
    final yCenter = size.height * config.position.dy -
        textPainter.height / 2 -
        textPainter.height * config.transformOrigin.dy;

    canvas.save();
    canvas.rotate(config.rotation * pi / 180);
    canvas.translate(xCenter, yCenter);
    canvas.translate(
      config.transformOrigin.dx * textPainter.width,
      config.transformOrigin.dy * textPainter.height,
    );
    canvas.translate(
      -config.transformOrigin.dx * textPainter.width,
      -config.transformOrigin.dy * textPainter.height,
    );

    textPainter.paint(canvas, Offset.zero);
    textPainter.dispose();
    canvas.restore();
  }

  @override
  bool shouldRepaint(FancyCoverPainter oldDelegate) =>
      !listEquals(texts, oldDelegate.texts) ||
      color != oldDelegate.color ||
      !listEquals(configs, oldDelegate.configs);
}
