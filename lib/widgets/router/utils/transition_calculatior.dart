import '../../../config/navigation.dart';
import '../../../screens/history/history_route_parameters.dart';
import '../../../utils/navigation/navigation_item.dart';

enum RouteRelation {
  parent,
  child,
  sameLevelAhead,
  sameLevelBehind,
  same,
  crossLevel,
}

class TransitionCalculatior {
  final List<NavigationItem> navigationItems;
  final Map<String, NavigationItem> _pathToItemMap = {};
  final Map<String, String?> _pathToParentMap = {};

  TransitionCalculatior({required this.navigationItems}) {
    _initializeMaps();
  }

  void _initializeMaps() {
    void traverse(List<NavigationItem> items, String? parentPath) {
      for (var item in items) {
        if (!item.zuneOnly) {
          _pathToItemMap[item.path] = item;
          _pathToParentMap[item.path] = parentPath;
        }

        traverse(item.children ?? [], item.path);
      }
    }

    traverse(navigationItems, null);
  }

  // Compare route relationships
  RouteRelation compareRoute(String? from, String? to) {
    if (from != null && to != null) {
      final fromIsHistory =
          from == historyRoute || from.startsWith('$historyRoute/');
      final toIsHistory =
          to == historyRoute || to.startsWith('$historyRoute/');
      if (to == historyEntityRoute && fromIsHistory) {
        return RouteRelation.child;
      }
      if (from == historyEntityRoute &&
          toIsHistory &&
          to != historyEntityRoute) {
        return RouteRelation.parent;
      }
    }

    final fromItem = _pathToItemMap[from];
    final toItem = _pathToItemMap[to];

    if (fromItem == null || toItem == null) {
      return RouteRelation.crossLevel;
    }

    if (from == to) {
      return RouteRelation.same;
    }

    final currentParent = _pathToParentMap[from];
    final targetParent = _pathToParentMap[to];

    if (currentParent == to) {
      return RouteRelation.parent;
    }

    if (targetParent == from) {
      return RouteRelation.child;
    }

    if (currentParent == targetParent) {
      final siblings = _pathToItemMap[currentParent]?.children ?? [];
      final currentIndex = siblings.indexOf(fromItem);
      final targetIndex = siblings.indexOf(toItem);

      if (currentIndex < targetIndex) {
        return RouteRelation.sameLevelBehind;
      } else {
        return RouteRelation.sameLevelAhead;
      }
    }

    return RouteRelation.crossLevel;
  }
}

final $transition = TransitionCalculatior(navigationItems: navigationItems);