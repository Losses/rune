import 'package:fluent_ui/fluent_ui.dart';

class FlipTextPositions {
  final BuildContext context;
  final Offset position;

  const FlipTextPositions({
    required this.context,
    required this.position,
  });
}

class FlipTextStyles {
  final String text;
  final double scale;
  final double? fontWeight;
  final Color? color;
  final List<Shadow>? shadows;
  final TextStyle textStyle;

  const FlipTextStyles({
    this.text = '',
    required this.scale,
    required this.fontWeight,
    required this.color,
    this.shadows,
    required this.textStyle,
  });
}
