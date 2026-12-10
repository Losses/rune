import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';

/// Coordinates cover-art decode readiness between a managed screen tile
/// (`ManagedStartScreenItem` / `ManagedTurntileScreenItem`) and a descendant
/// cover grid (`FastFlipCoverGrid`) so only one reveal animation runs.
class TileRevealController {
  bool _hasRegisteredContent = false;
  bool _contentReady = true;
  VoidCallback? _onReadyChanged;

  bool get hasRegisteredContent => _hasRegisteredContent;
  bool get isReady => !_hasRegisteredContent || _contentReady;

  void attachListener(VoidCallback? listener) {
    _onReadyChanged = listener;
  }

  /// Reports whether the descendant cover grid's visible front-face images are
  /// ready to paint. May be called synchronously during `didChangeDependencies`
  /// before the first frame paints.
  void setContentReady(bool ready) {
    final previousReady = isReady;
    _hasRegisteredContent = true;
    _contentReady = ready;
    if (isReady != previousReady) {
      _onReadyChanged?.call();
    }
  }

  /// Releases the readiness gate when the descendant cover grid disposes.
  /// When [notify] is false (the default for `dispose()` while the widget tree
  /// is locked), defers the readiness notification to a post-frame callback so
  /// a surviving parent tile does not stay stuck at opacity 0.0.
  void clearContentGate({bool notify = false}) {
    if (!_hasRegisteredContent) return;
    final previousReady = isReady;
    _hasRegisteredContent = false;
    _contentReady = true;
    if (isReady != previousReady) {
      if (notify) {
        _onReadyChanged?.call();
      } else {
        SchedulerBinding.instance.addPostFrameCallback((_) {
          _onReadyChanged?.call();
        });
      }
    }
  }
}

/// Exposes a [TileRevealController] to descendant cover widgets without
/// requiring prop drilling through intermediate pressure/reveal/tile wrappers.
class TileRevealScope extends InheritedWidget {
  final TileRevealController controller;

  const TileRevealScope({
    super.key,
    required this.controller,
    required super.child,
  });

  static TileRevealController? maybeOf(BuildContext context) {
    return context
        .getInheritedWidgetOfExactType<TileRevealScope>()
        ?.controller;
  }

  @override
  bool updateShouldNotify(TileRevealScope oldWidget) {
    return !identical(controller, oldWidget.controller);
  }
}
