import 'dart:math';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';

import './fancy_cover_config.dart';

class _TextPainterCacheKey {
  final String text;
  final int colorValue;
  final double fontSize;
  final FontWeight? fontWeight;
  final TextAlign textAlign;
  final double maxWidth;

  const _TextPainterCacheKey({
    required this.text,
    required this.colorValue,
    required this.fontSize,
    required this.fontWeight,
    required this.textAlign,
    required this.maxWidth,
  });

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is _TextPainterCacheKey &&
          runtimeType == other.runtimeType &&
          text == other.text &&
          colorValue == other.colorValue &&
          fontSize == other.fontSize &&
          fontWeight == other.fontWeight &&
          textAlign == other.textAlign &&
          maxWidth == other.maxWidth;

  @override
  int get hashCode => Object.hash(
        text,
        colorValue,
        fontSize,
        fontWeight,
        textAlign,
        maxWidth,
      );
}

class FancyCoverPainter extends CustomPainter {
  static const int maxCachedTextPainters = 128;

  // Dart's default Map is a LinkedHashMap that preserves insertion order,
  // allowing O(1) LRU promotion and eviction.
  static final Map<_TextPainterCacheKey, TextPainter> _textPainterCache = {};

  @visibleForTesting
  static int get cachedTextPainterCount => _textPainterCache.length;

  @visibleForTesting
  static void clearTextPainterCache() {
    for (final painter in _textPainterCache.values) {
      painter.dispose();
    }
    _textPainterCache.clear();
  }

  static TextPainter _getOrCreateTextPainter({
    required String text,
    required Color color,
    required double fontSize,
    required FontWeight? fontWeight,
    required TextAlign textAlign,
    required double maxWidth,
  }) {
    final key = _TextPainterCacheKey(
      text: text,
      colorValue: color.toARGB32(),
      fontSize: fontSize,
      fontWeight: fontWeight,
      textAlign: textAlign,
      maxWidth: maxWidth,
    );

    final cached = _textPainterCache.remove(key);
    if (cached != null) {
      _textPainterCache[key] = cached;
      return cached;
    }

    final textPainter = TextPainter(
      text: TextSpan(
        text: text,
        style: TextStyle(
          color: color,
          fontSize: fontSize,
          fontWeight: fontWeight,
          height: 1,
        ),
      ),
      textDirection: TextDirection.ltr,
      textAlign: textAlign,
      textHeightBehavior:
          const TextHeightBehavior(applyHeightToFirstAscent: false),
    );

    textPainter.layout(
      minWidth: 0,
      maxWidth: maxWidth,
    );

    _textPainterCache[key] = textPainter;
    while (_textPainterCache.length > maxCachedTextPainters) {
      final oldestKey = _textPainterCache.keys.first;
      _textPainterCache.remove(oldestKey)?.dispose();
    }

    return textPainter;
  }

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
    final displayText = config.toUpperCase ? text.toUpperCase() : text;

    final textPainter = _getOrCreateTextPainter(
      text: displayText,
      color: color,
      fontSize: max(scaledFontSize, 1),
      fontWeight: config.fontWeight,
      textAlign: config.textAlign,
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
    canvas.restore();
  }

  @override
  bool shouldRepaint(FancyCoverPainter oldDelegate) =>
      !listEquals(texts, oldDelegate.texts) ||
      color != oldDelegate.color ||
      !listEquals(configs, oldDelegate.configs);
}
