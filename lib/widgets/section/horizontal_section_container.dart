import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';

import '../tile_group/measure_title.dart';

/// A section container that renders a large horizontal title behind and above
/// its [child] inside a [Stack], matching the Start screen and vertical
/// Settings group layout.
class HorizontalSectionContainer extends StatefulWidget {
  final String title;
  final Widget child;
  final VoidCallback? onTitleTap;
  final EdgeInsets padding;
  final EdgeInsets childPadding;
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
    this.titleOpacity = 0.5,
    this.hoverOpacity = 1.0,
    this.clipBehavior = Clip.hardEdge,
    this.titleMaxLines,
    this.titleOverflow,
    this.titleStyle,
  });

  static const EdgeInsets defaultPadding = EdgeInsets.only(left: 36, right: 16);
  static const EdgeInsets defaultChildPadding =
      EdgeInsets.only(left: 16, top: 32);

  /// The width the container takes around a child that is [childWidth] wide.
  /// The title and the padded child share a [Stack].
  static double widthFor(
    BuildContext context,
    String title,
    double childWidth, {
    EdgeInsets padding = defaultPadding,
    EdgeInsets childPadding = defaultChildPadding,
    TextStyle? titleStyle,
  }) {
    final titleWidth = measureTitle(
      context,
      title,
      titleStyle ?? FluentTheme.of(context).typography.titleLarge,
    ).width;
    return max(titleWidth, childPadding.left + childWidth) + padding.horizontal;
  }

  @override
  State<HorizontalSectionContainer> createState() =>
      _HorizontalSectionContainerState();
}

class _HorizontalSectionContainerState
    extends State<HorizontalSectionContainer> {
  bool _isHovered = false;

  @override
  void didUpdateWidget(covariant HorizontalSectionContainer oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.onTitleTap == null && _isHovered) {
      _isHovered = false;
    }
  }

  void _setHovered(bool hovered) {
    if (_isHovered == hovered) return;
    setState(() {
      _isHovered = hovered;
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final effectiveStyle = widget.titleStyle ?? theme.typography.titleLarge;
    final titleText = Text(
      widget.title,
      style: effectiveStyle,
      maxLines: widget.titleMaxLines,
      overflow: widget.titleOverflow,
    );

    // The title is not focusable, since its main purpose is for decoration.
    // Navigation entries should provide keyboard-accessible equivalents for
    // onTitleTap on the same screen.
    final Widget titleWidget;
    if (widget.onTitleTap != null) {
      titleWidget = MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => _setHovered(true),
        onExit: (_) => _setHovered(false),
        child: GestureDetector(
          behavior: HitTestBehavior.translucent,
          onTap: widget.onTitleTap,
          child: AnimatedOpacity(
            opacity: _isHovered ? widget.hoverOpacity : widget.titleOpacity,
            duration: const Duration(milliseconds: 100),
            child: titleText,
          ),
        ),
      );
    } else {
      titleWidget = IgnorePointer(
        child: Opacity(
          opacity: widget.titleOpacity,
          child: titleText,
        ),
      );
    }

    return Padding(
      padding: widget.padding,
      child: Stack(
        clipBehavior: widget.clipBehavior,
        children: [
          titleWidget,
          Padding(
            padding: widget.childPadding,
            child: widget.child,
          ),
        ],
      ),
    );
  }
}
