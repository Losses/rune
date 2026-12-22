import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/responsive_providers.dart';

const fontWeight = FontWeight.w600;

class SimpleLyricSection extends StatelessWidget {
  final LyricContentLineSection section;
  final bool isPassed;

  /// Optional precomputed font size hoisted from the parent [LyricLine] to
  /// avoid querying [ResponsiveProvider] for every word/section.
  final double? fontSize;

  const SimpleLyricSection({
    super.key,
    required this.section,
    required this.isPassed,
    this.fontSize,
  });

  @override
  Widget build(BuildContext context) {
    return _LyricText(
      content: section.content,
      fontSize: fontSize,
      alpha: isPassed ? 255 : 160,
    );
  }
}

class _LyricText extends StatelessWidget {
  final String content;
  final double? fontSize;
  final int alpha;

  const _LyricText({
    required this.content,
    required this.fontSize,
    required this.alpha,
  });

  @override
  Widget build(BuildContext context) {
    final resolvedFontSize =
        fontSize ??
        (Provider.of<ResponsiveProvider>(context).smallerOrEqualTo(
              DeviceType.zune,
              false,
            )
            ? 24.0
            : 32.0);

    return Text(
      content,
      style: TextStyle(
        fontSize: resolvedFontSize,
        fontWeight: fontWeight,
        color: Colors.white.withAlpha(alpha),
      ),
    );
  }
}
