import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/responsive_providers.dart';
import '../navigation_bar/page_content_frame.dart';
import '../smooth_horizontal_scroll.dart';

class SettingsLayoutScope extends InheritedWidget {
  const SettingsLayoutScope({
    super.key,
    required this.isHorizontal,
    required this.columnWidth,
    required this.isCompactPhone,
    required this.availableHeight,
    required super.child,
  });

  final bool isHorizontal;
  final double columnWidth;
  final bool isCompactPhone;
  final double availableHeight;

  static SettingsLayoutScope? maybeOf(BuildContext context) {
    return context.dependOnInheritedWidgetOfExactType<SettingsLayoutScope>();
  }

  static SettingsLayoutScope of(BuildContext context) {
    final scope = maybeOf(context);
    assert(scope != null, 'No SettingsLayoutScope found in context');
    return scope!;
  }

  @override
  bool updateShouldNotify(SettingsLayoutScope oldWidget) {
    return isHorizontal != oldWidget.isHorizontal ||
        columnWidth != oldWidget.columnWidth ||
        isCompactPhone != oldWidget.isCompactPhone ||
        availableHeight != oldWidget.availableHeight;
  }
}

class SettingsScrollView extends StatelessWidget {
  const SettingsScrollView({
    super.key,
    required this.children,
    this.leading,
    this.padding,
    this.controller,
  });

  final List<Widget> children;
  final Widget? leading;
  final EdgeInsets? padding;
  final SmoothScrollController? controller;

  @override
  Widget build(BuildContext context) {
    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.belt,
        DeviceType.dock,
        DeviceType.zune,
        DeviceType.tv,
      ],
      builder: (context, activeBreakpoint) {
        final isHorizontal = activeBreakpoint == DeviceType.tv;
        final basePadding =
            context.findAncestorWidgetOfExactType<PageContentFrame>() != null
            ? getScrollContainerPadding(context)
            : EdgeInsets.zero;
        final effectivePadding =
            padding ??
            (isHorizontal
                ? EdgeInsets.only(
                    left: basePadding.left,
                    top: basePadding.top + 16.0,
                    right: basePadding.right + 32.0,
                    bottom: basePadding.bottom + 48.0,
                  )
                : EdgeInsets.only(
                    left: basePadding.left,
                    top: basePadding.top + 12.0,
                    right: basePadding.right,
                    bottom: basePadding.bottom + 40.0,
                  ));

        return LayoutBuilder(
          builder: (context, constraints) {
            final viewportWidth = constraints.maxWidth;
            final isCompactPhone = isHorizontal && viewportWidth < 440;
            final double columnWidth = !isHorizontal
                ? double.infinity
                : (viewportWidth < 440
                      ? (viewportWidth - 96.0).clamp(220.0, 320.0)
                      : 320.0);
            final double availableHeight = !isHorizontal
                ? double.infinity
                : (constraints.maxHeight.isFinite
                      ? math.max(
                          160.0,
                          constraints.maxHeight -
                              effectivePadding.top -
                              effectivePadding.bottom,
                        )
                      : double.infinity);

            final items = <Widget>[
              if (leading != null) leading!,
              ...children,
            ];

            final Widget scrollView = isHorizontal
                ? SmoothHorizontalScroll(
                    controller: controller,
                    builder: (context, scrollController) =>
                        SingleChildScrollView(
                          scrollDirection: Axis.horizontal,
                          controller: scrollController,
                          padding: effectivePadding,
                          child: Row(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: items,
                          ),
                        ),
                  )
                : SingleChildScrollView(
                    padding: effectivePadding,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: items,
                    ),
                  );

            return SettingsLayoutScope(
              isHorizontal: isHorizontal,
              columnWidth: columnWidth,
              isCompactPhone: isCompactPhone,
              availableHeight: availableHeight,
              child: scrollView,
            );
          },
        );
      },
    );
  }
}
