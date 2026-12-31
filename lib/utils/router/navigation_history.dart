import 'package:fluent_ui/fluent_ui.dart';

import 'context_menu_route_entry.dart';
import 'local_state_route_entry.dart';
import 'route_entry.dart';
import 'base_route_entry.dart';
import 'modal_route_entry.dart';
import 'router_transition_parameter.dart';

class NavigationHistory {
  final List<BaseRouteEntry> history = [
    RouteEntry(
      name: "/library",
      arguments: RouterTransitionParameter("/library", "/library"),
    )
  ];

  final Set<String> _pendingModalNames = {};

  void markModalPending(String name) {
    _pendingModalNames.add(name);
  }

  void unmarkModalPending(String name) {
    _pendingModalNames.remove(name);
  }

  void push(RouteSettings settings) {
    history.add(RouteEntry.fromSettings(settings));
  }

  void pushModal(ModalRouteEntry entry) {
    history.add(entry);
  }

  void pushContextMenu(ContextMenuRouteEntry entry) {
    history.add(entry);
  }

  void pushLocalState(LocalStateRouteEntry entry) {
    var insertIndex = history.length;
    while (insertIndex > 0 &&
        (history[insertIndex - 1] is ModalRouteEntry ||
            history[insertIndex - 1] is ContextMenuRouteEntry)) {
      insertIndex--;
    }
    history.insert(insertIndex, entry);
  }

  /// Removes all [LocalStateRouteEntry] entries owned by [routeName] without
  /// invoking their [LocalStateRouteEntry.onPop] callbacks.
  void removeLocalStatesForRoute(String routeName) {
    history.removeWhere(
      (entry) =>
          entry is LocalStateRouteEntry && entry.ownerRoute == routeName,
    );
  }

  void reset([String initialRoute = "/library"]) {
    _pendingModalNames.clear();
    history.clear();
    history.add(
      RouteEntry(
        name: initialRoute,
        arguments: RouterTransitionParameter(initialRoute, initialRoute),
      ),
    );
  }

  /// Removes [entry] wherever it is; a route pushed while it was closing may
  /// already be on top of it.
  void remove(BaseRouteEntry entry) {
    history.remove(entry);
  }

  (bool, BaseRouteEntry?) pop() {
    if (history.isEmpty) return (false, null);

    final routeEntry = history.removeLast();
    return (true, routeEntry);
  }

  /// Takes off the pages above the topmost page [name] below the current page
  /// and returns that page. Contiguous [LocalStateRouteEntry] entries owned by
  /// [name] immediately above it are preserved, while entries belonging to
  /// popped pages are dropped silently and context menus among them are closed.
  /// Returns null and leaves the history as it is when no page [name] is below
  /// the current one, or a dialog is open above it.
  RouteEntry? popTo(String name) {
    final lastPageIndex = history.lastIndexWhere((entry) => entry is RouteEntry);
    if (lastPageIndex <= 0) return null;

    var index = -1;
    for (var i = lastPageIndex - 1; i >= 0; i--) {
      final entry = history[i];
      if (entry is RouteEntry && entry.name == name) {
        index = i;
        break;
      }
    }
    if (index < 0) return null;

    var cutStart = index + 1;
    while (cutStart < lastPageIndex) {
      final entry = history[cutStart];
      if (entry is LocalStateRouteEntry && entry.ownerRoute == name) {
        cutStart++;
      } else {
        break;
      }
    }

    final above = history.sublist(cutStart);
    if (above.any((entry) => entry is ModalRouteEntry)) return null;
    history.removeRange(cutStart, history.length);
    for (final menu in above.reversed.whereType<ContextMenuRouteEntry>()) {
      menu.pop();
    }
    return history[index] as RouteEntry;
  }

  void replace(RouteSettings settings) {
    final replacement = RouteEntry.fromSettings(settings);
    final lastPageIndex = history.lastIndexWhere((entry) => entry is RouteEntry);
    if (lastPageIndex >= 0) {
      final replaced = history[lastPageIndex] as RouteEntry;
      history[lastPageIndex] = replacement;
      for (var i = history.length - 1; i > lastPageIndex; i--) {
        final entry = history[i];
        if (entry is LocalStateRouteEntry &&
            entry.ownerRoute == replaced.name) {
          history.removeAt(i);
        }
      }
    } else {
      history.add(replacement);
    }
  }

  /// Whether the page under the current one is [name], with nothing open over
  /// the current page. Dialogs, context menus, and local states left under the
  /// current page are looked past, as [previousPage] looks past them.
  bool previousIs(String name) =>
      history.lastOrNull is RouteEntry && previousPage?.name == name;

  /// Whether a page [name] exists earlier in [history], before [currentPage].
  bool containsPage(String name) {
    var foundCurrent = false;
    for (var i = history.length - 1; i >= 0; i--) {
      final entry = history[i];
      if (entry is! RouteEntry) continue;
      if (!foundCurrent) {
        foundCurrent = true;
        continue;
      }
      if (entry.name == name) return true;
    }
    return false;
  }

  /// Like [previousIs], but ignoring dialogs and context menus open over the
  /// current route, for what the header shows rather than what a tap does.
  bool previousPageIs(String name) => previousPage?.name == name;

  /// The page under the current one, ignoring dialogs and context menus
  /// wherever they are, over the current page or left between pages, as
  /// [previousPageIs] looks at it.
  RouteEntry? get previousPage {
    var foundCurrent = false;
    for (var i = history.length - 1; i >= 0; i--) {
      final entry = history[i];
      if (entry is! RouteEntry) continue;
      if (!foundCurrent) {
        foundCurrent = true;
        continue;
      }
      return entry;
    }
    return null;
  }

  /// The page shown, under any dialogs and context menus open over it.
  RouteEntry? get currentPage {
    for (var i = history.length - 1; i >= 0; i--) {
      final entry = history[i];
      if (entry is RouteEntry) return entry;
    }
    return null;
  }

  BaseRouteEntry? get current => history.isNotEmpty ? history.last : null;

  /// Whether a named dialog is pending, even before it enters [history].
  bool get hasPendingModal => _pendingModalNames.isNotEmpty;

  bool get hasModal => history.any((entry) => entry is ModalRouteEntry);
  bool hasModalNamed(String name) =>
      _pendingModalNames.contains(name) ||
      history.any((entry) => entry is ModalRouteEntry && entry.name == name);
  bool get isCurrentModal => current is ModalRouteEntry;
  bool get isCurrentContextMenu => current is ContextMenuRouteEntry;
  bool get isCurrentLocalState => history.lastOrNull is LocalStateRouteEntry;
}
