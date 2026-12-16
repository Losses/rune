import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

/// Tracks the [PopupRoute]s (such as dialogs and bottom sheets) open on a
/// navigator. Flyouts built on `PageRouteBuilder` are not counted.
///
/// Routes are kept in a set so nested, removed and replaced routes can never
/// leave the count out of sync.
class ModalRouteObserver extends NavigatorObserver {
  final Set<Route<dynamic>> _popups = <Route<dynamic>>{};
  final ValueNotifier<bool> _hasOpenPopup = ValueNotifier<bool>(false);
  bool _disposed = false;

  /// Whether at least one [PopupRoute] is currently open.
  ValueListenable<bool> get hasOpenPopup => _hasOpenPopup;

  void _add(Route<dynamic>? route) {
    if (route is PopupRoute<dynamic>) _popups.add(route);
  }

  void _remove(Route<dynamic>? route) {
    if (route != null) _popups.remove(route);
  }

  void _sync() {
    if (_disposed) return;
    if (_popups.isNotEmpty == _hasOpenPopup.value) return;
    final phase = SchedulerBinding.instance.schedulerPhase;
    if (phase == SchedulerPhase.persistentCallbacks) {
      // The navigator may report routes while the tree is building.
      SchedulerBinding.instance.addPostFrameCallback((_) {
        if (!_disposed) _hasOpenPopup.value = _popups.isNotEmpty;
      });
    } else {
      _hasOpenPopup.value = _popups.isNotEmpty;
    }
  }

  @override
  void didPush(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _add(route);
    _sync();
  }

  @override
  void didPop(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _remove(route);
    _sync();
  }

  @override
  void didRemove(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _remove(route);
    _sync();
  }

  @override
  void didReplace({Route<dynamic>? newRoute, Route<dynamic>? oldRoute}) {
    _remove(oldRoute);
    _add(newRoute);
    _sync();
  }

  /// Releases the listenable.
  void dispose() {
    _disposed = true;
    _hasOpenPopup.dispose();
  }
}
