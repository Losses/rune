import 'package:flutter/widgets.dart';

/// A deterministic square sleeve for items without catalog art. Both the
/// tile and drawer use the same 100-unit composition and UTF-16 name seed.
class HistorySleeve extends CustomPainter {
  const HistorySleeve(this.seed);

  final String seed;

  static const _palettes = [
    [0xff0e1f29, 0xff194a5e, 0xff00bcf2, 0xffe5eef2],
    [0xff211412, 0xff6e2b1e, 0xffd96b38, 0xfff2dfce],
    [0xff1b1810, 0xff5e4b1e, 0xffe3a82b, 0xfff4edd8],
    [0xff101a17, 0xff1e5445, 0xff00b294, 0xffd7ece6],
    [0xff181822, 0xff353b6b, 0xff6e85d6, 0xffe4e7f5],
    [0xff211116, 0xff691d30, 0xffd93b58, 0xfff4dce1],
    [0xff171a14, 0xff404d2f, 0xff8da35e, 0xffeaefe0],
    [0xff1a1918, 0xff45423e, 0xff9e9689, 0xfff0ede8],
    [0xff121b24, 0xff264666, 0xff5ba4cf, 0xffe2edf5],
    [0xff221914, 0xff634332, 0xffc78a5b, 0xfff5e7dc],
  ];

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    int hash = 2166136261;
    for (final unit in seed.codeUnits) {
      hash = ((hash ^ unit) * 16777619).toSigned(32);
    }
    final [bg, first, second, light] = _palettes[hash.abs() % _palettes.length];
    // Mulberry32 is defined in terms of unsigned shifts and 32-bit products.
    double next() {
      hash = (hash + 0x6d2b79f5).toUnsigned(32);
      var n = ((hash ^ (hash >> 15)) * (hash | 1)).toUnsigned(32);
      n = ((n + ((n ^ (n >> 7)) * (n | 61))) ^ n).toUnsigned(32);
      return (n ^ (n >> 14)) / 4294967296;
    }

    double jitter(int n) => (next() * n).roundToDouble();
    canvas.save();
    canvas.clipRect(Offset.zero & size);
    canvas.scale(size.width / 100, size.height / 100);
    final paint = Paint();
    Paint fill(int color, [double opacity = 1]) =>
        paint..color = Color(color).withValues(alpha: opacity);
    void rect(double x, double y, double w, double h, int c, [double a = 1]) =>
        canvas.drawRect(Rect.fromLTWH(x, y, w, h), fill(c, a));
    void dot(double x, double y, double radius, int c, [double a = 1]) =>
        canvas.drawCircle(Offset(x, y), radius, fill(c, a));

    rect(0, 0, 100, 100, bg);
    switch ((next() * 8).floor()) {
      case 0:
        final x = 32 + jitter(36);
        final y = 32 + jitter(36);
        dot(x, y, 42, first);
        dot(x, y, 26, second);
        dot(x, y, 10, bg);
        rect(0, 68 + jitter(14), 100, 7, light, .88);
      case 1:
        rect(0, 0, 56, 100, first);
        final arc = Path()
          ..moveTo(56, 100)
          ..lineTo(56, 26)
          ..arcToPoint(
            const Offset(100, 100),
            radius: const Radius.circular(74),
          )
          ..close();
        canvas.drawPath(arc, fill(second));
        dot(28, 34, 14, light, .92);
        rect(0, 72, 100, 5, bg, .8);
      case 2:
        final y = 46 + jitter(16);
        rect(0, 0, 100, y, first);
        dot(34 + jitter(32), y, 22, second);
        rect(0, y, 100, 100 - y, bg);
        rect(0, y + 8, 100, 3, light, .55);
        rect(0, y + 17, 100, 2, light, .35);
      case 3:
        final colors = [first, second, bg, light];
        for (int x = 0; x < 4; x++) {
          for (int y = 0; y < 4; y++) {
            final pick = (x + y + (next() * 3).floor()) % 4;
            rect(
              x * 25.0,
              y * 25.0,
              25,
              25,
              colors[pick],
              pick == 3 ? .85 : .94,
            );
          }
        }
      case 4:
        canvas.drawPath(
          Path()
            ..moveTo(0, 0)
            ..lineTo(100, 0)
            ..lineTo(0, 100)
            ..close(),
          fill(first),
        );
        canvas.drawPath(
          Path()
            ..moveTo(100, 0)
            ..lineTo(100, 100)
            ..lineTo(32, 100)
            ..close(),
          fill(second, .9),
        );
        dot(64, 36, 17, light, .9);
        canvas.drawLine(
          const Offset(0, 100),
          const Offset(100, 0),
          fill(bg)..strokeWidth = 4,
        );
      case 5:
        rect(10, 0, 18, 100, first);
        rect(34, 0, 10, 100, second);
        rect(52, 0, 28, 100, first, .72);
        dot(52, 54, 21, light, .9);
        rect(0, 20, 100, 4, bg, .75);
      case 6:
        rect(0, 0, 100, 100, first, .55);
        for (final (y, amp, c) in [
          (32.0, 18, first),
          (54.0, 18, second),
          (76.0, 16, bg),
        ]) {
          final wave = Path()
            ..moveTo(0, y)
            ..quadraticBezierTo(25, y - amp, 50, y)
            ..quadraticBezierTo(75, y + amp, 100, y)
            ..lineTo(100, 100)
            ..lineTo(0, 100)
            ..close();
          canvas.drawPath(wave, fill(c));
        }
        dot(74, 24, 9, light);
      default:
        rect(14, 14, 72, 72, first);
        rect(30, 30, 40, 40, second);
        rect(46, 0, 8, 100, bg, .75);
        rect(0, 46, 100, 8, light, .88);
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(HistorySleeve oldDelegate) => seed != oldDelegate.seed;
}
