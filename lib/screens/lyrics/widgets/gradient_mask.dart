import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/gradient.dart';

/// Fades its child out to nothing over [percentage] of its height at each end,
/// by a mask that eases rather than ramps straight.
class GradientMask extends StatelessWidget {
  final Widget child;
  final double percentage;

  const GradientMask({
    super.key,
    required this.child,
    this.percentage = 30,
  }) : assert(percentage >= 0 && percentage <= 50);

  @override
  Widget build(BuildContext context) {
    return ShaderMask(
      shaderCallback: (Rect bounds) {
        return fadeThroughGradient(
          Colors.white,
          solidBegin: percentage / 100,
          solidEnd: (100 - percentage) / 100,
        ).createShader(bounds);
      },
      blendMode: BlendMode.dstIn,
      child: child,
    );
  }
}
