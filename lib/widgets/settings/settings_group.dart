import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';

import '../section/horizontal_section_container.dart';
import '../section/vertical_section_container.dart';
import 'settings_column_flow.dart';
import 'settings_scroll_view.dart';

class SettingsGroup extends StatelessWidget {
  const SettingsGroup({
    super.key,
    required this.title,
    required this.children,
    this.isHorizontal,
    this.customColumnWidth,
    this.itemSpacing = 28.0,
    this.columnSpacing = 44.0,
  });

  final String title;
  final List<Widget> children;
  final bool? isHorizontal;
  final double? customColumnWidth;
  final double itemSpacing;
  final double columnSpacing;

  @override
  Widget build(BuildContext context) {
    final scope = SettingsLayoutScope.maybeOf(context);
    final horizontal = isHorizontal ?? scope?.isHorizontal ?? false;

    if (horizontal) {
      final isCompactPhone = scope?.isCompactPhone ?? false;
      final columnWidth = customColumnWidth ?? scope?.columnWidth ?? 320.0;
      final scopeHeight = scope?.availableHeight ?? double.infinity;
      final flowHeight = scopeHeight.isFinite
          ? math.max(120.0, scopeHeight)
          : double.infinity;

      return RepaintBoundary(
        child: VerticalSectionContainer(
          title: title,
          maxTitleHeight: flowHeight,
          padding: EdgeInsets.only(
            left: isCompactPhone ? 16 : 36,
            right: isCompactPhone ? 16 : 48,
          ),
          overlap: isCompactPhone ? 8.0 : 12.0,
          titleOpacity: 0.11,
          child: SettingsColumnFlow(
            columnWidth: columnWidth,
            availableHeight: flowHeight,
            itemSpacing: itemSpacing,
            columnSpacing: columnSpacing,
            children: children,
          ),
        ),
      );
    }

    return RepaintBoundary(
      child: HorizontalSectionContainer(
        title: title,
        padding: const EdgeInsets.only(left: 12, right: 12, bottom: 36),
        childPadding: const EdgeInsets.only(left: 8, top: 38),
        titleOpacity: 0.18,
        clipBehavior: Clip.none,
        titleMaxLines: 1,
        titleOverflow: TextOverflow.ellipsis,
        child: SettingsColumnFlow(
          columnWidth: double.infinity,
          availableHeight: double.infinity,
          itemSpacing: itemSpacing,
          columnSpacing: columnSpacing,
          children: children,
        ),
      ),
    );
  }
}
