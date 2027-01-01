import 'package:fluent_ui/fluent_ui.dart' hide Page;

import '../../utils/router/router_transition_parameter.dart';
import 'scale_fade_container.dart';
import 'utils/transition_calculatior.dart';

/// Tells the pages of the library navigator when a page above them is popped.
final RouteObserver<ModalRoute<void>> routerAnimationObserver =
    RouteObserver<ModalRoute<void>>();

/// Where the box of [context] rests in [ancestor], as if the transition of the
/// page it is on had ended: the transition only paints the page moved, faded
/// and scaled. Null outside a page.
Offset? restingPositionInPage(BuildContext context, RenderObject ancestor) {
  final page = context.findAncestorStateOfType<_RouterAnimationState>();
  if (page == null) return null;
  // The box around the transition, and the page inside it.
  final outer = page.context.findRenderObject();
  final inner = page._content.currentContext?.findRenderObject();
  final box = context.findRenderObject();
  if (outer is! RenderBox || inner is! RenderBox || box is! RenderBox) {
    return null;
  }
  return outer.localToGlobal(Offset.zero, ancestor: ancestor) +
      box.localToGlobal(Offset.zero, ancestor: inner);
}

class RouterAnimation extends StatefulWidget {
  const RouterAnimation(
    this.child, {
    this.route,
    this.opaqueBackdropColor,
    this.curve = Curves.easeOutQuint,
    super.key,
  });

  final Widget child;

  /// The route this page is the content of, to hear when a page above it is
  /// popped. Looked up from the context it was not given, which would also
  /// rebuild the page whenever a dialog opens over it.
  final ModalRoute<void>? route;

  /// Optional opaque background used immediately during horizontal sibling
  /// slides (e.g. `kCosmosBackdropColor` when sliding to/from Cosmos).
  final Color? opaqueBackdropColor;

  /// Easing curve used for the route transition.
  final Curve curve;

  @override
  State<RouterAnimation> createState() => _RouterAnimationState();
}

class _RouterAnimationState extends State<RouterAnimation>
    with TickerProviderStateMixin, RouteAware {
  late AnimationController _animationController;

  String? from;
  String? to;

  // The transition this page last played, to tell a new one from the same.
  RouterTransitionParameter? _animatedWith;
  ModalRoute<void>? _subscribedRoute;
  bool _hasPlayedInitialAnimation = false;

  // The page inside the transition, for [restingPositionInPage].
  final GlobalKey _content = GlobalKey();

  late RouteRelation relation;

  RouterTransitionParameter? _readTransitionParameter(ModalRoute<void>? route) {
    final routeArgs = route?.settings.arguments;
    if (routeArgs is RouterTransitionParameter) return routeArgs;
    return getRouterTransitionParameter();
  }

  @override
  void initState() {
    super.initState();
    _animationController = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 300),
    );
    final transition = _readTransitionParameter(widget.route);
    if (transition != null) {
      from = transition.from;
      to = transition.to;
    }
    _animatedWith = transition;
    relation = $transition.compareRoute(from, to);
    _syncRouteSubscription(widget.route);
  }

  @override
  void didUpdateWidget(covariant RouterAnimation oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.route, widget.route)) {
      _syncRouteSubscription(widget.route ?? ModalRoute.of(context));
    }
  }

  void _syncRouteSubscription(ModalRoute<void>? route) {
    if (identical(_subscribedRoute, route)) return;
    if (_subscribedRoute != null) {
      routerAnimationObserver.unsubscribe(this);
    }
    _subscribedRoute = route;
    if (route != null) {
      routerAnimationObserver.subscribe(this, route);
    }
  }

  void _playEntranceAnimation() {
    final disableAnimations =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    if (disableAnimations) {
      _animationController.value = 1.0;
    } else {
      _animationController.reset();
      _animationController.forward();
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();

    final route = widget.route ?? ModalRoute.of(context);
    _syncRouteSubscription(route);

    if (!_hasPlayedInitialAnimation) {
      _hasPlayedInitialAnimation = true;
      final transition = _readTransitionParameter(route);
      if (transition != null && !identical(transition, _animatedWith)) {
        _animatedWith = transition;
        from = transition.from;
        to = transition.to;
      }
      relation = $transition.compareRoute(from, to);
      if (!MainContentRevealScope.isRevealed(context)) {
        // ScaleFadeContainer owns the cold-start reveal; avoid stacking a
        // hidden route entrance animation underneath it.
        _animationController.value = 1.0;
      } else {
        _playEntranceAnimation();
      }
    }
  }

  /// A page above this one was popped. Sync the transition metadata without
  /// resetting and replaying the full entrance animation on an already-loaded
  /// route, so returning to a settled page does not flicker.
  @override
  void didPopNext() {
    final transition = getRouterTransitionParameter();
    if (transition == null || identical(transition, _animatedWith)) return;
    _animatedWith = transition;
    setState(() {
      from = transition.from;
      to = transition.to;
      relation = $transition.compareRoute(from, to);
    });
    if (_hasPlayedInitialAnimation) {
      if (_animationController.value != 1.0) {
        _animationController.value = 1.0;
      }
      return;
    }
    _hasPlayedInitialAnimation = true;
    _playEntranceAnimation();
  }

  @override
  void dispose() {
    if (_subscribedRoute != null) {
      routerAnimationObserver.unsubscribe(this);
      _subscribedRoute = null;
    }
    _animationController.dispose();
    super.dispose();
  }

  Widget _applyAnimation(Widget child, RouteRelation relation) {
    const distance = 0.1;
    final curve = widget.curve;

    Animation<T> animate<T>(Tween<T> tween) {
      return _animationController.drive(tween.chain(CurveTween(curve: curve)));
    }

    Offset slideFrom = Offset.zero;
    double fadeFrom = 1;
    double scaleFrom = 1;

    switch (relation) {
      case RouteRelation.parent:
        slideFrom = const Offset(0, -distance);
        fadeFrom = 0;
      case RouteRelation.child:
        slideFrom = const Offset(0, distance);
        fadeFrom = 0;
      case RouteRelation.sameLevelAhead:
        slideFrom = const Offset(-distance, 0);
      case RouteRelation.sameLevelBehind:
        slideFrom = const Offset(distance, 0);
      case RouteRelation.same:
        break;
      case RouteRelation.crossLevel:
        scaleFrom = 1.1;
        fadeFrom = 0;
    }

    // Keep the exact same widget hierarchy for every relation and frame so
    // non-Cosmos routes keep translucent Mica and never reparent at completion.
    final framedChild = ColoredBox(
      color: widget.opaqueBackdropColor ?? Colors.transparent,
      child: child,
    );

    // The same widgets for every relation, so that a page revealed with
    // another relation than it was opened with keeps its state.
    return SlideTransition(
      position: animate(Tween<Offset>(begin: slideFrom, end: Offset.zero)),
      child: FadeTransition(
        opacity: animate(Tween<double>(begin: fadeFrom, end: 1)),
        child: ScaleTransition(
          scale: animate(Tween<double>(begin: scaleFrom, end: 1)),
          child: framedChild,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return _applyAnimation(
      KeyedSubtree(key: _content, child: widget.child),
      relation,
    );
  }
}
