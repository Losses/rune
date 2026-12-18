import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../providers/responsive_providers.dart';
import '../../providers/status.dart';
import '../../utils/kept_clear.dart';
import '../../utils/l10n.dart';
import '../../utils/router/history.dart';
import '../../utils/router/modal_route_entry.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/navigation_bar/page_chrome.dart';
import '../../widgets/no_shortcuts.dart';
import 'history_entity.dart';
import 'history_route_parameters.dart';
import 'widgets/history_metro.dart';

/// Opens a local stack of artists, albums and tracks. The current panorama
/// stays mounted at the same scroll position, underneath the flyout.
Future<void> showHistoryEntity(HistoryEntityParameter parameter) async {
  if ($history.hasModalNamed(historyEntityRoute)) return;
  final navigation = $state();
  final context = navigation.context;
  final route = _EntityRoute(
    parameter,
    label: S.of(context).close,
    reduced:
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context),
  );
  final entry = ModalRouteEntry(
    name: historyEntityRoute,
    arguments: parameter,
    pop: () {
      if (!navigation.mounted) return;
      final root = Navigator.maybeOf(navigation.context, rootNavigator: true);
      if (root != null && root != navigation && root.canPop()) {
        unawaited(root.maybePop());
        return;
      }
      if (route.isCurrent) unawaited(navigation.maybePop());
    },
  );
  $history.pushModal(entry);
  _Destination? destination;
  try {
    destination = await navigation.push<_Destination>(route);
  } finally {
    $history.remove(entry);
  }
  if (destination == null || !navigation.mounted || !$hasLibraryNavigator) {
    return;
  }
  if (destination.calendar) {
    $push(
      historyCalendarRoute,
      arguments: HistoryCalendarParameter(selectedDate: destination.key),
    );
  } else {
    $push(
      historyCosmosRoute,
      arguments: HistoryCosmosParameter(
        initialMode: 'nearby',
        focusTrackKey: destination.key,
      ),
    );
  }
}

typedef _Destination = ({bool calendar, String key});

class _EntityRoute extends PopupRoute<_Destination> {
  _EntityRoute(this.parameter, {required this.label, required this.reduced})
    : super(
        settings: RouteSettings(name: historyEntityRoute, arguments: parameter),
        traversalEdgeBehavior: TraversalEdgeBehavior.closedLoop,
        requestFocus: true,
      );

  final HistoryEntityParameter parameter;
  final String label;
  final bool reduced;

  @override
  bool get barrierDismissible => true;
  @override
  String get barrierLabel => label;
  @override
  Color? get barrierColor => null;
  @override
  Duration get transitionDuration =>
      reduced ? Duration.zero : const Duration(milliseconds: 360);
  @override
  Duration get reverseTransitionDuration =>
      reduced ? Duration.zero : const Duration(milliseconds: 210);

  void _close([_Destination? destination]) {
    if (isCurrent) navigator?.pop<_Destination>(destination);
  }

  // The playback bar stays lit and interactive. The floating disk sits
  // above the navigator, so the flyout and scrim must extend behind it.
  EdgeInsets _player(BuildContext context) {
    final chrome = pageChromeOf(context);
    return EdgeInsets.only(
      bottom: math.max(
        MediaQuery.viewInsetsOf(context).bottom,
        chrome.controller + context.keptClear.bottom,
      ),
    );
  }

  @override
  Widget buildModalBarrier() {
    return Builder(
      builder: (context) {
        // Only an open modal dims its owner. Follow live theme changes even
        // if the user switches appearance without closing this route.
        final smoke = FluentTheme.of(context).resources.smokeFillColorDefault;
        return Padding(
          padding: _player(context),
          child: AnimatedModalBarrier(
            color: animation!.drive(
              ColorTween(begin: smoke.withAlpha(0), end: smoke).chain(
                CurveTween(
                  curve: const Interval(0, 260 / 360, curve: Curves.easeOut),
                ),
              ),
            ),
            dismissible: true,
            semanticsLabel: label,
            onDismiss: _close,
          ),
        );
      },
    );
  }

  @override
  Widget buildPage(
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
  ) {
    final chrome = pageChromeOf(context);
    final safe = context.keptClear;
    final diskVisible =
        chrome.disk != EdgeInsets.zero &&
        !context.select<ScreenSizeProvider, bool>(
          (provider) => smallerThanWatch(provider.screenSize),
        ) &&
        !context.select<PlaybackStatusProvider?, bool>(
          (provider) => provider?.notReady ?? false,
        );
    final disk = diskVisible ? chrome.disk : EdgeInsets.zero;
    return Padding(
      padding: _player(context),
      child: LayoutBuilder(
        builder: (context, bounds) {
          final compact =
              bounds.maxHeight - disk.bottom - chrome.header - safe.top < 660;
          final width = compact ? 460.0 : 560.0;
          final inset = math.max(
            0.0,
            safe.left -
                math.max(
                  0.0,
                  bounds.maxWidth - width - disk.right - safe.right,
                ),
          );
          return Align(
            alignment: Alignment.topRight,
            child: SizedBox(
              key: const ValueKey('history-entity-surface'),
              width: width + safe.right + inset + disk.right,
              height: double.infinity,
              child: Acrylic(
                child: Padding(
                  padding: EdgeInsets.fromLTRB(
                    inset,
                    safe.top,
                    safe.right + disk.right,
                    disk.bottom,
                  ),
                  child: Semantics(
                    key: const ValueKey('history-entity-flyout'),
                    scopesRoute: true,
                    namesRoute: true,
                    explicitChildNodes: true,
                    label: parameter.displayName,
                    child: NoShortcuts(
                      HistoryEntityPage(
                        parameter: parameter,
                        compact: compact,
                        onClose: _close,
                        onLocate: (key) => _close((calendar: false, key: key)),
                        onCalendar: (key) => _close((calendar: true, key: key)),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  @override
  Widget buildTransitions(
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
    Widget child,
  ) {
    if (reduced ||
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      return child;
    }
    final progress = animation.drive(CurveTween(curve: HistoryMetro.ease));
    return FadeTransition(
      opacity: progress,
      child: AnimatedBuilder(
        animation: progress,
        builder: (context, child) => Transform.translate(
          offset: Offset(120 * (1 - progress.value), 0),
          child: child,
        ),
        child: child,
      ),
    );
  }
}
