import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// A drag-start listener for [ReorderableList] / [SliverReorderableList] that
/// adapts its gesture recognizer to the triggering [PointerDownEvent.kind].
///
/// Touch pointers require a long press and emit haptic feedback once the drag
/// actually starts, while non-touch pointers (such as mouse or trackpad) start
/// dragging immediately without haptic feedback.
class PointerAdaptiveReorderableDragStartListener extends StatelessWidget {
  const PointerAdaptiveReorderableDragStartListener({
    super.key,
    required this.child,
    required this.index,
    this.enabled = true,
  });

  /// The widget that starts a reordering drag when pressed.
  final Widget child;

  /// The index of this item in the enclosing reorderable list.
  final int index;

  /// Whether dragging is enabled for this item.
  final bool enabled;

  static bool _usesLongPress(PointerDeviceKind kind) =>
      kind == PointerDeviceKind.touch;

  MultiDragGestureRecognizer _createRecognizer(PointerDeviceKind kind) {
    if (_usesLongPress(kind)) {
      return _HapticDelayedMultiDragGestureRecognizer(debugOwner: this);
    }
    return ImmediateMultiDragGestureRecognizer(debugOwner: this);
  }

  void _startDragging(BuildContext context, PointerDownEvent event) {
    final gestureSettings = MediaQuery.maybeGestureSettingsOf(context);
    final list = SliverReorderableList.maybeOf(context);
    list?.startItemDragReorder(
      index: index,
      event: event,
      recognizer: _createRecognizer(event.kind)
        ..gestureSettings = gestureSettings,
    );
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerDown: enabled
          ? (PointerDownEvent event) => _startDragging(context, event)
          : null,
      child: child,
    );
  }
}

class _HapticDelayedMultiDragGestureRecognizer
    extends DelayedMultiDragGestureRecognizer {
  _HapticDelayedMultiDragGestureRecognizer({super.debugOwner});

  GestureMultiDragStartCallback? _wrappedOnStart;

  @override
  GestureMultiDragStartCallback? get onStart => _wrappedOnStart;

  @override
  set onStart(GestureMultiDragStartCallback? value) {
    if (value == null) {
      _wrappedOnStart = null;
      return;
    }
    _wrappedOnStart = (Offset position) {
      final drag = value(position);
      if (drag != null) {
        HapticFeedback.selectionClick();
      }
      return drag;
    };
  }
}

/// A non-scrolling vertical reorderable list built on Flutter's widget-layer
/// [ReorderableList] with pointer-adaptive drag triggers.
///
/// Designed to sit inside an outer scrollable container without creating a
/// competing [PrimaryScrollController] attachment or requiring a Material
/// ancestor. [onReorder] receives post-removal indices matching
/// [ReorderableList.onReorderItem].
class PointerAdaptiveReorderableList extends StatelessWidget {
  const PointerAdaptiveReorderableList({
    super.key,
    required this.children,
    required this.onReorder,
  });

  /// The keyed list items to display and reorder.
  final List<Widget> children;

  /// Called when an item is dropped at a new position.
  ///
  /// Both `oldIndex` and `newIndex` follow [ReorderableList.onReorderItem]
  /// semantics (`newIndex` is already adjusted for removing `oldIndex`).
  final ReorderCallback onReorder;

  @override
  Widget build(BuildContext context) {
    return ReorderableList(
      shrinkWrap: true,
      primary: false,
      physics: const NeverScrollableScrollPhysics(),
      itemCount: children.length,
      onReorderItem: onReorder,
      itemBuilder: (context, index) {
        final child = children[index];
        assert(
          child.key != null,
          'All children of PointerAdaptiveReorderableList must have a key.',
        );
        return PointerAdaptiveReorderableDragStartListener(
          key: child.key,
          index: index,
          child: child,
        );
      },
    );
  }
}

/// A virtualized sliver reorderable list built on Flutter's widget-layer
/// [SliverReorderableList] with pointer-adaptive drag triggers.
///
/// Designed for use inside a [CustomScrollView] so only visible items are
/// built while preserving the same [PointerAdaptiveReorderableDragStartListener]
/// behavior and [SliverReorderableList.onReorderItem] index semantics.
class SliverPointerAdaptiveReorderableList extends StatelessWidget {
  const SliverPointerAdaptiveReorderableList({
    super.key,
    required this.itemCount,
    required this.itemBuilder,
    required this.onReorder,
    this.proxyDecorator,
  });

  /// The number of items in the list.
  final int itemCount;

  /// Builds the keyed widget for each visible index.
  final IndexedWidgetBuilder itemBuilder;

  /// Called when an item is dropped at a new position.
  ///
  /// Both `oldIndex` and `newIndex` follow
  /// [SliverReorderableList.onReorderItem] semantics (`newIndex` is already
  /// adjusted for removing `oldIndex`).
  final ReorderCallback onReorder;

  /// Optional decorator for the dragged item proxy.
  final ReorderItemProxyDecorator? proxyDecorator;

  @override
  Widget build(BuildContext context) {
    return SliverReorderableList(
      itemCount: itemCount,
      onReorderItem: onReorder,
      proxyDecorator: proxyDecorator,
      itemBuilder: (context, index) {
        final child = itemBuilder(context, index);
        assert(
          child.key != null,
          'All items of SliverPointerAdaptiveReorderableList must have a key.',
        );
        return PointerAdaptiveReorderableDragStartListener(
          key: child.key,
          index: index,
          child: child,
        );
      },
    );
  }
}
