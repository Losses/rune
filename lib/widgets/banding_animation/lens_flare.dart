import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';

/// Standalone additive lens-flare overlay rendered with [BlendMode.plus].
///
/// Renders directly on top of [child] without offscreen `AnimatedSampler`
/// capture or an extra frame ticker, and skips painting entirely when [alpha]
/// is zero.
class LensFlareEffect extends StatefulWidget {
  const LensFlareEffect({
    super.key,
    required this.flarePosition,
    required this.alpha,
    required this.child,
  });

  final Offset flarePosition;
  final double alpha;
  final Widget child;

  @override
  State<LensFlareEffect> createState() => _LensFlareEffectState();
}

class _LensFlareEffectState extends State<LensFlareEffect> {
  ui.FragmentShader? _fragmentShader;

  @override
  void initState() {
    super.initState();
    _loadShader();
  }

  Future<void> _loadShader() async {
    try {
      final program = await ui.FragmentProgram.fromAsset(
        'lib/shaders/lens_flare.frag',
      );
      final shader = program.fragmentShader();
      if (!mounted) {
        shader.dispose();
        return;
      }
      setState(() {
        _fragmentShader = shader;
      });
    } catch (_) {
      // Ignore shader load failure in unsupported environments.
    }
  }

  @override
  void dispose() {
    _fragmentShader?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final shader = _fragmentShader;
    if (shader == null || widget.alpha <= 0.001) {
      return widget.child;
    }

    return Stack(
      fit: StackFit.passthrough,
      children: [
        widget.child,
        Positioned.fill(
          child: IgnorePointer(
            child: CustomPaint(
              painter: _LensFlareOverlayPainter(
                shader: shader,
                flarePosition: widget.flarePosition,
                alpha: widget.alpha,
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _LensFlareOverlayPainter extends CustomPainter {
  const _LensFlareOverlayPainter({
    required this.shader,
    required this.flarePosition,
    required this.alpha,
  });

  static final Paint _paint = Paint()..blendMode = BlendMode.plus;

  final ui.FragmentShader shader;
  final Offset flarePosition;
  final double alpha;

  @override
  void paint(Canvas canvas, Size size) {
    if (alpha <= 0.001 || size.isEmpty) {
      return;
    }
    shader
      ..setFloat(0, size.width)
      ..setFloat(1, size.height)
      ..setFloat(2, alpha)
      ..setFloat(3, flarePosition.dx)
      ..setFloat(4, flarePosition.dy);

    _paint.shader = shader;
    canvas.drawRect(Offset.zero & size, _paint);
  }

  @override
  bool shouldRepaint(covariant _LensFlareOverlayPainter oldDelegate) {
    return oldDelegate.shader != shader ||
        oldDelegate.flarePosition != flarePosition ||
        oldDelegate.alpha != alpha;
  }
}
