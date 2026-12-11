import 'dart:math' as math;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

class SettingsFlowItemParentData extends ContainerBoxParentData<RenderBox> {
  bool forceNewColumn = false;
}

class SettingsFlowItem extends ParentDataWidget<SettingsFlowItemParentData> {
  const SettingsFlowItem({
    super.key,
    this.forceNewColumn = false,
    required super.child,
  });

  final bool forceNewColumn;

  @override
  void applyParentData(RenderObject renderObject) {
    assert(renderObject.parentData is SettingsFlowItemParentData);
    final parentData = renderObject.parentData! as SettingsFlowItemParentData;
    if (parentData.forceNewColumn != forceNewColumn) {
      parentData.forceNewColumn = forceNewColumn;
      final targetParent = renderObject.parent;
      if (targetParent is RenderObject) {
        targetParent.markNeedsLayout();
      }
    }
  }

  @override
  Type get debugTypicalAncestorWidgetClass => SettingsColumnFlow;
}

class SettingsColumnFlow extends MultiChildRenderObjectWidget {
  const SettingsColumnFlow({
    super.key,
    required this.columnWidth,
    required this.availableHeight,
    this.itemSpacing = 28.0,
    this.columnSpacing = 44.0,
    super.children,
  });

  final double columnWidth;
  final double availableHeight;
  final double itemSpacing;
  final double columnSpacing;

  @override
  RenderObject createRenderObject(BuildContext context) {
    return _RenderSettingsColumnFlow(
      columnWidth: columnWidth,
      availableHeight: availableHeight,
      itemSpacing: itemSpacing,
      columnSpacing: columnSpacing,
    );
  }

  @override
  void updateRenderObject(
    BuildContext context,
    RenderObject renderObject,
  ) {
    final flow = renderObject as _RenderSettingsColumnFlow;
    flow
      ..columnWidth = columnWidth
      ..availableHeight = availableHeight
      ..itemSpacing = itemSpacing
      ..columnSpacing = columnSpacing;
  }
}

class _RenderSettingsColumnFlow extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, SettingsFlowItemParentData>,
        RenderBoxContainerDefaultsMixin<RenderBox, SettingsFlowItemParentData> {
  _RenderSettingsColumnFlow({
    required double columnWidth,
    required double availableHeight,
    required double itemSpacing,
    required double columnSpacing,
  }) : _columnWidth = columnWidth,
       _availableHeight = availableHeight,
       _itemSpacing = itemSpacing,
       _columnSpacing = columnSpacing;

  double _columnWidth;
  double get columnWidth => _columnWidth;
  set columnWidth(double value) {
    if (_columnWidth == value) return;
    _columnWidth = value;
    markNeedsLayout();
  }

  double _availableHeight;
  double get availableHeight => _availableHeight;
  set availableHeight(double value) {
    if (_availableHeight == value) return;
    _availableHeight = value;
    markNeedsLayout();
  }

  double _itemSpacing;
  double get itemSpacing => _itemSpacing;
  set itemSpacing(double value) {
    if (_itemSpacing == value) return;
    _itemSpacing = value;
    markNeedsLayout();
  }

  double _columnSpacing;
  double get columnSpacing => _columnSpacing;
  set columnSpacing(double value) {
    if (_columnSpacing == value) return;
    _columnSpacing = value;
    markNeedsLayout();
  }

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! SettingsFlowItemParentData) {
      child.parentData = SettingsFlowItemParentData();
    }
  }

  double _effectiveColumnWidth(BoxConstraints constraints) {
    if (_columnWidth.isFinite && _columnWidth > 0) {
      return _columnWidth;
    }
    if (constraints.maxWidth.isFinite && constraints.maxWidth > 0) {
      return constraints.maxWidth;
    }
    return 320.0;
  }

  double get _effectiveItemSpacing =>
      _itemSpacing.isFinite ? math.max(0.0, _itemSpacing) : 0.0;

  double get _effectiveColumnSpacing =>
      _columnSpacing.isFinite ? math.max(0.0, _columnSpacing) : 0.0;

  @override
  Size computeDryLayout(BoxConstraints constraints) {
    if (firstChild == null) {
      return constraints.constrain(Size.zero);
    }

    final itemSpacing = _effectiveItemSpacing;

    if (_availableHeight.isFinite) {
      final columnWidth = _effectiveColumnWidth(constraints);
      final columnSpacing = _effectiveColumnSpacing;
      final maxColumnHeight = math.max(0.0, _availableHeight);
      final childConstraints = BoxConstraints(
        minWidth: columnWidth,
        maxWidth: columnWidth,
      );
      double x = 0.0;
      double y = 0.0;
      double maxY = 0.0;
      bool columnHasItems = false;

      RenderBox? child = firstChild;
      while (child != null) {
        final childParentData = child.parentData! as SettingsFlowItemParentData;
        final childSize = child.getDryLayout(childConstraints);

        if (columnHasItems &&
            (childParentData.forceNewColumn ||
                y + itemSpacing + childSize.height > maxColumnHeight)) {
          x += columnWidth + columnSpacing;
          y = 0.0;
          columnHasItems = false;
        }

        final offsetY = columnHasItems ? y + itemSpacing : 0.0;
        y = offsetY + childSize.height;
        columnHasItems = true;
        maxY = math.max(maxY, y);

        child = childParentData.nextSibling;
      }

      return constraints.constrain(Size(x + columnWidth, maxY));
    }

    final maxWidth = constraints.maxWidth;
    final childConstraints = maxWidth.isFinite
        ? BoxConstraints(minWidth: maxWidth, maxWidth: maxWidth)
        : (_columnWidth.isFinite && _columnWidth > 0
              ? BoxConstraints(minWidth: _columnWidth, maxWidth: _columnWidth)
              : const BoxConstraints());

    double y = 0.0;
    double maxChildWidth = 0.0;
    bool hasItems = false;

    RenderBox? child = firstChild;
    while (child != null) {
      final childParentData = child.parentData! as SettingsFlowItemParentData;
      final childSize = child.getDryLayout(childConstraints);

      final offsetY = hasItems ? y + itemSpacing : 0.0;
      y = offsetY + childSize.height;
      maxChildWidth = math.max(maxChildWidth, childSize.width);
      hasItems = true;

      child = childParentData.nextSibling;
    }

    final width = maxWidth.isFinite ? maxWidth : maxChildWidth;
    return constraints.constrain(Size(width, y));
  }

  @override
  void performLayout() {
    if (firstChild == null) {
      size = constraints.constrain(Size.zero);
      return;
    }

    final itemSpacing = _effectiveItemSpacing;

    if (_availableHeight.isFinite) {
      final columnWidth = _effectiveColumnWidth(constraints);
      final columnSpacing = _effectiveColumnSpacing;
      final maxColumnHeight = math.max(0.0, _availableHeight);
      final childConstraints = BoxConstraints(
        minWidth: columnWidth,
        maxWidth: columnWidth,
      );
      double x = 0.0;
      double y = 0.0;
      double maxY = 0.0;
      bool columnHasItems = false;

      RenderBox? child = firstChild;
      while (child != null) {
        final childParentData = child.parentData! as SettingsFlowItemParentData;
        child.layout(childConstraints, parentUsesSize: true);

        if (columnHasItems &&
            (childParentData.forceNewColumn ||
                y + itemSpacing + child.size.height > maxColumnHeight)) {
          x += columnWidth + columnSpacing;
          y = 0.0;
          columnHasItems = false;
        }

        final offsetY = columnHasItems ? y + itemSpacing : 0.0;
        childParentData.offset = Offset(x, offsetY);
        y = offsetY + child.size.height;
        columnHasItems = true;
        maxY = math.max(maxY, y);

        child = childParentData.nextSibling;
      }

      size = constraints.constrain(Size(x + columnWidth, maxY));
      return;
    }

    final maxWidth = constraints.maxWidth;
    final childConstraints = maxWidth.isFinite
        ? BoxConstraints(minWidth: maxWidth, maxWidth: maxWidth)
        : (_columnWidth.isFinite && _columnWidth > 0
              ? BoxConstraints(minWidth: _columnWidth, maxWidth: _columnWidth)
              : const BoxConstraints());

    double y = 0.0;
    double maxChildWidth = 0.0;
    bool hasItems = false;

    RenderBox? child = firstChild;
    while (child != null) {
      final childParentData = child.parentData! as SettingsFlowItemParentData;
      child.layout(childConstraints, parentUsesSize: true);

      final offsetY = hasItems ? y + itemSpacing : 0.0;
      childParentData.offset = Offset(0.0, offsetY);
      y = offsetY + child.size.height;
      maxChildWidth = math.max(maxChildWidth, child.size.width);
      hasItems = true;

      child = childParentData.nextSibling;
    }

    final width = maxWidth.isFinite ? maxWidth : maxChildWidth;
    size = constraints.constrain(Size(width, y));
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
