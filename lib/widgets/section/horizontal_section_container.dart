import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';

import '../tile_group/measure_title.dart';
import '_section_title_chrome.dart';

/// A section container that renders a large horizontal title behind and above
/// its [child] inside a [Stack], matching the Start screen and vertical
/// Settings group layout.
class HorizontalSectionContainer extends StatelessWidget {
  final String title;
  final Widget child;
  final VoidCallback? onTitleTap;
  final EdgeInsetsGeometry padding;
  final EdgeInsetsGeometry childPadding;
  final double titleOpacity;
  final double hoverOpacity;
  final Clip clipBehavior;
  final int? titleMaxLines;
  final TextOverflow? titleOverflow;
  final TextStyle? titleStyle;

  const HorizontalSectionContainer({
    super.key,
    required this.title,
    required this.child,
    this.onTitleTap,
    this.padding = defaultPadding,
    this.childPadding = defaultChildPadding,
    this.titleOpacity = defaultTitleOpacity,
    this.hoverOpacity = defaultHoverOpacity,
    this.clipBehavior = Clip.hardEdge,
    this.titleMaxLines,
    this.titleOverflow,
    this.titleStyle,
  });

  static const double defaultTitleOpacity = 0.5;
  static const double defaultHoverOpacity = 1.0;
  static const EdgeInsets defaultPadding = EdgeInsets.only(left: 36, right: 16);
  static const EdgeInsets defaultChildPadding =
      EdgeInsets.only(left: 16, top: 32);

  /// The width the container takes around a child that is [childWidth] wide.
  /// The title and the padded child share a [Stack].
  static double widthFor(
    BuildContext context,
    String title,
    double childWidth, {
    EdgeInsetsGeometry padding = defaultPadding,
    EdgeInsetsGeometry childPadding = defaultChildPadding,
    TextStyle? titleStyle,
  }) {
    final textDirection = Directionality.of(context);
    final resolvedPadding = padding.resolve(textDirection);
    final resolvedChildPadding = childPadding.resolve(textDirection);
    final startInset = textDirection == TextDirection.rtl
        ? resolvedChildPadding.right
        : resolvedChildPadding.left;
    final titleWidth = measureTitle(
      context,
      title,
      titleStyle ?? FluentTheme.of(context).typography.titleLarge,
    ).width;
    return max(titleWidth, startInset + childWidth) +
        resolvedPadding.horizontal;
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final effectiveStyle = titleStyle ?? theme.typography.titleLarge;

    return Padding(
      padding: padding,
      child: Stack(
        alignment: AlignmentDirectional.topStart,
        clipBehavior: clipBehavior,
        children: [
          SectionTitleChrome(
            semanticLabel: title,
            onTap: onTitleTap,
            titleOpacity: titleOpacity,
            hoverOpacity: hoverOpacity,
            builder: (context, opacity) => Text(
              title,
              style: resolveSectionTitleStyle(
                context,
                effectiveStyle,
                opacity,
              ),
              maxLines: titleMaxLines,
              overflow: titleOverflow,
            ),
          ),
          Padding(
            padding: childPadding,
            child: child,
          ),
        ],
      ),
    );
  }
}
