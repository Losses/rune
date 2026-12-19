import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../config/route_paths.dart';
import '../../screens/settings_home/settings_home.dart';
import '../../utils/dialogs/show_history_period_dialog.dart'
    show showHistoryPeriodDialog;
import '../../utils/history/history_formatters.dart';
import '../../utils/history/history_layout.dart';
import '../../utils/kept_clear.dart';
import '../../utils/l10n.dart';
import '../../utils/settings_manager.dart';
import '../../utils/router/navigation.dart';
import '../../utils/router/history.dart';
import '../../utils/router/route_entry.dart';
import '../../utils/navigation/header_parent.dart';
import '../../utils/navigation/navigation_item.dart';
import '../../utils/navigation/utils/escape_from_search.dart';
import '../../config/navigation_query.dart';
import '../../widgets/smooth_horizontal_scroll.dart';
import '../../widgets/navigation_bar/navigation_back_button.dart';
import '../../providers/history_scope.dart';
import '../../providers/router_path.dart';
import '../../utils/native_window_metrics.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/linux_custom_window_controls.dart';

import '../ax_reveal/ax_reveal.dart';
import '../rune_clickable.dart';

import 'constants/navigation_bar_height.dart';
import 'page_chrome.dart';
import 'parent_link.dart';
import 'slibing_link.dart';
import 'flip_animation_manager.dart';

const List<NavigationItem> emptySlibings = [];

enum _ParentTransitionDirection { none, push, pop }

class _HeaderSnapshot {
  final String? path;
  final bool isZune;
  final NavigationItem? current;
  final NavigationItem? parent;
  final RouteEntry? opener;
  final RouteEntry? page;
  final List<NavigationItem> validSlibings;

  const _HeaderSnapshot({
    required this.path,
    required this.isZune,
    required this.current,
    required this.parent,
    required this.opener,
    required this.page,
    required this.validSlibings,
  });
}

class NavigationBar extends StatefulWidget {
  final String? path;

  const NavigationBar({super.key, required this.path});

  @override
  NavigationBarState createState() => NavigationBarState();
}

class NavigationBarState extends State<NavigationBar> {
  static const Duration _parentEntranceDuration = Duration(milliseconds: 300);
  static const Duration _parentExitDuration = Duration(milliseconds: 100);
  static const Curve _fluentDecelerateMax = Cubic(0.1, 0.9, 0.2, 1.0);

  _HeaderSnapshot? _snapshot;
  _ParentTransitionDirection _lastParentTransition =
      _ParentTransitionDirection.none;
  bool _incomingParentWillFly = false;
  String? _incomingChildFlightPath;
  bool _isMysterious = false;
  StreamSubscription? _mysteriousSubscription;

  @override
  void initState() {
    super.initState();
    _loadMysterious();
    _mysteriousSubscription = SettingsManager().listenValue<bool>(
      SettingsHomePage.mysteriousKey,
      (value) {
        if (!mounted) return;
        _updateMysterious(value == true);
      },
    );
  }

  Future<void> _loadMysterious() async {
    try {
      final value = await SettingsManager().getValue<bool>(
        SettingsHomePage.mysteriousKey,
      );
      if (!mounted) return;
      _updateMysterious(value == true);
    } catch (_) {
      // Ignore in test environments where path_provider is not mocked.
    }
  }

  void _updateMysterious(bool next) {
    if (_isMysterious == next) return;
    setState(() {
      _isMysterious = next;
      if (_snapshot != null) {
        _snapshot = _computeSnapshot(
          _snapshot!.path,
          _snapshot!.isZune,
          _isMysterious,
        );
      }
    });
  }

  @override
  void dispose() {
    _mysteriousSubscription?.cancel();
    super.dispose();
  }

  _HeaderSnapshot _computeSnapshot(
    String? path,
    bool isZune,
    bool isMysterious,
  ) {
    final row = headerRow(path, $history, isZune);
    final parent = headerParent(path, $history, isZune);
    final opener = headerOpener(path, $history, isZune);
    final page = $history.currentPage;
    final slibings = row.links?.where((x) => !x.hidden).toList();
    final baseSlibings = slibings ?? emptySlibings;
    final validSlibings = baseSlibings.where((x) {
      if (!isZune && x.zuneOnly) return false;
      if (x.mysteriousOnly && !isMysterious && x != row.current) return false;
      return true;
    }).toList();

    return _HeaderSnapshot(
      path: path,
      isZune: isZune,
      current: row.current,
      parent: parent,
      opener: opener,
      page: page,
      validSlibings: validSlibings,
    );
  }

  void _syncHeaderState({required String? path, required bool isZune}) {
    final previous = _snapshot;
    final next = _computeSnapshot(path, isZune, _isMysterious);
    if (previous != null) {
      if (previous.path != next.path) {
        _onRouteChanged(previous, next);
      } else if (previous.parent?.path != next.parent?.path ||
          !identical(previous.opener, next.opener)) {
        _lastParentTransition = _ParentTransitionDirection.none;
        _incomingParentWillFly = false;
        _incomingChildFlightPath = null;
      }
    }
    _snapshot = next;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final isZune = Provider.of<ResponsiveProvider>(
      context,
    ).smallerOrEqualTo(DeviceType.zune);
    final routerPath = Provider.of<RouterPathProvider>(context).path;
    _syncHeaderState(path: widget.path ?? routerPath, isZune: isZune);
  }

  @override
  void didUpdateWidget(covariant NavigationBar oldWidget) {
    super.didUpdateWidget(oldWidget);
    final isZune = Provider.of<ResponsiveProvider>(
      context,
      listen: false,
    ).smallerOrEqualTo(DeviceType.zune);
    final routerPath = Provider.of<RouterPathProvider>(
      context,
      listen: false,
    ).path;
    _syncHeaderState(path: widget.path ?? routerPath, isZune: isZune);
  }

  void _onRouteChanged(_HeaderSnapshot previous, _HeaderSnapshot next) {
    final previousPath = previous.path;
    final currentPath = next.path;
    final isZune = next.isZune;

    if (previousPath != null && currentPath != previousPath) {
      final previousItem = navigationQuery.getItem(previousPath, isZune);
      final currentItem = navigationQuery.getItem(currentPath, isZune);

      if (previousItem != null && currentItem != null) {
        // A title that names a page of history names that page and no other
        // with its path: an artist opened over an album titled with another
        // artist is no return to that one, and closing it opens no album.
        final opener = next.opener;
        if (next.parent?.path == previousPath &&
            (opener == null || identical(opener, previous.page))) {
          // parent to child
          _lastParentTransition = _ParentTransitionDirection.push;
          _incomingParentWillFly = true;
          _incomingChildFlightPath = null;
          playFlipAnimation(
            context,
            'child:$previousPath',
            'title:$previousPath',
          );
          return;
        } else if (previous.parent?.path == currentPath &&
            (previous.opener == null ||
                identical(next.page, previous.opener))) {
          // child to parent
          _lastParentTransition = _ParentTransitionDirection.pop;
          _incomingParentWillFly = false;
          _incomingChildFlightPath = currentPath;
          playFlipAnimation(
            context,
            'title:$currentPath',
            'child:$currentPath',
          );
          return;
        } else if (next.parent?.path == currentPath &&
            previous.parent?.path != currentPath &&
            previous.validSlibings.any((s) => s.path == currentPath)) {
          // sibling promoted into self-parented section header (e.g. /history)
          _lastParentTransition = _ParentTransitionDirection.push;
          _incomingParentWillFly = true;
          _incomingChildFlightPath = null;
          playFlipAnimation(
            context,
            'child:$currentPath',
            'title:$currentPath',
          );
          return;
        } else if (previous.parent?.path == previousPath &&
            next.parent?.path != previousPath &&
            next.validSlibings.any((s) => s.path == previousPath)) {
          // self-parented section header returning to sibling row
          _lastParentTransition = _ParentTransitionDirection.pop;
          _incomingParentWillFly = false;
          _incomingChildFlightPath = previousPath;
          playFlipAnimation(
            context,
            'title:$previousPath',
            'child:$previousPath',
          );
          return;
        }
      }
    }

    _lastParentTransition = _ParentTransitionDirection.none;
    _incomingParentWillFly = false;
    _incomingChildFlightPath = null;
  }

  void _onRouteSelected(NavigationItem route) {
    final currentPath = $router.path;
    if (route.path == currentPath) return;

    final onTap = route.onTap;
    if (onTap != null) {
      onTap(context);
      return;
    }

    $replace(route.path);
  }

  void _onHeaderTap(BuildContext context, NavigationItem? item) {
    final onTap = item?.onTap;

    if (onTap != null) {
      onTap(context);
      return;
    }

    if (item == null) return;
    if (_snapshot?.page != null &&
        !identical(_snapshot!.page, $history.currentPage)) {
      return;
    }

    // Up to the page this one was opened from is back to that page as it was
    // left, scrolled where it was. Another parent opens afresh.
    switch (headerTapAction(item.path, $router.path, $history)) {
      case HeaderTapAction.none:
        return;
      case HeaderTapAction.pop:
        $pop();
      case HeaderTapAction.popTo:
        if (!$popTo(item.path)) {
          $replace(item.path);
        }
      case HeaderTapAction.replace:
        $replace(item.path);
    }
  }

  playFlipAnimation(BuildContext context, String from, String to) async {
    final flipAnimation = FlipAnimationManager.of(context);
    await flipAnimation?.flipAnimation(from, to);
  }

  @override
  Widget build(BuildContext context) {
    final snapshot = _snapshot!;
    final isZune = snapshot.isZune;
    final path = snapshot.path;

    final bool showTopRightSearchButton =
        !isZune &&
        defaultTargetPlatform != TargetPlatform.windows &&
        !(defaultTargetPlatform == TargetPlatform.linux &&
            context.watch<LinuxCustomWindowControlsProvider>().enabled);
    final isSearch = path == '/search';
    final searchButton = showTopRightSearchButton
        ? AxReveal0(
            child: Semantics(
              button: true,
              label: isSearch
                  ? FluentLocalizations.of(context).closeButtonLabel
                  : FluentLocalizations.of(context).searchLabel,
              child: RuneClickable(
                padding: 12,
                child: Icon(
                  isSearch ? Symbols.close : Symbols.search,
                  size: 24,
                ),
                onPressed: () {
                  if (isSearch) {
                    escapeFromSearch();
                  } else {
                    $push('/search');
                  }
                },
              ),
            ),
          )
        : null;
    final controlsWidth = defaultTargetPlatform == TargetPlatform.macOS
        ? nativeWindowLogicalToLocal(context, 24)
        : 0.0;

    final cosmosPane = path == historyCosmosRoute
        ? context.watch<HistoryScopeProvider?>()?.cosmosPane
        : null;
    if (cosmosPane != null) {
      return ValueListenableBuilder(
        valueListenable: cosmosPane,
        builder: (context, value, _) {
          if (value?.overlay == true) return const SizedBox.shrink();
          return _buildBar(
            context,
            searchButton: searchButton,
            showTopRightSearchButton: showTopRightSearchButton,
            controlsWidth: controlsWidth,
            rightInset: value?.right ?? 0,
          );
        },
      );
    }

    return _buildBar(
      context,
      searchButton: searchButton,
      showTopRightSearchButton: showTopRightSearchButton,
      controlsWidth: controlsWidth,
      rightInset: 0,
    );
  }

  Widget _buildBar(
    BuildContext context, {
    required Widget? searchButton,
    required bool showTopRightSearchButton,
    required double controlsWidth,
    required double rightInset,
  }) {
    final snapshot = _snapshot!;
    final isZune = snapshot.isZune;
    final path = snapshot.path;
    final item = snapshot.current;
    final parent = snapshot.parent;
    final opener = snapshot.opener;
    final validSlibings = snapshot.validSlibings;
    final isSearch = path == '/search';

    final titleFlipKey = 'title:${parent?.path}';
    final disableAnimations =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final parentIdentity = opener != null
        ? '${parent?.path}@${identityHashCode(opener)}'
        : '${parent?.path}';
    final currentParentSlotKey = ValueKey<String>(
      'parent-slot:$parentIdentity',
    );

    final keptClear = context.keptClear;

    final Widget parentWidget = Align(
      alignment: AlignmentGeometry.topLeft,
      child: SmallerOrEqualTo(
        deviceType: DeviceType.fish,
        builder: (context, isFish) {
          if (isFish) {
            return const NavigationBackParent();
          }

          final Widget slotChild = parent != null
              ? Padding(
                  key: currentParentSlotKey,
                  padding: const EdgeInsets.only(right: 12),
                  child: SizedBox(
                    height: navigationTitleHeight(
                      MediaQuery.textScalerOf(context),
                    ),
                    child: ParentLink(
                      key: ValueKey<String>('parent:$parentIdentity'),
                      titleFlipKey: titleFlipKey,
                      text: parent.titleBuilder(context),
                      onPressed: () => _onHeaderTap(context, parent),
                    ),
                  ),
                )
              : SizedBox.shrink(key: currentParentSlotKey);

          return AnimatedSwitcher(
            duration: disableAnimations
                ? Duration.zero
                : _parentEntranceDuration,
            reverseDuration: disableAnimations
                ? Duration.zero
                : _parentExitDuration,
            layoutBuilder: (currentChild, previousChildren) {
              return Stack(
                alignment: Alignment.topLeft,
                clipBehavior: Clip.none,
                children: <Widget>[
                  ...previousChildren,
                  if (currentChild != null) currentChild,
                ],
              );
            },
            transitionBuilder: (child, animation) {
              if (disableAnimations) {
                return child;
              }

              final isCurrent = child.key == currentParentSlotKey;
              final Animation<double> opacity;
              final Animation<Offset> position;

              if (isCurrent) {
                if (_lastParentTransition == _ParentTransitionDirection.pop &&
                    !_incomingParentWillFly) {
                  final slideCurve = CurveTween(
                    curve: const Interval(
                      0.18,
                      1.0,
                      curve: _fluentDecelerateMax,
                    ),
                  );
                  final opacityCurve = CurveTween(
                    curve: const Interval(0.18, 0.85, curve: Curves.easeOut),
                  );
                  opacity = animation.drive(opacityCurve);
                  position = animation.drive(
                    Tween<Offset>(
                      begin: const Offset(0, -0.14),
                      end: Offset.zero,
                    ).chain(slideCurve),
                  );
                } else {
                  opacity = const AlwaysStoppedAnimation<double>(1.0);
                  position = const AlwaysStoppedAnimation<Offset>(Offset.zero);
                }
              } else {
                // Outgoing animation runs in reverse (1.0 -> 0.0). Use linear
                // opacity so rapid back-and-forth re-promotion avoids sharp
                // opacity jumps, while sliding smoothly upward out of the way.
                final exitSlideCurve = CurveTween(
                  curve: Curves.easeOutCubic.flipped,
                );
                opacity = animation;
                position = animation.drive(
                  Tween<Offset>(
                    begin: const Offset(0, -0.22),
                    end: Offset.zero,
                  ).chain(exitSlideCurve),
                );
              }

              return IgnorePointer(
                ignoring: !isCurrent,
                child: FadeTransition(
                  opacity: opacity,
                  child: SlideTransition(position: position, child: child),
                ),
              );
            },
            child: slotChild,
          );
        },
      ),
    );

    final int currentItemIndex = validSlibings.indexWhere(
      (route) => route == item,
    );

    final bool showPeriodScopeTrigger =
        isHistoryPeriodScopedRoute(path) &&
        !historyPeriodInPage(context.watch<ResponsiveProvider>());
    final HistoryScopeProvider? historyScopeProvider = showPeriodScopeTrigger
        ? context.watch<HistoryScopeProvider?>()
        : null;

    final childrenWidget = SmallerOrEqualTo(
      deviceType: DeviceType.fish,
      builder: (context, isFish) {
        final Widget siblingsScroller = SmoothHorizontalScroll(
          key: ValueKey<String>('siblings-scroll:${parent?.path}'),
          builder: (context, scrollController) =>
              NotificationListener<ScrollUpdateNotification>(
                onNotification: (_) {
                  FlipAnimationManager.of(context)?.invalidateCachedPositions();
                  return false;
                },
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  controller: scrollController,
                  padding: isFish
                      ? const EdgeInsets.symmetric(horizontal: 20, vertical: 0)
                      : EdgeInsets.only(
                          left: 20,
                          right: showPeriodScopeTrigger ? 12 : 20,
                        ),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.start,
                    children: validSlibings.toList().asMap().entries.map((
                      entry,
                    ) {
                      final route = entry.value;
                      final index = entry.key;

                      final isIncomingFlightTarget =
                          _lastParentTransition ==
                              _ParentTransitionDirection.pop &&
                          _incomingChildFlightPath == route.path;
                      final distance = currentItemIndex >= 0
                          ? (index - currentItemIndex).abs()
                          : index;
                      final int? delay = isIncomingFlightTarget
                          ? null
                          : 60 + math.min(distance * 45, 225);

                      return SlibingLink(
                        key: ValueKey(
                          '${parent?.path}/${route.linkKey ?? route.path}',
                        ),
                        route: route,
                        isSelected: route == item,
                        // The space below the text is part of the tap target.
                        bottomPadding: isFish ? 12 : 24,
                        delay: delay,
                        onPressed: () => _onRouteSelected(route),
                      );
                    }).toList(),
                  ),
                ),
              ),
        );

        if (!showPeriodScopeTrigger || historyScopeProvider == null) {
          return siblingsScroller;
        }

        final String periodLabel = formatHistoryPeriodScope(
          context,
          historyScopeProvider.scope,
        );
        final typography = FluentTheme.of(context).typography;
        final double trailingRightPadding = showTopRightSearchButton
            ? 60
            : (isFish ? 16 : 20);

        return Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Expanded(child: siblingsScroller),
            Padding(
              padding: EdgeInsets.only(left: 8, right: trailingRightPadding),
              child: Tooltip(
                message: S.of(context).historyPeriodScope,
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    minHeight: 48,
                    maxWidth: isFish ? 140 : 200,
                  ),
                  child: Semantics(
                    button: true,
                    label: '${S.of(context).historyPeriodScope}: $periodLabel',
                    onTap: () => showHistoryPeriodDialog(context),
                    excludeSemantics: true,
                    child: Button(
                      onPressed: () => showHistoryPeriodDialog(context),
                      style: ButtonStyle(
                        padding: WidgetStateProperty.all(
                          const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 5,
                          ),
                        ),
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          const Icon(Symbols.calendar_month, size: 15),
                          const SizedBox(width: 6),
                          Flexible(
                            child: Text(
                              periodLabel,
                              style: typography.caption,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                          const SizedBox(width: 2),
                          const Icon(Symbols.keyboard_arrow_down, size: 16),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ],
        );
      },
    );

    final bool isAndroid =
        !kIsWeb && defaultTargetPlatform == TargetPlatform.android;
    final double topOffset = isAndroid ? keptClear.top : -44 + keptClear.top;

    return Stack(
      children: [
        if (isZune || !isSearch)
          // The titles keep their place under the status bar, the links
          // keep clear of the sides.
          Transform.translate(
            offset: Offset(0, topOffset),
            child: Padding(
              padding: EdgeInsets.only(
                left: keptClear.left + controlsWidth,
                right: keptClear.right + rightInset,
              ),
              child: FocusTraversalGroup(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  mainAxisSize: MainAxisSize.max,
                  children: [parentWidget, childrenWidget],
                ),
              ),
            ),
          ),
        if (searchButton != null)
          Positioned(
            top: 12 + keptClear.top,
            right: 12 + keptClear.right + rightInset,
            child: searchButton,
          ),
      ],
    );
  }
}

class NavigationBackParent extends StatelessWidget {
  const NavigationBackParent({super.key});

  @override
  Widget build(BuildContext context) {
    // The bar around it is already below the status bar.
    return Padding(
      padding: const EdgeInsetsDirectional.only(
        top: navigationBackParentHeight - 60,
      ),
      child: Align(
        alignment: Alignment.centerLeft,
        child: SizedBox(width: 60, height: 60, child: NavigationBackButton()),
      ),
    );
  }
}
