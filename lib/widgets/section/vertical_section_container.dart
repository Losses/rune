import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';

/// A section container that renders a large vertical watermark-style title
/// beside its [child], with optional horizontal overlap and hover/tap support.
class VerticalSectionContainer extends StatefulWidget {
  final String title;
  final Widget child;
  final VoidCallback? onTitleTap;
  final double? maxTitleHeight;
  final EdgeInsets padding;
  final double overlap;
  final double titleOpacity;
  final double hoverOpacity;
  final TextStyle? titleStyle;
  final bool uppercaseNonCjk;

  const VerticalSectionContainer({
    super.key,
    required this.title,
    required this.child,
    this.onTitleTap,
    this.maxTitleHeight,
    this.padding = defaultPadding,
    this.overlap = 12.0,
    this.titleOpacity = 0.11,
    this.hoverOpacity = 0.28,
    this.titleStyle,
    this.uppercaseNonCjk = true,
  });

  static const EdgeInsets defaultPadding = EdgeInsets.only(left: 36, right: 48);

  static final RegExp _cjkPattern = RegExp(
    r'[\u3040-\u30FF\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7AF]',
  );

  @override
  State<VerticalSectionContainer> createState() =>
      _VerticalSectionContainerState();
}

class _VerticalSectionContainerState extends State<VerticalSectionContainer> {
  bool _isHovered = false;

  @override
  void didUpdateWidget(covariant VerticalSectionContainer oldWidget) {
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

  Widget _buildVerticalTitle(
    TextStyle? effectiveStyle,
    double maxHeight,
  ) {
    final Widget content;
    if (VerticalSectionContainer._cjkPattern.hasMatch(widget.title)) {
      content = ConstrainedBox(
        constraints: BoxConstraints(maxHeight: maxHeight),
        child: Wrap(
          direction: Axis.vertical,
          textDirection: TextDirection.rtl,
          spacing: -2,
          runSpacing: 0,
          children: [
            for (final ch in widget.title.characters)
              Text(
                ch,
                style: effectiveStyle,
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
            widget.uppercaseNonCjk ? widget.title.toUpperCase() : widget.title,
            style: effectiveStyle,
            maxLines: 2,
            softWrap: true,
            overflow: TextOverflow.ellipsis,
          ),
        ),
      );
    }

    if (widget.onTitleTap == null) {
      return IgnorePointer(
        child: Opacity(
          opacity: widget.titleOpacity,
          child: content,
        ),
      );
    }

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => _setHovered(true),
      onExit: (_) => _setHovered(false),
      child: GestureDetector(
        behavior: HitTestBehavior.translucent,
        onTap: widget.onTitleTap,
        child: AnimatedOpacity(
          opacity: _isHovered ? widget.hoverOpacity : widget.titleOpacity,
          duration: const Duration(milliseconds: 100),
          child: content,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final effectiveStyle =
        widget.titleStyle ??
        (theme.typography.display ?? theme.typography.titleLarge)?.copyWith(
          fontSize: 56,
          fontWeight: FontWeight.w700,
          height: 1.0,
        );
    final maxHeight = widget.maxTitleHeight ?? double.infinity;

    return Padding(
      padding: widget.padding,
      child: _WatermarkGroupLayout(
        overlap: widget.overlap,
        watermark: _buildVerticalTitle(effectiveStyle, maxHeight),
        content: widget.child,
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
    final watermarkWidth = watermark.getMaxIntrinsicWidth(double.infinity);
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
    final watermarkWidth = watermark.getMaxIntrinsicWidth(double.infinity);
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
    watermarkParentData.offset = Offset.zero;

    if (content == null) {
      size = constraints.constrain(watermark.size);
      return;
    }

    final contentX = math.max(0.0, watermark.size.width - _effectiveOverlap);
    content.layout(
      _contentConstraintsFor(constraints, childConstraints, contentX),
      parentUsesSize: true,
    );
    final contentParentData = content.parentData! as _WatermarkGroupParentData;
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
