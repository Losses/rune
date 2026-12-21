import 'package:fluent_ui/fluent_ui.dart';

import 'base_route_entry.dart';

/// A transient, in-page state entry pushed onto navigation history so Back and
/// Escape dismiss local panels or selections in strict LIFO order before
/// leaving the owning route.
class LocalStateRouteEntry extends BaseRouteEntry {
  final String id;
  final String ownerRoute;
  final VoidCallback onPop;

  LocalStateRouteEntry({
    required this.id,
    required this.ownerRoute,
    required this.onPop,
    String? name,
    super.arguments,
  }) : super(name: name ?? 'local:$ownerRoute:$id');
}
