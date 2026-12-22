import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/gradient.dart';

/// Fades its child out to nothing over [percentage] of its height at each end,
/// by a mask that eases rather than ramps straight.
class GradientMask extends StatefulWidget {
  final Widget child;
  final double percentage;

  const GradientMask({
    super.key,
    required this.child,
    this.percentage = 30,
  }) : assert(percentage >= 0 && percentage <= 50);

  @override
  State<GradientMask> createState() => _GradientMaskState();
}

class _GradientMaskState extends State<GradientMask> {
  Rect? _cachedBounds;
  Shader? _cachedShader;
  double? _cachedPercentage;

  @override
  void didUpdateWidget(GradientMask oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.percentage != widget.percentage) {
      _cachedBounds = null;
      _cachedShader = null;
      _cachedPercentage = null;
    }
  }

  Shader _getShader(Rect bounds) {
    final cachedShader = _cachedShader;
    if (cachedShader != null &&
        _cachedBounds == bounds &&
        _cachedPercentage == widget.percentage) {
      return cachedShader;
    }
    final shader = fadeThroughGradient(
      Colors.white,
      solidBegin: widget.percentage / 100,
      solidEnd: (100 - widget.percentage) / 100,
    ).createShader(bounds);
    _cachedBounds = bounds;
    _cachedShader = shader;
    _cachedPercentage = widget.percentage;
    return shader;
  }

  @override
  Widget build(BuildContext context) {
    return ShaderMask(
      shaderCallback: _getShader,
      blendMode: BlendMode.dstIn,
      child: widget.child,
    );
  }
}
