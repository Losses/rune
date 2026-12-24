import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';

import '_section_title_chrome.dart';

/// A section container that renders a large vertical watermark-style title
/// beside its [child], with optional horizontal overlap and hover/tap support.
class VerticalSectionContainer extends StatelessWidget {
  final String title;
  final Widget child;
  final VoidCallback? onTitleTap;
  final double? maxTitleHeight;
  final EdgeInsetsGeometry padding;
  final double overlap;
  final double titleOpacity;
  final double hoverOpacity;
  final TextStyle? titleStyle;
  final Clip clipBehavior;
  final bool uppercaseNonCjk;

  const VerticalSectionContainer({
    super.key,
    required this.title,
    required this.child,
    this.onTitleTap,
    this.maxTitleHeight,
    this.padding = defaultPadding,
    this.overlap = 12.0,
    this.titleOpacity = defaultTitleOpacity,
    this.hoverOpacity = defaultHoverOpacity,
    this.titleStyle,
    this.clipBehavior = Clip.none,
    this.uppercaseNonCjk = true,
  });

  static const double defaultTitleOpacity = 0.11;
  static const double defaultHoverOpacity = 0.28;
  static const EdgeInsetsDirectional defaultPadding =
      EdgeInsetsDirectional.only(start: 36, end: 48);

  static final RegExp _cjkPattern = RegExp(
    r'[\u3040-\u30FF\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7AF]',
  );

  Widget _buildVerticalTitle(
    TextStyle? effectiveStyle,
    double maxHeight,
  ) {
    final isCjk = _cjkPattern.hasMatch(title);

    return SectionTitleChrome(
      semanticLabel: title,
      onTap: onTitleTap,
      titleOpacity: titleOpacity,
      hoverOpacity: hoverOpacity,
      builder: (context, opacity) {
        final resolvedStyle = resolveSectionTitleStyle(
          context,
          effectiveStyle,
          opacity,
        );
        if (isCjk) {
          return ConstrainedBox(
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
                    style: resolvedStyle,
                  ),
              ],
            ),
          );
        }
        return RotatedBox(
          quarterTurns: 1,
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: maxHeight),
            child: Text(
              uppercaseNonCjk ? title.toUpperCase() : title,
              style: resolvedStyle,
              maxLines: 2,
              softWrap: true,
              overflow: TextOverflow.visible,
            ),
          ),
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final effectiveStyle =
        titleStyle ??
        (theme.typography.display ?? theme.typography.titleLarge)?.copyWith(
          fontSize: 56,
          fontWeight: FontWeight.w700,
          height: 1.0,
        );
    final maxHeight = maxTitleHeight ?? double.infinity;

    return Padding(
      padding: padding,
      child: _WatermarkGroupLayout(
        overlap: overlap,
        textDirection: Directionality.of(context),
        clipBehavior: clipBehavior,
        maxTitleHeight: maxTitleHeight,
        watermark: _buildVerticalTitle(effectiveStyle, maxHeight),
        content: child,
      ),
    );
  }
}

class _WatermarkGroupParentData extends ContainerBoxParentData<RenderBox> {}

class _WatermarkGroupLayout extends MultiChildRenderObjectWidget {
  _WatermarkGroupLayout({
    required this.overlap,
    required this.textDirection,
    required this.clipBehavior,
    required this.maxTitleHeight,
    required Widget watermark,
    required Widget content,
  }) : super(children: [watermark, content]);

  final double overlap;
  final TextDirection textDirection;
  final Clip clipBehavior;
  final double? maxTitleHeight;

  @override
  RenderObject createRenderObject(BuildContext context) {
    return _RenderWatermarkGroupLayout(
      overlap: overlap,
      textDirection: textDirection,
      clipBehavior: clipBehavior,
      maxTitleHeight: maxTitleHeight,
    );
  }

  @override
  void updateRenderObject(
    BuildContext context,
    RenderObject renderObject,
  ) {
    (renderObject as _RenderWatermarkGroupLayout)
      ..overlap = overlap
      ..textDirection = textDirection
      ..clipBehavior = clipBehavior
      ..maxTitleHeight = maxTitleHeight;
  }
}

class _RenderWatermarkGroupLayout extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _WatermarkGroupParentData>,
        RenderBoxContainerDefaultsMixin<RenderBox, _WatermarkGroupParentData> {
  _RenderWatermarkGroupLayout({
    required double overlap,
    required TextDirection textDirection,
    required Clip clipBehavior,
    double? maxTitleHeight,
  }) : _overlap = overlap,
       _textDirection = textDirection,
       _clipBehavior = clipBehavior,
       _maxTitleHeight = maxTitleHeight;

  double _overlap;
  double get overlap => _overlap;
  set overlap(double value) {
    if (_overlap == value) return;
    _overlap = value;
    markNeedsLayout();
  }

  TextDirection _textDirection;
  TextDirection get textDirection => _textDirection;
  set textDirection(TextDirection value) {
    if (_textDirection == value) return;
    _textDirection = value;
    markNeedsLayout();
  }

  Clip _clipBehavior;
  Clip get clipBehavior => _clipBehavior;
  set clipBehavior(Clip value) {
    if (_clipBehavior == value) return;
    _clipBehavior = value;
    markNeedsPaint();
  }

  double? _maxTitleHeight;
  double? get maxTitleHeight => _maxTitleHeight;
  set maxTitleHeight(double? value) {
    if (_maxTitleHeight == value) return;
    _maxTitleHeight = value;
    markNeedsLayout();
  }

  final LayerHandle<ClipRectLayer> _clipRectLayer =
      LayerHandle<ClipRectLayer>();

  double get _effectiveOverlap =>
      _overlap.isFinite ? math.max(0.0, _overlap) : 0.0;

  double get _intrinsicWatermarkHeightBudget =>
      _maxTitleHeight != null && _maxTitleHeight!.isFinite
          ? math.max(0.0, _maxTitleHeight!)
          : double.infinity;

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _WatermarkGroupParentData) {
      child.parentData = _WatermarkGroupParentData();
    }
  }

  BoxConstraints _contentConstraintsFor(
    BoxConstraints outerConstraints,
    BoxConstraints childConstraints,
    double contentX,
  ) {
    if (!outerConstraints.maxWidth.isFinite) {
      return childConstraints;
    }
    return childConstraints.copyWith(
      maxWidth: math.max(0.0, outerConstraints.maxWidth - contentX),
    );
  }

  @override
  double computeMinIntrinsicWidth(double height) {
    final watermark = firstChild;
    if (watermark == null) return 0.0;
    final watermarkWidth = watermark.getMinIntrinsicWidth(height);
    final content =
        (watermark.parentData! as _WatermarkGroupParentData).nextSibling;
    if (content == null) return watermarkWidth;
    final contentX = math.max(0.0, watermarkWidth - _effectiveOverlap);
    final contentWidth = content.getMinIntrinsicWidth(height);
    return math.max(watermarkWidth, contentX + contentWidth);
  }

  @override
  double computeMaxIntrinsicWidth(double height) {
    final watermark = firstChild;
    if (watermark == null) return 0.0;
    final watermarkWidth = watermark.getMaxIntrinsicWidth(height);
    final content =
        (watermark.parentData! as _WatermarkGroupParentData).nextSibling;
    if (content == null) return watermarkWidth;
    final contentX = math.max(0.0, watermarkWidth - _effectiveOverlap);
    final contentWidth = content.getMaxIntrinsicWidth(height);
    return math.max(watermarkWidth, contentX + contentWidth);
  }

  @override
  double computeMinIntrinsicHeight(double width) {
    final watermark = firstChild;
    if (watermark == null) return 0.0;
    final watermarkHeight = watermark.getMinIntrinsicHeight(width);
    final content =
        (watermark.parentData! as _WatermarkGroupParentData).nextSibling;
    if (content == null) return watermarkHeight;
    final watermarkWidth = watermark.getMaxIntrinsicWidth(
      _intrinsicWatermarkHeightBudget,
    );
    final contentX = math.max(0.0, watermarkWidth - _effectiveOverlap);
    final contentMaxWidth = width.isFinite
        ? math.max(0.0, width - contentX)
        : double.infinity;
    final contentHeight = content.getMinIntrinsicHeight(contentMaxWidth);
    return math.max(watermarkHeight, contentHeight);
  }

  @override
  double computeMaxIntrinsicHeight(double width) {
    final watermark = firstChild;
    if (watermark == null) return 0.0;
    final watermarkHeight = watermark.getMaxIntrinsicHeight(width);
    final content =
        (watermark.parentData! as _WatermarkGroupParentData).nextSibling;
    if (content == null) return watermarkHeight;
    final watermarkWidth = watermark.getMaxIntrinsicWidth(
      _intrinsicWatermarkHeightBudget,
    );
    final contentX = math.max(0.0, watermarkWidth - _effectiveOverlap);
    final contentMaxWidth = width.isFinite
        ? math.max(0.0, width - contentX)
        : double.infinity;
    final contentHeight = content.getMaxIntrinsicHeight(contentMaxWidth);
    return math.max(watermarkHeight, contentHeight);
  }

  @override
  Size computeDryLayout(BoxConstraints constraints) {
    final watermark = firstChild;
    if (watermark == null) {
      return constraints.constrain(Size.zero);
    }
    final content =
        (watermark.parentData! as _WatermarkGroupParentData).nextSibling;
    final childConstraints = constraints.loosen();
    final watermarkSize = watermark.getDryLayout(childConstraints);
    if (content == null) {
      return constraints.constrain(watermarkSize);
    }
    final contentX = math.max(0.0, watermarkSize.width - _effectiveOverlap);
    final contentSize = content.getDryLayout(
      _contentConstraintsFor(constraints, childConstraints, contentX),
    );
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

    if (content == null) {
      size = constraints.constrain(watermark.size);
      watermarkParentData.offset = _textDirection == TextDirection.rtl
          ? Offset(size.width - watermark.size.width, 0.0)
          : Offset.zero;
      return;
    }

    final contentX = math.max(0.0, watermark.size.width - _effectiveOverlap);
    content.layout(
      _contentConstraintsFor(constraints, childConstraints, contentX),
      parentUsesSize: true,
    );
    final contentParentData = content.parentData! as _WatermarkGroupParentData;

    size = constraints.constrain(
      Size(
        math.max(watermark.size.width, contentX + content.size.width),
        math.max(watermark.size.height, content.size.height),
      ),
    );

    if (_textDirection == TextDirection.rtl) {
      watermarkParentData.offset = Offset(
        size.width - watermark.size.width,
        0.0,
      );
      contentParentData.offset = Offset(
        size.width - contentX - content.size.width,
        0.0,
      );
    } else {
      watermarkParentData.offset = Offset.zero;
      contentParentData.offset = Offset(contentX, 0.0);
    }
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) {
    return defaultHitTestChildren(result, position: position);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    if (_clipBehavior == Clip.none) {
      _clipRectLayer.layer = null;
      defaultPaint(context, offset);
      return;
    }
    _clipRectLayer.layer = context.pushClipRect(
      needsCompositing,
      offset,
      Offset.zero & size,
      defaultPaint,
      clipBehavior: _clipBehavior,
      oldLayer: _clipRectLayer.layer,
    );
  }

  @override
  void dispose() {
    _clipRectLayer.layer = null;
    super.dispose();
  }
}
