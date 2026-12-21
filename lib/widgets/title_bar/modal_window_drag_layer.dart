import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:bitsdojo_window/bitsdojo_window.dart';

import '../../providers/linux_custom_window_controls.dart';
import 'title_bar_metrics.dart';

/// Pointer travel (logical px) before a press on the strip starts a drag.
const double _kModalDragSlop = 4.0;

/// Keeps the window draggable by its top title-bar strip while a modal is open.
///
/// A modal barrier lives above the window frame and swallows pointer events,
/// so this layer adds a transparent, translucent listener over the strip
/// (40px on macOS, 30px on Windows and Linux with custom controls). It starts
/// a window drag only for presses that land on the barrier itself, never on
/// dialog content, and it does not support double-tap maximize. [child] stays
/// in the same stack slot, so it is never remounted.
class ModalWindowDragLayer extends StatefulWidget {
  /// Whether a popup route is open.
  final ValueListenable<bool> hasOpenPopup;

  /// The wrapped root navigator.
  final Widget child;

  /// Overrides the platform used to pick the strip height.
  final TargetPlatform? targetPlatform;

  /// Overrides whether Linux uses the custom window controls.
  final bool? linuxCustomWindowControls;

  /// Overrides the drag action (defaults to the native window drag).
  final VoidCallback? onStartDragging;

  const ModalWindowDragLayer({
    super.key,
    required this.hasOpenPopup,
    required this.child,
    this.targetPlatform,
    this.linuxCustomWindowControls,
    this.onStartDragging,
  });

  /// Height of the drag strip, or null when the platform has no custom frame.
  static double? resolveStripHeight(
    TargetPlatform platform, {
    required bool linuxCustomWindowControls,
  }) {
    switch (platform) {
      case TargetPlatform.macOS:
        return macOSTitleBarHeight;
      case TargetPlatform.windows:
        return windowsTitleBarHeight;
      case TargetPlatform.linux:
        return linuxCustomWindowControls ? windowsTitleBarHeight : null;
      case TargetPlatform.android:
      case TargetPlatform.iOS:
      case TargetPlatform.fuchsia:
        return null;
    }
  }

  @override
  State<ModalWindowDragLayer> createState() => _ModalWindowDragLayerState();
}

class _ModalWindowDragLayerState extends State<ModalWindowDragLayer> {
  final GlobalKey _childKey = GlobalKey();
  int? _activePointer;
  Offset? _downPosition;
  bool _dragStarted = false;

  void _reset() {
    _activePointer = null;
    _downPosition = null;
    _dragStarted = false;
  }

  /// Whether a press at [position] lands on empty backdrop (the modal barrier
  /// or a [ScrollableDialogFrame] backdrop) rather than dialog content.
  bool _hitsBackdrop(Offset position) {
    final box = _childKey.currentContext?.findRenderObject();
    if (box is! RenderBox || !box.hasSize) return false;
    final result = BoxHitTestResult();
    box.hitTest(result, position: box.globalToLocal(position));
    var hitBackdrop = false;
    for (final entry in result.path) {
      final target = entry.target;
      if (target is RenderMetaData) {
        if (target.metaData == ModalDragHitRegion.content) return false;
        if (target.metaData == ModalDragHitRegion.backdrop) {
          hitBackdrop = true;
        }
      } else if (target is RenderBlockSemantics) {
        hitBackdrop = true;
      }
    }
    return hitBackdrop;
  }

  void _onDown(PointerDownEvent event) {
    if (event.kind == PointerDeviceKind.mouse &&
        event.buttons != kPrimaryMouseButton) {
      return;
    }
    if (_hitsBackdrop(event.position)) {
      _activePointer = event.pointer;
      _downPosition = event.position;
      _dragStarted = false;
    }
  }

  void _onMove(PointerMoveEvent event) {
    if (event.pointer != _activePointer || _dragStarted) return;
    if ((event.position - _downPosition!).distance >= _kModalDragSlop) {
      _dragStarted = true;
      (widget.onStartDragging ?? appWindow.startDragging)();
    }
  }

  void _onEnd(PointerEvent event) {
    if (event.pointer == _activePointer) _reset();
  }

  Widget _strip(double? height, bool open) {
    if (!open || height == null) {
      _reset();
      return const SizedBox.shrink();
    }
    return Positioned(
      top: 0,
      left: 0,
      right: 0,
      height: height,
      child: Listener(
        behavior: HitTestBehavior.translucent,
        onPointerDown: _onDown,
        onPointerMove: _onMove,
        onPointerUp: _onEnd,
        onPointerCancel: _onEnd,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final platform = widget.targetPlatform ?? defaultTargetPlatform;
    return Stack(
      fit: StackFit.expand,
      children: [
        KeyedSubtree(key: _childKey, child: widget.child),
        ValueListenableBuilder<bool>(
          valueListenable: widget.hasOpenPopup,
          builder: (context, open, _) {
            final override = widget.linuxCustomWindowControls;
            if (platform == TargetPlatform.linux && override == null) {
              final provider = LinuxCustomWindowControlsProvider();
              return ListenableBuilder(
                listenable: provider,
                builder: (context, _) => _strip(
                  ModalWindowDragLayer.resolveStripHeight(
                    platform,
                    linuxCustomWindowControls: provider.enabled,
                  ),
                  open,
                ),
              );
            }
            return _strip(
              ModalWindowDragLayer.resolveStripHeight(
                platform,
                linuxCustomWindowControls: override ?? false,
              ),
              open,
            );
          },
        ),
      ],
    );
  }
}
