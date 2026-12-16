import 'package:fluent_ui/fluent_ui.dart';

import '../section/horizontal_section_container.dart';

class StartGroupStackedLayout extends StatelessWidget {
  final String groupTitle;
  final Widget child;
  final VoidCallback? onTitleTap;

  const StartGroupStackedLayout({
    super.key,
    required this.groupTitle,
    required this.child,
    this.onTitleTap,
  });

  static const padding = HorizontalSectionContainer.defaultPadding;
  static const childPadding = HorizontalSectionContainer.defaultChildPadding;

  /// The width the layout takes around a child that is [childWidth] wide. The
  /// title and the padded child share a Stack.
  static double widthFor(
    BuildContext context,
    String title,
    double childWidth,
  ) => HorizontalSectionContainer.widthFor(
    context,
    title,
    childWidth,
    padding: padding,
    childPadding: childPadding,
  );

  @override
  Widget build(BuildContext context) {
    return HorizontalSectionContainer(
      title: groupTitle,
      onTitleTap: onTitleTap,
      padding: padding,
      childPadding: childPadding,
      child: child,
    );
  }
}
