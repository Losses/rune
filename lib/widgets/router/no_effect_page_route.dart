import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/navigation/back_action.dart';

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
  RuneContentPageRoute({required super.builder, super.settings});

  @override
  Widget buildModalBarrier() =>
      ExcludeSemantics(child: super.buildModalBarrier());
}

/// The page of an open library, with its header and player, in the app's
/// navigator.
///
/// With a remote, Back at the top level of the library is not handled by the
/// app. The route passes it on instead of taking it, so that the system gets
/// it and leaves to the Home Screen.
class RuneLibraryPageRoute<T> extends NoEffectPageRoute<T> {
  RuneLibraryPageRoute({required super.builder, super.settings});

  @override
  RoutePopDisposition get popDisposition => backBelongsToSystem()
      ? RoutePopDisposition.bubble
      : super.popDisposition;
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
    return false;
    // return (nextRoute is RuneRouteTransitionMixin &&
    //     !nextRoute.fullscreenDialog);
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
