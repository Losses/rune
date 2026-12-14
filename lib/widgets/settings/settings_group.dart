import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';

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

  static final RegExp _cjkPattern = RegExp(
    r'[\u3040-\u30FF\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7AF]',
  );

  final String title;
  final List<Widget> children;
  final bool? isHorizontal;
  final double? customColumnWidth;
  final double itemSpacing;
  final double columnSpacing;

  Widget _buildVerticalWatermark(
    TextStyle? watermarkStyle,
    double maxHeight,
  ) {
    final Widget content;
    if (_cjkPattern.hasMatch(title)) {
      content = ConstrainedBox(
        constraints: BoxConstraints(maxHeight: maxHeight),
        child: Wrap(
          direction: Axis.vertical,
          textDirection: TextDirection.rtl,
          spacing: -2,
          runSpacing: 0,
          children: [
            for (final ch in title.characters)
              Text(
                ch,
                style: watermarkStyle,
              ),
          ],
        ),
      );
    } else {
      content = RotatedBox(
        quarterTurns: 1,
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxHeight),
          child: Text(
            title.toUpperCase(),
            style: watermarkStyle,
            maxLines: 2,
            softWrap: true,
            overflow: TextOverflow.ellipsis,
          ),
        ),
      );
    }

    return IgnorePointer(
      child: Opacity(
        opacity: 0.11,
        child: content,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final scope = SettingsLayoutScope.maybeOf(context);
    final horizontal = isHorizontal ?? scope?.isHorizontal ?? false;

    if (horizontal) {
      final isCompactPhone = scope?.isCompactPhone ?? false;
      final columnWidth = customColumnWidth ?? scope?.columnWidth ?? 320.0;
      final scopeHeight = scope?.availableHeight ?? double.infinity;
      final flowHeight = scopeHeight.isFinite
          ? math.max(120.0, scopeHeight)
          : double.infinity;
      final watermarkStyle =
          (theme.typography.display ?? theme.typography.titleLarge)?.copyWith(
            fontSize: 56,
            fontWeight: FontWeight.w700,
            height: 1.0,
          );

      return RepaintBoundary(
        child: Padding(
          padding: EdgeInsets.only(
            left: isCompactPhone ? 16 : 36,
            right: isCompactPhone ? 16 : 48,
          ),
          child: _WatermarkGroupLayout(
            overlap: isCompactPhone ? 8.0 : 12.0,
            watermark: _buildVerticalWatermark(watermarkStyle, flowHeight),
            content: SettingsColumnFlow(
              columnWidth: columnWidth,
              availableHeight: flowHeight,
              itemSpacing: itemSpacing,
              columnSpacing: columnSpacing,
              children: children,
            ),
          ),
        ),
      );
    }

    return RepaintBoundary(
      child: Padding(
        padding: const EdgeInsets.only(left: 12, right: 12, bottom: 36),
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Opacity(
              opacity: 0.18,
              child: Text(
                title,
                style: theme.typography.titleLarge,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
            Padding(
              padding: const EdgeInsets.only(left: 8, top: 38),
              child: SettingsColumnFlow(
                columnWidth: double.infinity,
                availableHeight: double.infinity,
                itemSpacing: itemSpacing,
                columnSpacing: columnSpacing,
                children: children,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _WatermarkGroupParentData extends ContainerBoxParentData<RenderBox> {}

class _WatermarkGroupLayout extends MultiChildRenderObjectWidget {
  _WatermarkGroupLayout({
    required this.overlap,
    required Widget watermark,
    required Widget content,
  }) : super(children: [watermark, content]);

  final double overlap;

  @override
  RenderObject createRenderObject(BuildContext context) {
    return _RenderWatermarkGroupLayout(overlap: overlap);
  }

  @override
  void updateRenderObject(
    BuildContext context,
    RenderObject renderObject,
  ) {
    (renderObject as _RenderWatermarkGroupLayout).overlap = overlap;
  }
}

class _RenderWatermarkGroupLayout extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _WatermarkGroupParentData>,
        RenderBoxContainerDefaultsMixin<RenderBox, _WatermarkGroupParentData> {
  _RenderWatermarkGroupLayout({required double overlap}) : _overlap = overlap;

  double _overlap;
  double get overlap => _overlap;
  set overlap(double value) {
    if (_overlap == value) return;
    _overlap = value;
    markNeedsLayout();
  }

  double get _effectiveOverlap =>
      _overlap.isFinite ? math.max(0.0, _overlap) : 0.0;

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _WatermarkGroupParentData) {
      child.parentData = _WatermarkGroupParentData();
    }
  }

  @override
  Size computeDryLayout(BoxConstraints constraints) {
    final watermark = firstChild;
    if (watermark == null) {
      return constraints.constrain(Size.zero);
    }
    final content = (watermark.parentData! as _WatermarkGroupParentData)
        .nextSibling;
    final childConstraints = constraints.loosen();
    final watermarkSize = watermark.getDryLayout(childConstraints);
    if (content == null) {
      return constraints.constrain(watermarkSize);
    }
    final contentSize = content.getDryLayout(childConstraints);
    final contentX = math.max(0.0, watermarkSize.width - _effectiveOverlap);
    return constraints.constrain(
      Size(
        math.max(watermarkSize.width, contentX + contentSize.width),
        math.max(watermarkSize.height, contentSize.height),
      ),
    );
  }

  @override
  void performLayout() {
    final watermark = firstChild;
    if (watermark == null) {
      size = constraints.constrain(Size.zero);
      return;
    }
    final watermarkParentData =
        watermark.parentData! as _WatermarkGroupParentData;
    final content = watermarkParentData.nextSibling;
    final childConstraints = constraints.loosen();

    watermark.layout(childConstraints, parentUsesSize: true);
    watermarkParentData.offset = Offset.zero;

    if (content == null) {
      size = constraints.constrain(watermark.size);
      return;
    }

    content.layout(childConstraints, parentUsesSize: true);
    final contentParentData = content.parentData! as _WatermarkGroupParentData;
    final contentX = math.max(0.0, watermark.size.width - _effectiveOverlap);
    contentParentData.offset = Offset(contentX, 0.0);

    size = constraints.constrain(
      Size(
        math.max(watermark.size.width, contentX + content.size.width),
        math.max(watermark.size.height, content.size.height),
      ),
    );
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) {
    return defaultHitTestChildren(result, position: position);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    defaultPaint(context, offset);
  }
}
