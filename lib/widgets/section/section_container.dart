import 'package:fluent_ui/fluent_ui.dart';

import 'horizontal_section_container.dart';
import 'vertical_section_container.dart';

export 'horizontal_section_container.dart';
export 'vertical_section_container.dart';

/// Orientation for the large decorative section title in [SectionContainer].
enum SectionTitleOrientation {
  horizontal,
  vertical,
}

/// Convenience wrapper that renders either a [HorizontalSectionContainer] or a
/// [VerticalSectionContainer] based on [orientation].
class SectionContainer extends StatelessWidget {
  final String title;
  final Widget child;
  final SectionTitleOrientation orientation;
  final VoidCallback? onTitleTap;
  final EdgeInsetsGeometry? padding;
  final EdgeInsetsGeometry? childPadding;
  final double? titleOpacity;
  final double? hoverOpacity;
  final TextStyle? titleStyle;
  final Clip clipBehavior;
  final int? titleMaxLines;
  final TextOverflow? titleOverflow;
  final double? maxTitleHeight;
  final double overlap;
  final bool uppercaseNonCjk;

  const SectionContainer({
    super.key,
    required this.title,
    required this.child,
    this.orientation = SectionTitleOrientation.horizontal,
    this.onTitleTap,
    this.padding,
    this.childPadding,
    this.titleOpacity,
    this.hoverOpacity,
    this.titleStyle,
    this.clipBehavior = Clip.hardEdge,
    this.titleMaxLines,
    this.titleOverflow,
    this.maxTitleHeight,
    this.overlap = 12.0,
    this.uppercaseNonCjk = true,
  });

  @override
  Widget build(BuildContext context) {
    switch (orientation) {
      case SectionTitleOrientation.horizontal:
        return HorizontalSectionContainer(
          title: title,
          onTitleTap: onTitleTap,
          padding: padding ?? HorizontalSectionContainer.defaultPadding,
          childPadding:
              childPadding ?? HorizontalSectionContainer.defaultChildPadding,
          titleOpacity:
              titleOpacity ?? HorizontalSectionContainer.defaultTitleOpacity,
          hoverOpacity:
              hoverOpacity ?? HorizontalSectionContainer.defaultHoverOpacity,
          clipBehavior: clipBehavior,
          titleMaxLines: titleMaxLines,
          titleOverflow: titleOverflow,
          titleStyle: titleStyle,
          child: child,
        );
      case SectionTitleOrientation.vertical:
        return VerticalSectionContainer(
          title: title,
          onTitleTap: onTitleTap,
          maxTitleHeight: maxTitleHeight,
          padding: padding ?? VerticalSectionContainer.defaultPadding,
          overlap: overlap,
          titleOpacity:
              titleOpacity ?? VerticalSectionContainer.defaultTitleOpacity,
          hoverOpacity:
              hoverOpacity ?? VerticalSectionContainer.defaultHoverOpacity,
          titleStyle: titleStyle,
          clipBehavior: clipBehavior,
          uppercaseNonCjk: uppercaseNonCjk,
          child: child,
        );
    }
  }
}
