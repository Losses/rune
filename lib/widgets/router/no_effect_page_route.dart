import 'package:fluent_ui/fluent_ui.dart';

import '../../config/route_paths.dart';
import 'router_modal_barrier_fix.dart';

class NoEffectPageRoute<T> extends PageRoute<T> with NoEffectRouteTransitionMixin<T> {
  NoEffectPageRoute({
    required this.builder,
    super.settings,
    this.maintainState = true,
    super.fullscreenDialog,
    super.allowSnapshotting = true,
    super.barrierDismissible = false,
  }) {
    assert(opaque);
  }

  final WidgetBuilder builder;

  @override
  Widget buildContent(BuildContext context) => builder(context);

  @override
  final bool maintainState;

  @override
  String get debugLabel => '${super.debugLabel}(${settings.name})';
}

/// An ordinary page in the navigator below Rune's persistent header and player.
///
/// Its transparent barrier still handles pointer events, but must not block
/// the semantic nodes painted before the navigator in RuneStack. Root pages
/// and popup routes keep Flutter's modal barrier and its accessibility scope.
class RuneContentPageRoute<T> extends NoEffectPageRoute<T> {
  RuneContentPageRoute({
    required super.builder,
    super.settings,
    Duration? transitionDuration,
    Duration? reverseTransitionDuration,
  }) : _transitionDuration = transitionDuration,
       _reverseTransitionDuration = reverseTransitionDuration;

  final Duration? _transitionDuration;
  final Duration? _reverseTransitionDuration;

  @override
  Duration get transitionDuration =>
      _transitionDuration ?? super.transitionDuration;

  @override
  Duration get reverseTransitionDuration =>
      _reverseTransitionDuration ?? _transitionDuration ?? super.reverseTransitionDuration;

  @override
  Widget buildModalBarrier() =>
      ExcludeSemantics(child: super.buildModalBarrier());
}

mixin NoEffectRouteTransitionMixin<T> on PageRoute<T> {
  @protected
  Widget buildContent(BuildContext context);

  @override
  Duration get transitionDuration => const Duration(milliseconds: 0);

  @override
  Color? get barrierColor => null;

  @override
  String? get barrierLabel => null;

  @override
  bool canTransitionTo(TransitionRoute<dynamic> nextRoute) {
    return settings.name == historyRoute &&
        nextRoute.settings.name == historyCosmosRoute;
  }

  @override
  Widget buildPage(
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
  ) {
    final Widget result = buildContent(context);
    return Semantics(
      scopesRoute: true,
      explicitChildNodes: true,
      child: RouterModalBarrierFix(result),
    );
  }

  @override
  Widget buildTransitions(BuildContext context, Animation<double> animation,
      Animation<double> secondaryAnimation, Widget child) {
    // Transition here
    return child;
  }
}
