import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../../utils/platform.dart';

/// Whether [node] is the focus node of a text field.
bool isTextFieldFocus(FocusNode node) =>
    node.context?.findAncestorStateOfType<EditableTextState>() != null;

/// The node at the end of the chain of focused children, which is the node
/// that has the focus or is about to get it. It is a [FocusScopeNode] when
/// nothing inside the innermost focused scope is focused.
FocusNode focusedLeaf() {
  FocusNode node = FocusManager.instance.rootScope;
  while (node is FocusScopeNode) {
    final child = node.focusedChild;
    if (child == null) break;
    node = child;
  }
  return node;
}

/// Focuses [node] without starting to edit it when it is a text field.
///
/// With a remote, a text field is focused like any other control and edited
/// only once it is selected.
void focusWithoutKeyboard(FocusNode node) {
  node.requestFocus();
  _keepKeyboardClosed(node);
}

/// The keys a remote and a keyboard send for Select.
final directionalSelectKeys = <LogicalKeyboardKey>{
  LogicalKeyboardKey.enter,
  LogicalKeyboardKey.numpadEnter,
  LogicalKeyboardKey.select,
};

/// The keys a remote and a keyboard send for Back.
final directionalBackKeys = <LogicalKeyboardKey>{
  LogicalKeyboardKey.goBack,
  LogicalKeyboardKey.escape,
};

/// The parts of the main shell the focus moves between. Each is a
/// [DirectionalRegion]. They are one above the other, so only up and down
/// lead from one to another.
enum ShellRegion { navigation, content, playback }

/// A move of the focus from one part of the shell to another.
typedef _Crossing = ({
  FocusNode from,
  FocusNode to,
  TraversalDirection direction,
});

/// The last move, when it went from one part of the shell to another. The
/// opposite direction then leads back to where it came from, and not to
/// whatever is nearest that way.
///
/// It is kept only while the focus stays where the move led:
/// [forgetCrossingUnlessAt] drops it on every other change of the focus. A
/// direction that leads nowhere from there changes nothing, and keeps it.
_Crossing? _lastCrossing;

/// Forgets where the last move between two parts of the shell came from,
/// unless [focus] is the control it led to.
///
/// Once the focus has been anywhere else, such as in a dialog or on another
/// page, the control that was left is no longer where the opposite direction
/// is expected to lead.
void forgetCrossingUnlessAt(FocusNode? focus) {
  if (!identical(_lastCrossing?.to, focus)) _lastCrossing = null;
}

TraversalDirection _opposite(TraversalDirection direction) =>
    switch (direction) {
      TraversalDirection.up => TraversalDirection.down,
      TraversalDirection.down => TraversalDirection.up,
      TraversalDirection.left => TraversalDirection.right,
      TraversalDirection.right => TraversalDirection.left,
    };

/// Moves the focus from the focused control in [direction], without starting
/// to edit a text field it lands on. Returns whether the focus moved.
///
/// Flutter moves the focus only between the controls of one scope, and each
/// part of the shell is a scope of its own, or shows its pages in one. When
/// that has nothing further up or down, the focus goes on to the nearest
/// control of another [DirectionalRegion], such as the playback controls under
/// a list. Left and right stay inside the part, and nothing leads out of a
/// dialog, a menu or a flyout.
bool moveFocusWithoutKeyboard(TraversalDirection direction) {
  final focus = FocusManager.instance.primaryFocus;
  if (focus == null) return false;
  var crossing = _lastCrossing;
  // The control that was left can be gone, disabled or covered by now.
  if (crossing != null &&
      !(identical(crossing.to, focus) &&
          crossing.from.canRequestFocus &&
          shellRegionOf(crossing.from) != null &&
          scopeShownOver(crossing.from) == null)) {
    crossing = null;
    _lastCrossing = null;
  }
  if (crossing != null && direction == _opposite(crossing.direction)) {
    focusWithoutKeyboard(crossing.from);
    _lastCrossing = (from: focus, to: crossing.from, direction: direction);
    return true;
  }
  var moved = focus.focusInDirection(direction);
  if (!moved) {
    final outside = _nearestInOtherRegion(focus, direction);
    outside?.requestFocus();
    moved = outside != null;
  }
  final to = focusedLeaf();
  // A direction with nothing that way leaves the focus, and the way back
  // from it, as they were.
  if (!identical(to, focus)) {
    _lastCrossing = null;
    if (moved && to is! FocusScopeNode) {
      final from = shellRegionOf(focus);
      if (from != null && from != (shellRegionOf(to) ?? from)) {
        _lastCrossing = (from: focus, to: to, direction: direction);
      }
    }
  }
  _keepKeyboardClosed(to);
  return moved;
}

/// The part of the shell [node] is a control of, or null when it is in none:
/// in a dialog, a menu or a flyout, wherever that is shown, or on a screen
/// without the shell.
ShellRegion? shellRegionOf(FocusNode node) {
  final context = node.context;
  if (context == null) return null;
  _RegionMarker? marker;
  for (final ancestor in node.ancestors) {
    if (ancestor is _RegionMarker) {
      marker = ancestor;
      break;
    }
  }
  if (marker == null) return null;
  // A region with a navigator shows pages, and what a page opens is shown by
  // the same navigator: a menu as a route over the page, a sub-menu as an
  // overlay beside it. Only the controls of the page itself belong to the
  // region.
  var navigator = context.findAncestorStateOfType<NavigatorState>();
  while (navigator != null && navigator.focusNode.ancestors.contains(marker)) {
    final top = _topRoute(navigator);
    final scope = top is ModalRoute && top.opaque ? _scopeOf(top) : null;
    if (scope == null || !node.ancestors.contains(scope)) return null;
    navigator = navigator.context.findAncestorStateOfType<NavigatorState>();
  }
  return marker.region;
}

/// Moves the focus to [region]: to the control inside a
/// [DirectionalInitialFocus] there, or to its first control in reading order.
/// Returns false when the region is not shown or has nothing to focus.
bool focusShellRegion(ShellRegion region) {
  for (final marker in _regionMarkers()) {
    if (marker.region != region) continue;
    final scope = marker.nearestScope;
    if (scope == null) continue;
    final target = _preferredUnder(marker, scope);
    if (target == null || scopeShownOver(target) != null) continue;
    focusWithoutKeyboard(target);
    return true;
  }
  return false;
}

Iterable<_RegionMarker> _regionMarkers() =>
    FocusManager.instance.rootScope.descendants.whereType<_RegionMarker>();

/// Whether [node] has a place on the screen that can be measured.
bool _isLaidOut(FocusNode node) {
  final context = node.context;
  if (context == null || !context.mounted) return false;
  final object = context.findRenderObject();
  return object is RenderBox && object.attached && object.hasSize;
}

/// The control nearest to [focus] in [direction] among those of the other
/// parts of the shell that nothing is shown over. Null when there is none, and
/// when [focus] is not in a part of the shell.
FocusNode? _nearestInOtherRegion(
  FocusNode focus,
  TraversalDirection direction,
) {
  final down = direction == TraversalDirection.down;
  // The parts of the shell lie over one another in a stack, so where they are
  // does not tell how they are joined: a tile of the page can be to the right
  // of the last button of the playback bar.
  if (!down && direction != TraversalDirection.up) return null;
  final region = shellRegionOf(focus);
  if (region == null || !_isLaidOut(focus)) return null;
  final from = focus.rect;
  FocusNode? nearest;
  var nearestDistance = double.infinity;
  for (final marker in _regionMarkers()) {
    if (marker.region == region) continue;
    for (final node in marker.traversalDescendants) {
      if (node is FocusScopeNode || !_isLaidOut(node)) continue;
      final to = node.rect;
      // How far the control lies ahead in the direction, and how far off to
      // the side it is. One that is straight ahead wins over a nearer one that
      // is off to the side.
      final ahead = down ? to.top - from.bottom : from.top - to.bottom;
      final aside = _gap(from.left, from.right, to.left, to.right);
      if (ahead < -1) continue;
      final distance = ahead + aside * 2;
      if (distance >= nearestDistance) continue;
      if (shellRegionOf(node) == null || scopeShownOver(node) != null) continue;
      nearest = node;
      nearestDistance = distance;
    }
  }
  return nearest;
}

/// The distance between the ranges [aStart]..[aEnd] and [bStart]..[bEnd], zero
/// when they overlap.
double _gap(double aStart, double aEnd, double bStart, double bEnd) {
  if (bStart > aEnd) return bStart - aEnd;
  if (aStart > bEnd) return aStart - bEnd;
  return 0;
}

/// The control of [scope] whose place on the screen is nearest to [rect], for
/// when the control that was there is gone. Null when [scope] has no control.
FocusNode? nearestFocusIn(FocusScopeNode scope, Rect rect) {
  FocusNode? nearest;
  var nearestDistance = double.infinity;
  for (final node in scope.traversalDescendants) {
    if (node is FocusScopeNode || !_isLaidOut(node)) continue;
    final distance = (node.rect.center - rect.center).distanceSquared;
    if (distance >= nearestDistance) continue;
    nearest = node;
    nearestDistance = distance;
  }
  return nearest;
}

/// The place of [node] on the screen, or null when it has none yet.
Rect? focusRectOf(FocusNode node) => _isLaidOut(node) ? node.rect : null;

/// The route [navigator] shows on top.
Route<dynamic>? _topRoute(NavigatorState navigator) {
  Route<dynamic>? top;
  navigator.popUntil((route) {
    top = route;
    return true;
  });
  return top;
}

/// The focus scope of what [route] shows, or null before it is built.
FocusScopeNode? _scopeOf(ModalRoute<dynamic> route) {
  final shown = route.subtreeContext;
  if (shown == null) return null;
  return Focus.maybeOf(
    shown,
    scopeOk: true,
    createDependency: false,
  )?.nearestScope;
}

/// The scope of the dialog, menu or page that is shown over [focus], or
/// null when nothing is shown over it.
///
/// A page under a dialog can still ask for the focus, for example when it
/// finishes loading, and would take the remote away from the dialog.
///
/// What is put on a navigator's overlay without a route, such as the
/// suggestions of a text box, is over the routes of that navigator and not
/// under the top one.
FocusScopeNode? scopeShownOver(FocusNode focus) {
  final context = focus.context;
  if (context == null) return null;
  FocusScopeNode? shownOver;
  // The outermost navigator is looked at last, so that what it shows wins.
  var navigator = Navigator.maybeOf(context);
  while (navigator != null) {
    final route = _topRoute(navigator);
    final scope = route is ModalRoute ? _scopeOf(route) : null;
    if (scope != null &&
        !identical(focus, scope) &&
        !focus.ancestors.contains(scope) &&
        _isUnder(context, scope, navigator.overlay)) {
      shownOver = scope;
    }
    navigator = navigator.context.findAncestorStateOfType<NavigatorState>();
  }
  return shownOver;
}

/// One of the layers an overlay draws, and the element that holds them all in
/// the order they are drawn.
typedef _Layer = ({Element layer, Element layers});

/// The layer of [overlay] that [context] is shown in, or null when it is in
/// none.
_Layer? _layerOf(BuildContext context, BuildContext overlay) {
  Element? layer;
  Element? layers;
  var found = false;
  context.visitAncestorElements((element) {
    found = identical(element, overlay);
    if (found) return false;
    layer = layers;
    layers = element;
    return true;
  });
  final inner = layer;
  final outer = layers;
  if (!found || inner == null || outer == null) return null;
  return (layer: inner, layers: outer);
}

/// Whether [context] is in a layer of [overlay] that is drawn under the one
/// [top], the scope of a route, is in.
///
/// The routes of a navigator stay in their order in its overlay, with every
/// layer that was put there without a route over them.
bool _isUnder(BuildContext context, FocusScopeNode top, OverlayState? overlay) {
  final topContext = top.context;
  if (overlay == null || topContext == null) return true;
  final own = _layerOf(context, overlay.context);
  final other = _layerOf(topContext, overlay.context);
  if (own == null || other == null) return true;
  if (identical(own.layer, other.layer)) return false;
  Element? lower;
  own.layers.visitChildren((layer) {
    if (lower != null) return;
    if (identical(layer, own.layer) || identical(layer, other.layer)) {
      lower = layer;
    }
  });
  return identical(lower, own.layer);
}

/// Takes away what makes a text field open the keyboard as it gains the focus
/// that [node] has just asked for. Does nothing for other controls.
void _keepKeyboardClosed(FocusNode node) {
  final field = node.context?.findAncestorStateOfType<EditableTextState>();
  if (field == null) return;
  // The field opens the keyboard while its node holds the token every focus
  // request hands out.
  node.consumeKeyboardToken();
  // A field without a caret places one as it gains the focus, and opens the
  // keyboard for that as it does for a tap.
  final controller = field.widget.controller;
  if (!controller.selection.isValid) {
    controller.selection = TextSelection.collapsed(
      offset: controller.text.length,
    );
  }
}

/// The control a newly shown [scope] focuses first: the first one in reading
/// order inside a [DirectionalInitialFocus] when there is one, and the first
/// one in reading order otherwise. Null when nothing in [scope] can be focused.
FocusNode? initialFocusIn(FocusScopeNode scope) =>
    _preferredUnder(scope, scope);

FocusNode? _preferredUnder(FocusNode root, FocusScopeNode scope) {
  for (final marker in root.descendants.whereType<_InitialFocusMarker>()) {
    if (!marker.enabled) continue;
    final preferred = _firstInReadingOrder(marker.traversalDescendants, scope);
    if (preferred != null) return preferred;
  }
  return _firstInReadingOrder(root.traversalDescendants, scope);
}

/// The control first in reading order among those under [ancestor] in the
/// focus scope of [context]. Null when there is none.
FocusNode? firstFocusUnder(BuildContext context, Element ancestor) {
  final scope = FocusScope.of(context);
  bool isUnderAncestor(FocusNode node) {
    var found = false;
    node.context?.visitAncestorElements((element) {
      found = identical(element, ancestor);
      return !found;
    });
    return found;
  }

  return _firstInReadingOrder(
    scope.traversalDescendants.where(isUnderAncestor),
    scope,
  );
}

FocusNode? _firstInReadingOrder(
  Iterable<FocusNode> nodes,
  FocusScopeNode scope,
) {
  // Reading order is read from where the controls are, and a page that is
  // kept under another one may never have been laid out.
  final controls = nodes
      .where((node) => node is! FocusScopeNode && _isLaidOut(node))
      .toList();
  if (controls.isEmpty) return null;
  return ReadingOrderTraversalPolicy()
      .sortDescendants(controls, scope)
      .firstOrNull;
}

class _InitialFocusMarker extends FocusNode {
  _InitialFocusMarker()
    : super(
        canRequestFocus: false,
        skipTraversal: true,
        debugLabel: 'DirectionalInitialFocus',
      );

  bool enabled = true;
}

/// Marks [child] as the control a dialog focuses first on a device driven by a
/// remote, in place of the first control in reading order. It is also the
/// control [focusShellRegion] focuses in a part of the shell. On other devices
/// it is [child] itself.
///
/// A confirmation whose first action is destructive wraps its safe action in
/// this, so that a stray press of Select does not destroy anything.
class DirectionalInitialFocus extends StatefulWidget {
  const DirectionalInitialFocus({
    super.key,
    this.enabled = true,
    required this.child,
  });

  /// Whether [child] is preferred now. One of several controls can be marked
  /// this way, such as the link of the page that is shown, without the
  /// controls being rebuilt as the mark moves.
  final bool enabled;

  /// The control to prefer, or what holds it.
  final Widget child;

  @override
  State<DirectionalInitialFocus> createState() =>
      _DirectionalInitialFocusState();
}

class _DirectionalInitialFocusState extends State<DirectionalInitialFocus> {
  _InitialFocusMarker? _marker;

  @override
  void dispose() {
    _marker?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!usesDirectionalInput) return widget.child;
    final marker = _marker ??= _InitialFocusMarker();
    marker.enabled = widget.enabled;
    return Focus(
      focusNode: marker,
      canRequestFocus: false,
      skipTraversal: true,
      includeSemantics: false,
      child: widget.child,
    );
  }
}

class _RegionMarker extends FocusNode {
  _RegionMarker(this.region)
    : super(
        canRequestFocus: false,
        skipTraversal: true,
        debugLabel: 'DirectionalRegion',
      );

  ShellRegion region;
}

/// Marks [child] as one of the parts of the main shell: the navigation bar,
/// the page or the playback bar. On a device driven by a remote, up or down
/// when the focus cannot follow it inside one part leads to the nearest
/// control of another. On other devices it is [child] itself.
///
/// Only these parts are joined this way, so the focus never leaves a dialog, a
/// menu or a flyout for what is behind it.
class DirectionalRegion extends StatefulWidget {
  const DirectionalRegion({
    super.key,
    required this.region,
    required this.child,
  });

  /// Which part of the shell [child] is.
  final ShellRegion region;

  /// The part of the shell.
  final Widget child;

  @override
  State<DirectionalRegion> createState() => _DirectionalRegionState();
}

class _DirectionalRegionState extends State<DirectionalRegion> {
  _RegionMarker? _marker;

  @override
  void dispose() {
    _marker?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!usesDirectionalInput) return widget.child;
    final marker = _marker ??= _RegionMarker(widget.region);
    marker.region = widget.region;
    return Focus(
      focusNode: marker,
      canRequestFocus: false,
      skipTraversal: true,
      includeSemantics: false,
      // Flutter looks for the next control among all those under the scope of
      // the focused one, the scopes inside it included. The bars are beside
      // the page in the scope of the app, so without a scope of their own
      // every direction would lead from them into the page. The page is left
      // as it is: its navigator gives each page a scope, and hands a new page
      // the focus through the scope around itself.
      child: widget.region == ShellRegion.content
          ? widget.child
          : FocusScope(includeSemantics: false, child: widget.child),
    );
  }
}
