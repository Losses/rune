import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';

import '../../config/route_paths.dart';
import '../../config/routes.dart';
import '../../providers/router_path.dart';
import '../../utils/navigation/utils/navigation_backward.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../widgets/router/router_animation.dart';
import '../../widgets/shortcuts/router_actions_manager.dart';

import '../../providers/visualizer_lab.dart';

import 'edge_swipe_back.dart';
import 'no_effect_page_route.dart';
import 'rune_router_frame_implementation.dart';

@immutable
class RuneWithNavigationBarAndPlaybackControllor extends StatefulWidget {
  static RuneWithNavigationBarAndPlaybackControllorState of(
    BuildContext context,
  ) {
    return context.findAncestorStateOfType<
        RuneWithNavigationBarAndPlaybackControllorState>()!;
  }

  const RuneWithNavigationBarAndPlaybackControllor({
    super.key,
    required this.routeName,
  });

  final String routeName;

  @override
  RuneWithNavigationBarAndPlaybackControllorState createState() =>
      RuneWithNavigationBarAndPlaybackControllorState();
}

final runeWithNavigationBarAndPlaybackControllorNavigatorKey =
    GlobalKey<NavigatorState>();

class RuneWithNavigationBarAndPlaybackControllorState
    extends State<RuneWithNavigationBarAndPlaybackControllor> {
  /// Hands the menus shown on the library's pages their routes.
  final _flyoutRoutes = FlyoutRouteObserver();
  final HeroController _heroController = HeroController();

  @override
  void initState() {
    super.initState();
  }

  @override
  void dispose() {
    _heroController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) async {
        if (didPop) return;
        final previousPath = $router.path;
        final handled = navigationBackward();
        if (!handled &&
            $router.path == previousPath &&
            !kIsWeb &&
            defaultTargetPlatform == TargetPlatform.android) {
          await NavigationShortcutManager.popChannel.invokeMethod<void>(
            'moveTaskToBack',
          );
        }
      },
      child: RuneRouterFrameImplementation(
        child: EdgeSwipeBack(
          // The lab's page handle drags at the left edge.
          enabled: !watchVisualizerLabMode(context),
          child: Navigator(
            key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
            initialRoute: widget.routeName,
            onGenerateRoute: _onGenerateRoute,
            observers: [routerAnimationObserver, _flyoutRoutes, _heroController],
          ),
        ),
      ),
    );
  }

  Route<Widget> _onGenerateRoute(RouteSettings settings) {
    final routeName = settings.name;
    final builder = routes[routeName];
    final isCosmos = routeName == historyCosmosRoute;
    final disableAnimations =
        mounted &&
        (MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    late final RuneContentPageRoute<Widget> route;
    route = RuneContentPageRoute(
      builder: (context) {
        if (builder == null) {
          return Container();
        }
        // Cosmos uses its Hero flight as the sole spatial transition.
        if (isCosmos) {
          return builder(context);
        }
        return RouterAnimation(builder(context), route: route);
      },
      settings: settings,
      transitionDuration: isCosmos && !disableAnimations
          ? const Duration(milliseconds: 420)
          : Duration.zero,
      reverseTransitionDuration: isCosmos && !disableAnimations
          ? const Duration(milliseconds: 320)
          : Duration.zero,
    );
    return route;
  }
}
