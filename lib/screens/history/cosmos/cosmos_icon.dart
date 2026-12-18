import 'package:flutter/widgets.dart';

/// Stroke icons in the 24-unit coordinate system shared by the map HUD.
enum CosmosGlyph { previous, next, play, lens, compass }

/// Small line art drawn directly at the intended physical size.
class CosmosIcon extends StatelessWidget {
  const CosmosIcon(this.glyph, {super.key, required this.color, this.yaw});

  final CosmosGlyph glyph;
  final Color color;
  final ValueNotifier<double>? yaw;

  @override
  Widget build(BuildContext context) {
    final size = switch (glyph) {
      CosmosGlyph.play => 12.0,
      CosmosGlyph.compass || CosmosGlyph.lens => 16.0,
      CosmosGlyph.previous || CosmosGlyph.next => 15.0,
    };
    Widget icon = CustomPaint(
      painter: _GlyphPainter(glyph, color, yaw),
      size: Size.square(size),
    );
    if (glyph == CosmosGlyph.compass) icon = RepaintBoundary(child: icon);
    if ((glyph == CosmosGlyph.previous || glyph == CosmosGlyph.next) &&
        Directionality.of(context) == TextDirection.rtl) {
      icon = Transform.flip(flipX: true, child: icon);
    }
    return icon;
  }
}

class _GlyphPainter extends CustomPainter {
  _GlyphPainter(this.glyph, this.color, this.yaw) : super(repaint: yaw);
  final CosmosGlyph glyph;
  final Color color;
  final ValueNotifier<double>? yaw;

  @override
  void paint(Canvas canvas, Size size) {
    final pen = Paint()
      ..color = color
      ..strokeWidth = 1.7
      ..style = PaintingStyle.stroke;
    final path = Path();
    canvas.save();
    canvas.scale(size.width / 24);
    switch (glyph) {
      case CosmosGlyph.previous || CosmosGlyph.next:
        pen.strokeWidth = 2;
        final x = glyph == CosmosGlyph.previous ? 15.0 : 9.0;
        path
          ..moveTo(x, 6)
          ..lineTo(24 - x, 12)
          ..lineTo(x, 18);
      case CosmosGlyph.play:
        pen.style = PaintingStyle.fill;
        path
          ..moveTo(6, 4)
          ..lineTo(20, 12)
          ..lineTo(6, 20)
          ..close();
      case CosmosGlyph.lens:
        pen.strokeWidth = 1.6;
        path
          ..moveTo(12, 3)
          ..lineTo(3, 8)
          ..lineTo(12, 13)
          ..lineTo(21, 8)
          ..close()
          ..moveTo(3, 12)
          ..lineTo(12, 17)
          ..lineTo(21, 12)
          ..moveTo(3, 16)
          ..lineTo(12, 21)
          ..lineTo(21, 16);
      case CosmosGlyph.compass:
        canvas.translate(12, 12);
        canvas.drawCircle(Offset.zero, 8, pen..strokeWidth = 1.8);
        canvas.rotate(-(yaw?.value ?? .48));
        pen.style = PaintingStyle.fill;
        path
          ..moveTo(0, -6)
          ..lineTo(2.5, 0)
          ..lineTo(0, -1)
          ..lineTo(-2.5, 0)
          ..close();
    }
    canvas.drawPath(path, pen);
    canvas.restore();
  }

  @override
  bool shouldRepaint(_GlyphPainter oldDelegate) =>
      glyph != oldDelegate.glyph ||
      color != oldDelegate.color ||
      yaw != oldDelegate.yaw;
}
