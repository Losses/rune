import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';

/// Default idle duration before static route content is snapshotted.
const Duration kStaticContentSnapshotSettleDelay = Duration(milliseconds: 500);

/// Library/browse routes whose idle content is safe to snapshot as a lossless
/// native-resolution texture while playback animations run elsewhere.
///
/// Any route not in this allowlist (such as `/lyrics`, `/cover_wall`,
/// `/visualizer`, `/search`, `/mixes`, history visualizations, or settings)
/// stays live-rendered at all times.
const Set<String> eligibleStaticSnapshotRoutes = {
  '/library',
  '/artists',
  '/artists/detail',
  '/artists/section',
  '/artists/albums',
  '/albums',
  '/albums/detail',
  '/genres',
  '/genres/detail',
  '/playlists',
  '/playlists/detail',
  '/tracks',
  '/collections',
};

/// Returns whether [path] is eligible for idle content snapshotting.
bool isEligibleStaticSnapshotRoute(String? path) =>
    path != null && eligibleStaticSnapshotRoutes.contains(path);

/// Routes with live GL or animated full-screen backgrounds where idle flyout
/// backdrop caching must automatically fall back to live BackdropFilter blur.
const Set<String> dynamicFlyoutBackgroundRoutes = {
  '/lyrics',
  '/cover_wall',
  '/visualizer',
  '/history/cosmos',
};

/// Returns whether [path] is eligible for static flyout backdrop caching.
///
/// Allows all non-dynamic routes (including `/search`, `/mixes`, and
/// `/settings*`) and excludes live GL / animated background routes.
bool isEligibleStaticFlyoutRoute(String? path) {
  if (path == null) return false;
  for (final route in dynamicFlyoutBackgroundRoutes) {
    if (path == route || path.startsWith('$route/')) {
      return false;
    }
  }
  return true;
}

/// Wraps route content in a lossless [SnapshotWidget] that caches the child at
/// full native physical resolution (`devicePixelRatio`) only when:
///
/// 1. Audio playback is active ([PlaybackState.playing]).
/// 2. The current [path] is in [eligibleStaticSnapshotRoutes].
/// 3. No pointer is currently down and no pointer, hover, scroll, keyboard,
///    route, playback-state, theme, window-size, or DPR change has occurred
///    within [settleDelay].
///
/// Any interaction, [invalidationKey], or visual environment change
/// synchronously disables snapshotting so live rendering resumes immediately
/// without stale frames.
class StaticContentSnapshot extends StatelessWidget {
  const StaticContentSnapshot({
    super.key,
    required this.path,
    required this.child,
    this.settleDelay = kStaticContentSnapshotSettleDelay,
    this.controller,
    this.ignoreRouteAllowlist = false,
    this.invalidationKey,
  });

  final String? path;
  final Widget child;
  final Duration settleDelay;

  /// When true, snapshots regardless of whether [path] is in
  /// [eligibleStaticSnapshotRoutes] (used for persistent chrome such as
  /// navigation and playback control bars).
  final bool ignoreRouteAllowlist;

  /// Optional value whose change immediately invalidates any active snapshot
  /// and restarts the [settleDelay] timer.
  final Object? invalidationKey;

  /// Optional external controller, primarily for widget tests.
  /// When omitted, the widget creates and disposes its own controller.
  final SnapshotController? controller;

  @override
  Widget build(BuildContext context) {
    return Selector<PlaybackStatusProvider, bool>(
      selector: (_, provider) =>
          provider.playbackStatus.state == PlaybackState.playing,
      builder: (context, isPlaying, innerChild) {
        return _StaticContentSnapshotGate(
          path: path,
          isPlaying: isPlaying,
          settleDelay: settleDelay,
          controller: controller,
          ignoreRouteAllowlist: ignoreRouteAllowlist,
          invalidationKey: invalidationKey,
          child: innerChild!,
        );
      },
      child: child,
    );
  }
}

class _StaticContentSnapshotGate extends StatefulWidget {
  const _StaticContentSnapshotGate({
    required this.path,
    required this.isPlaying,
    required this.settleDelay,
    required this.controller,
    required this.ignoreRouteAllowlist,
    required this.invalidationKey,
    required this.child,
  });

  final String? path;
  final bool isPlaying;
  final Duration settleDelay;
  final SnapshotController? controller;
  final bool ignoreRouteAllowlist;
  final Object? invalidationKey;
  final Widget child;

  @override
  State<_StaticContentSnapshotGate> createState() =>
      _StaticContentSnapshotGateState();
}

class _StaticContentSnapshotGateState
    extends State<_StaticContentSnapshotGate> {
  late SnapshotController _controller;
  late bool _ownsController;
  Timer? _settleTimer;
  int _activePointers = 0;
  bool _isScrolling = false;

  Brightness? _lastBrightness;
  Size? _lastSize;
  double? _lastDevicePixelRatio;
  bool _hasRecordedEnvironment = false;

  bool get _canScheduleSnapshot =>
      widget.isPlaying &&
      (widget.ignoreRouteAllowlist ||
          isEligibleStaticSnapshotRoute(widget.path)) &&
      _activePointers == 0 &&
      !_isScrolling;

  @override
  void initState() {
    super.initState();
    _ownsController = widget.controller == null;
    _controller = widget.controller ?? SnapshotController();
    _controller.allowSnapshotting = false;
    _scheduleIfEligible();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final brightness = FluentTheme.maybeOf(context)?.brightness;
    final size = MediaQuery.sizeOf(context);
    final dpr = MediaQuery.devicePixelRatioOf(context);

    if (!_hasRecordedEnvironment) {
      _hasRecordedEnvironment = true;
      _lastBrightness = brightness;
      _lastSize = size;
      _lastDevicePixelRatio = dpr;
      return;
    }

    if (brightness != _lastBrightness ||
        size != _lastSize ||
        dpr != _lastDevicePixelRatio) {
      _lastBrightness = brightness;
      _lastSize = size;
      _lastDevicePixelRatio = dpr;
      _invalidateAndReschedule();
    }
  }

  @override
  void didUpdateWidget(covariant _StaticContentSnapshotGate oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (oldWidget.controller != widget.controller) {
      if (_ownsController) {
        _controller.dispose();
      }
      _ownsController = widget.controller == null;
      _controller = widget.controller ?? SnapshotController();
      _controller.allowSnapshotting = false;
    }

    if (oldWidget.path != widget.path ||
        oldWidget.isPlaying != widget.isPlaying ||
        oldWidget.settleDelay != widget.settleDelay ||
        oldWidget.controller != widget.controller ||
        oldWidget.ignoreRouteAllowlist != widget.ignoreRouteAllowlist ||
        oldWidget.invalidationKey != widget.invalidationKey) {
      if (oldWidget.path != widget.path) {
        _isScrolling = false;
      }
      _invalidateAndReschedule();
    }
  }

  @override
  void dispose() {
    _settleTimer?.cancel();
    _settleTimer = null;
    if (_ownsController) {
      _controller.dispose();
    }
    super.dispose();
  }

  void _invalidateAndReschedule() {
    _settleTimer?.cancel();
    _settleTimer = null;
    if (_controller.allowSnapshotting) {
      _controller.allowSnapshotting = false;
    }
    _scheduleIfEligible();
  }

  void _scheduleIfEligible() {
    if (!_canScheduleSnapshot) return;
    _settleTimer = Timer(widget.settleDelay, () {
      _settleTimer = null;
      if (!mounted || !_canScheduleSnapshot) return;
      _controller.allowSnapshotting = true;
    });
  }

  void _handlePointerDown(PointerDownEvent _) {
    _activePointers++;
    _invalidateAndReschedule();
  }

  void _handlePointerUpOrCancel(PointerEvent _) {
    if (_activePointers > 0) {
      _activePointers--;
    }
    _invalidateAndReschedule();
  }

  void _handlePointerActivity(PointerEvent _) {
    _invalidateAndReschedule();
  }

  void _invalidateWithoutReschedule() {
    _settleTimer?.cancel();
    _settleTimer = null;
    if (_controller.allowSnapshotting) {
      _controller.allowSnapshotting = false;
    }
  }

  bool _handleScrollNotification(ScrollNotification notification) {
    if (notification is ScrollStartNotification) {
      _isScrolling = true;
      _invalidateWithoutReschedule();
    } else if (notification is ScrollEndNotification) {
      _isScrolling = false;
      _invalidateAndReschedule();
    } else if (_isScrolling) {
      if (_controller.allowSnapshotting || _settleTimer != null) {
        _invalidateWithoutReschedule();
      }
    } else {
      _invalidateAndReschedule();
    }
    return false;
  }

  KeyEventResult _handleKeyEvent(FocusNode _, KeyEvent _) {
    _invalidateAndReschedule();
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: _handlePointerDown,
      onPointerUp: _handlePointerUpOrCancel,
      onPointerCancel: _handlePointerUpOrCancel,
      onPointerSignal: _handlePointerActivity,
      onPointerHover: _handlePointerActivity,
      child: Focus(
        canRequestFocus: false,
        skipTraversal: true,
        onKeyEvent: _handleKeyEvent,
        child: NotificationListener<ScrollNotification>(
          onNotification: _handleScrollNotification,
          child: SnapshotWidget(
            controller: _controller,
            mode: SnapshotMode.normal,
            child: widget.child,
          ),
        ),
      ),
    );
  }
}
