import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../config/navigation.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app_main;
import '../providers/full_screen.dart';
import '../providers/history_scope.dart';
import '../providers/linux_custom_window_controls.dart';
import '../providers/responsive_providers.dart';
import '../providers/router_path.dart';
import '../screens/history/collection/history_picker.dart';
import '../screens/history/collection/history_rankings.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/widgets/cosmos_sidebar.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../utils/dialogs/show_history_period_dialog.dart';
import '../utils/navigation/build_shortcuts.dart';
import '../utils/navigation/controller_action.dart';
import '../utils/navigation/controller_intent.dart';
import '../utils/navigation/escape_action.dart';
import '../utils/navigation/escape_intent.dart';
import '../utils/navigation/header_parent.dart';
import '../utils/navigation/navigation_action.dart';
import '../utils/navigation/navigation_intent.dart';
import '../utils/navigation/navigation_item.dart';
import '../utils/navigation/open_action.dart';
import '../utils/navigation/open_intent.dart';
import '../utils/navigation/utils/navigation_backward.dart';
import '../utils/router/context_menu_route_entry.dart';
import '../utils/router/history.dart';
import '../utils/router/local_state_route_entry.dart';
import '../utils/router/modal_route_entry.dart';
import '../utils/router/modal_route_wrapper.dart';
import '../utils/router/navigation.dart';
import '../utils/router/navigation_history.dart';
import '../utils/router/router_transition_parameter.dart';
import '../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../widgets/navigation_bar/flip_animation_manager.dart';
import '../widgets/navigation_bar/navigation_back_button.dart';
import '../widgets/navigation_bar/navigation_bar.dart';
import '../widgets/navigation_bar/page_chrome.dart';
import '../widgets/navigation_bar/parent_link.dart';
import '../widgets/navigation_bar/slibing_link.dart';
import '../widgets/no_shortcuts.dart';
import '../widgets/playback_controller/constants/controller_items.dart';
import '../widgets/playback_controller/cover_wall_button.dart';
import '../widgets/playback_controller/lyric_button.dart';
import '../widgets/router/rune_stack.dart';
import '../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';
import '../widgets/router/utils/transition_calculatior.dart';
import '../widgets/section/section_container.dart';

class _NoContext extends Fake implements BuildContext {}

class _WindowControls extends Fake
    with ChangeNotifier
    implements LinuxCustomWindowControlsProvider {
  @override
  bool enabled = false;

  @override
  Future<void> setEnabled(bool value) async {
    enabled = value;
    notifyListeners();
  }
}

class _FakeFullScreenProvider extends Fake
    with ChangeNotifier
    implements FullScreenProvider {
  @override
  bool get isFullScreen => false;
}

class _NoIpcHistoryScopeProvider extends HistoryScopeProvider {
  _NoIpcHistoryScopeProvider()
    : super(initialScope: const HistoryPeriodScopeYear(year: 2026));

  @override
  Future<HistoryJumpListResponse?> ensureJumpListLoaded({bool force = false}) =>
      Future<HistoryJumpListResponse?>.value(null);
}

RouteSettings _page(String name, [Object? parameters]) => RouteSettings(
  name: name,
  arguments: RouterTransitionParameter('/library', name, parameters),
);

void main() {
  test(
    'History chrome includes the map and timeline without a period picker',
    () {
      for (final path in [historyCosmosRoute, historyTimelineRoute]) {
        expect(isHistoryRoute(path), isTrue);
        expect(isHistoryPeriodScopedRoute(path), isFalse);
      }
      for (final path in [
        historyRoute,
        historyEntityRoute,
        historyActivityRoute,
      ]) {
        expect(isHistoryRoute(path), isTrue);
        expect(isHistoryPeriodScopedRoute(path), isTrue);
      }
      expect(isHistoryRoute(null), isFalse);
      expect(isHistoryRoute('/history-backup'), isFalse);
    },
  );
  setUpAll(() {
    app_main.cafeMode = false;
  });

  tearDown(() {
    $history.reset('/library');
    $router.update('/library', null);
  });

  testWidgets(
    'History keeps search and period actions operable across shell layouts',
    (tester) async {
      final searchInFrame = defaultTargetPlatform == TargetPlatform.windows;
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      $history.reset(historyRoute);
      $router.update(historyRoute, null);
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider(
              create: (_) => ScreenSizeProvider.withWriter(
                null,
                (_) async {},
                persistenceEnabled: false,
              ),
            ),
            ChangeNotifierProvider(
              create: (context) => ResponsiveProvider(
                context.read<ScreenSizeProvider>(),
                () async => null,
              ),
            ),
            ChangeNotifierProvider<HistoryScopeProvider>(
              create: (_) => _NoIpcHistoryScopeProvider(),
            ),
            ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
            ChangeNotifierProvider<FullScreenProvider>(
              create: (_) => _FakeFullScreenProvider(),
            ),
            ChangeNotifierProvider<LinuxCustomWindowControlsProvider>(
              create: (_) => _WindowControls(),
            ),
          ],
          child: FluentApp(
            navigatorKey:
                runeWithNavigationBarAndPlaybackControllorNavigatorKey,
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            routes: {'/search': (_) => const SizedBox.shrink()},
            builder: (_, child) =>
                RevealEffectContext(child: FlipAnimationManager(child: child!)),
            home: RuneStack(
              children: [
                DeviceTypeBuilder(
                  deviceType: const [
                    DeviceType.band,
                    DeviceType.dock,
                    DeviceType.tv,
                  ],
                  builder: (context, type) =>
                      type == DeviceType.band || type == DeviceType.dock
                      ? const Positioned(
                          top: -12,
                          left: -12,
                          child: NavigationBackButton(),
                        )
                      : const NavigationBar(path: null),
                ),
                const HistoryStageScrollView(children: [SizedBox(height: 200)]),
              ],
            ),
          ),
        ),
      );
      for (final size in const [
        Size(1280, 720),
        Size(800, 280),
        Size(800, 320),
        Size(481, 800),
        Size(480, 800),
        Size(390, 844),
        Size(341, 640),
        Size(340, 620),
        Size(320, 128),
        Size(120, 540),
        Size(460, 230),
        Size(570, 241),
        Size(360, 320),
      ]) {
        tester.view.physicalSize = size;
        await tester.pumpAndSettle();
        if (size.width == 800) {
          final bar = tester.element(find.byType(NavigationBar));
          final bottom = pageChromeFor(
            bar.read<ResponsiveProvider>(),
            size,
          ).header;
          final link = find.byType(SlibingLink).first;
          expect(tester.getSize(link).height, greaterThanOrEqualTo(48));
          expect(
            tester.getBottomLeft(link).dy,
            lessThanOrEqualTo(bottom),
            reason: '$size',
          );
        }
        if (searchInFrame) {
          expect(find.byIcon(Symbols.search), findsNothing);
        } else if (size.height >= 640 && size.width >= 341) {
          final search = find.byIcon(Symbols.search);
          expect(search.hitTestable(), findsOneWidget, reason: '$size');
          final node = tester.getSemantics(search);
          expect(node.label, 'Search');
          expect(node.rect.shortestSide, greaterThanOrEqualTo(48));
          if (defaultTargetPlatform == TargetPlatform.macOS) {
            expect(
              tester.getTopLeft(find.byType(ParentLink)).dx,
              greaterThanOrEqualTo(24),
            );
          }
          expect(
            tester.getRect(search).overlaps(tester.getRect(find.text('2026'))),
            isFalse,
          );
        }
        if (size.width == 1280) {
          for (final name in ['Library', 'History', 'Settings']) {
            final link = tester.getSemantics(find.text(name));
            expect(
              link,
              isSemantics(
                label: name,
                isButton: true,
                isSelected: name == 'History',
                hasTapAction: true,
              ),
            );
            expect(link.rect.shortestSide, greaterThanOrEqualTo(48));
          }
        }
        final button = find.text('2026');
        expect(button, findsOneWidget, reason: '$size');
        if (size.width >= 341 && size.height >= 640) {
          expect(
            find.descendant(of: find.byType(NavigationBar), matching: button),
            size.width <= 480 ? findsNothing : findsOneWidget,
            reason: '$size',
          );
        }
        await tester.tapAt(tester.getCenter(button));
        await tester.pumpAndSettle();
        expect(find.byType(HistoryPicker), findsOneWidget, reason: '$size');
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.byType(HistoryPicker), findsNothing);
        expect(tester.takeException(), isNull, reason: '$size');
      }
      if (searchInFrame) return;
      tester.view.physicalSize = const Size(1280, 720);
      $router.update(historyCosmosRoute, null);
      await tester.pumpAndSettle();
      final bar = tester.element(find.byType(NavigationBar));
      final scope = bar.read<HistoryScopeProvider>();
      final owner = Object();
      scope.reportCosmosPane(owner, right: 320);
      await tester.pumpAndSettle();
      final search = find.byIcon(Symbols.search);
      expect(tester.getTopRight(search).dx, lessThan(960));
      scope.reportCosmosPane(owner, right: 320, overlay: true);
      await tester.pump();
      expect(search, findsNothing);
      scope.reportCosmosPane(owner);
      await tester.pumpAndSettle();
      if (defaultTargetPlatform == TargetPlatform.linux) {
        final controls = bar.read<LinuxCustomWindowControlsProvider>();
        await controls.setEnabled(true);
        await tester.pumpAndSettle();
        expect(search, findsNothing);
        await controls.setEnabled(false);
        await tester.pumpAndSettle();
      }
      await tester.tap(search);
      await tester.pumpAndSettle();
      expect($router.path, '/search');
    },
    variant: const TargetPlatformVariant({
      TargetPlatform.macOS,
      TargetPlatform.linux,
      TargetPlatform.windows,
    }),
  );

  group('Finding #1: Stacked /history/entity Tier 1 ParentLink', () {
    test('returns pop for stacked /history/entity -> /history/entity', () {
      const artist = HistoryEntityParameter(
        kind: HistoryEntityKindSignal.artist,
        key: 'artist:1',
        displayName: 'Boards of Canada',
      );
      const album = HistoryEntityParameter(
        kind: HistoryEntityKindSignal.album,
        key: 'album:1',
        displayName: 'Geogaddi',
      );

      final history = NavigationHistory()
        ..push(_page(historyTopChartsRoute))
        ..push(_page(historyEntityRoute, artist))
        ..push(_page(historyEntityRoute, album));

      final parent = headerParent(historyEntityRoute, history, false);
      expect(parent, isNotNull);
      expect(parent!.path, historyEntityRoute);
      expect(parent.titleBuilder(_NoContext()), 'Boards of Canada');
      expect(headerOpener(historyEntityRoute, history, false), isNotNull);

      expect(
        headerTapAction(historyEntityRoute, historyEntityRoute, history),
        HeaderTapAction.pop,
      );
    });

    test(
      'returns popTo for stacked /history/entity when local state is on top',
      () {
        const artist = HistoryEntityParameter(
          kind: HistoryEntityKindSignal.artist,
          key: 'artist:1',
          displayName: 'Boards of Canada',
        );
        const album = HistoryEntityParameter(
          kind: HistoryEntityKindSignal.album,
          key: 'album:1',
          displayName: 'Geogaddi',
        );

        final history = NavigationHistory()
          ..push(_page(historyEntityRoute, artist))
          ..push(_page(historyEntityRoute, album))
          ..pushLocalState(
            LocalStateRouteEntry(
              id: 'entity:drawer',
              ownerRoute: historyEntityRoute,
              onPop: () {},
            ),
          );

        expect(
          headerTapAction(historyEntityRoute, historyEntityRoute, history),
          HeaderTapAction.popTo,
        );
      },
    );

    test(
      'returns none when target == currentPath and previousPage differs',
      () {
        final history = NavigationHistory()
          ..push(_page(historyTopChartsRoute))
          ..push(_page(historyEntityRoute));

        expect(
          headerTapAction(historyEntityRoute, historyEntityRoute, history),
          HeaderTapAction.none,
        );
      },
    );
  });

  group('Finding #2: NavigationHistory.popTo local state preservation', () {
    test('preserves contiguous LocalStateRouteEntry owned by target route', () {
      final cosmosPanel = LocalStateRouteEntry(
        id: 'cosmos:panel',
        ownerRoute: historyCosmosRoute,
        onPop: () {},
      );
      final history = NavigationHistory()
        ..push(_page(historyRoute))
        ..push(_page(historyCosmosRoute))
        ..pushLocalState(cosmosPanel)
        ..push(_page(historyEntityRoute));

      final revealed = history.popTo(historyCosmosRoute);

      expect(revealed, isNotNull);
      expect(revealed!.name, historyCosmosRoute);
      expect(history.history.last, same(cosmosPanel));
      expect(history.currentPage?.name, historyCosmosRoute);
    });

    test('removes local states belonging to popped intermediate pages', () {
      final cosmosPanel = LocalStateRouteEntry(
        id: 'cosmos:panel',
        ownerRoute: historyCosmosRoute,
        onPop: () {},
      );
      final history = NavigationHistory()
        ..push(_page(historyRoute))
        ..push(_page(historyCosmosRoute))
        ..pushLocalState(cosmosPanel);

      final revealed = history.popTo(historyRoute);

      expect(revealed, isNotNull);
      expect(revealed!.name, historyRoute);
      expect(history.history.last, same(revealed));
      expect(history.history.contains(cosmosPanel), isFalse);
    });

    test('pops stacked same-name page and its local state to earlier page', () {
      const artist = HistoryEntityParameter(
        kind: HistoryEntityKindSignal.artist,
        key: 'artist:1',
        displayName: 'Artist A',
      );
      const album = HistoryEntityParameter(
        kind: HistoryEntityKindSignal.album,
        key: 'album:1',
        displayName: 'Album B',
      );
      final drawer = LocalStateRouteEntry(
        id: 'entity:drawer',
        ownerRoute: historyEntityRoute,
        onPop: () {},
      );
      final history = NavigationHistory()
        ..push(_page(historyEntityRoute, artist))
        ..push(_page(historyEntityRoute, album))
        ..pushLocalState(drawer);

      final revealed = history.popTo(historyEntityRoute);

      expect(revealed, isNotNull);
      final params =
          (revealed!.arguments as RouterTransitionParameter).parameters;
      expect(params, same(artist));
      expect(history.history.contains(drawer), isFalse);
      expect(history.currentPage, same(revealed));
    });
  });

  group('Finding #3: navigationBackward() on /history and child routes', () {
    Widget buildTestApp(String initialRoute) {
      return FluentApp(
        home: Navigator(
          key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
          initialRoute: initialRoute,
          onGenerateRoute: (settings) => FluentPageRoute<void>(
            settings: settings,
            builder: (_) => Text(settings.name ?? ''),
          ),
        ),
      );
    }

    testWidgets(
      'replaces /history/activity with /history and returns true when stack has 1 entry',
      (tester) async {
        $history.reset(historyActivityRoute);
        $router.update(historyActivityRoute, null);
        await tester.pumpWidget(buildTestApp(historyActivityRoute));

        final handled = navigationBackward();
        await tester.pumpAndSettle();

        expect(handled, isTrue);
        expect($router.path, historyRoute);
        expect($history.currentPage?.name, historyRoute);
      },
    );

    testWidgets(
      'replaces /history with /library and returns true when stack has 1 entry',
      (tester) async {
        $history.reset(historyRoute);
        $router.update(historyRoute, null);
        await tester.pumpWidget(buildTestApp(historyRoute));

        final handled = navigationBackward();
        await tester.pumpAndSettle();

        expect(handled, isTrue);
        expect($router.path, '/library');
        expect($history.currentPage?.name, '/library');
      },
    );

    testWidgets('returns false on /library when stack has 1 entry', (
      tester,
    ) async {
      $history.reset('/library');
      $router.update('/library', null);
      await tester.pumpWidget(buildTestApp('/library'));

      final handled = navigationBackward();
      await tester.pumpAndSettle();

      expect(handled, isFalse);
      expect($router.path, '/library');
    });
  });

  group('Finding #4: Suppress Tier 2 siblings on /history/entity', () {
    test('headerRow returns empty links for /history/entity', () {
      final history = NavigationHistory()
        ..push(_page(historyTopChartsRoute))
        ..push(_page(historyEntityRoute));

      final row = headerRow(historyEntityRoute, history, false);

      expect(row.links, isEmpty);
      expect(row.current?.path, historyEntityRoute);
    });

    testWidgets(
      'desktop History routes render native NavigationBar with 2-level pivot links',
      (tester) async {
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = const Size(1280, 720);
        addTearDown(tester.view.reset);

        $history.reset(historyRoute);
        $router.update(historyRoute, null);

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider(
                create: (_) => ScreenSizeProvider.withWriter(
                  null,
                  (_) async {},
                  persistenceEnabled: false,
                ),
              ),
              ChangeNotifierProvider(
                create: (context) => ResponsiveProvider(
                  context.read<ScreenSizeProvider>(),
                  () async => null,
                ),
              ),
              ChangeNotifierProvider<HistoryScopeProvider>(
                create: (_) => _NoIpcHistoryScopeProvider(),
              ),
              ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
              ChangeNotifierProvider<LinuxCustomWindowControlsProvider>(
                create: (_) => _WindowControls(),
              ),
            ],
            child: FluentApp(
              navigatorKey:
                  runeWithNavigationBarAndPlaybackControllorNavigatorKey,
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              locale: const Locale('en'),
              builder: (_, child) => RevealEffectContext(
                child: FlipAnimationManager(child: child!),
              ),
              home: const NavigationBar(path: null),
            ),
          ),
        );
        await tester.pumpAndSettle();

        expect(find.byType(ParentLink), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'Rune'), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'History'), findsNothing);
        expect(find.byType(SlibingLink), findsNWidgets(3));
        for (final label in ['Library', 'History', 'Settings']) {
          expect(find.widgetWithText(SlibingLink, label), findsOneWidget);
        }

        $history.push(_page(historyCosmosRoute));
        $router.update(historyCosmosRoute, null);
        await tester.pumpAndSettle();

        expect(find.widgetWithText(ParentLink, 'History'), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'Rune'), findsNothing);
        expect(find.byType(SlibingLink), findsNWidgets(8));

        $history.replace(_page(historyTimelineRoute));
        $router.update(historyTimelineRoute, null);
        await tester.pumpAndSettle();

        expect(find.widgetWithText(ParentLink, 'History'), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'Rune'), findsNothing);
        expect(find.byType(SlibingLink), findsNWidgets(8));

        $history.push(_page(historyActivityRoute));
        $router.update(historyActivityRoute, null);
        await tester.pumpAndSettle();

        expect(find.byType(ParentLink), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'History'), findsOneWidget);
        expect(find.widgetWithText(ParentLink, 'Overview'), findsNothing);
        expect(find.byType(SlibingLink), findsNWidgets(8));
        for (final label in [
          'Activity',
          'Top charts',
          'Calendar',
          'Clock',
          'Taste',
          'Habits',
          'Cosmos',
          'Timeline',
        ]) {
          expect(find.widgetWithText(SlibingLink, label), findsOneWidget);
        }
      },
    );
  });

  group('Finding #5: CosmosSidebarController.stepBack() stack-top guard', () {
    test('uses \$pop() when sidebar entry is at stack top', () {
      $history.reset(historyCosmosRoute);
      final controller = CosmosSidebarController(
        initialMode: CosmosSidebarMode.routes,
        openInitially: true,
      );
      addTearDown(controller.dispose);

      controller.openDetail('route:late-night-drift');
      expect(controller.level, 2);

      controller.stepBack();
      expect(controller.level, 1);

      controller.stepBack();
      expect(controller.level, 0);
      expect($history.isCurrentLocalState, isFalse);
    });

    test(
      'falls back to local step-down without popping an unrelated modal on top',
      () {
        $history.reset(historyCosmosRoute);
        final controller = CosmosSidebarController(
          initialMode: CosmosSidebarMode.routes,
          openInitially: true,
        );
        addTearDown(controller.dispose);

        controller.openDetail('route:late-night-drift');
        var modalPopped = false;
        final modal = ModalRouteEntry(
          name: 'unrelated_modal',
          pop: () => modalPopped = true,
        );
        $history.pushModal(modal);

        controller.stepBack();
        expect(modalPopped, isFalse);
        expect($history.current, same(modal));
        expect(controller.level, 1);

        controller.stepBack();
        expect(modalPopped, isFalse);
        expect($history.current, same(modal));
        expect(controller.level, 0);
      },
    );
  });

  group('Finding #6: Instance-scoped local state cleanup in replace()', () {
    test(
      'removes local states above replaced instance while preserving lower instance local states',
      () {
        final lowerState = LocalStateRouteEntry(
          id: 'entity:lower',
          ownerRoute: historyEntityRoute,
          onPop: () {},
        );
        final upperState = LocalStateRouteEntry(
          id: 'entity:upper',
          ownerRoute: historyEntityRoute,
          onPop: () {},
        );
        final history = NavigationHistory()
          ..push(_page(historyEntityRoute))
          ..pushLocalState(lowerState)
          ..push(_page(historyEntityRoute))
          ..pushLocalState(upperState);

        history.replace(_page(historyTopChartsRoute));

        expect(history.history.contains(lowerState), isTrue);
        expect(history.history.contains(upperState), isFalse);
        expect(history.currentPage?.name, historyTopChartsRoute);
      },
    );
  });

  group('Finding #7: EscapeAction._popupOpen() checks \$history', () {
    testWidgets(
      'disables EscapeAction when modal or context menu is on \$history, enables for local state',
      (tester) async {
        final fullScreen = _FakeFullScreenProvider();
        await tester.pumpWidget(
          ChangeNotifierProvider<FullScreenProvider>.value(
            value: fullScreen,
            child: FluentApp(
              home: Navigator(
                key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
                onGenerateRoute: (settings) => FluentPageRoute<void>(
                  settings: settings,
                  builder: (_) => const SizedBox.shrink(),
                ),
              ),
            ),
          ),
        );

        final action = EscapeAction();
        $history.reset(historyCosmosRoute);
        $router.update(historyCosmosRoute, null);

        $history.pushLocalState(
          LocalStateRouteEntry(
            id: 'cosmos:panel',
            ownerRoute: historyCosmosRoute,
            onPop: () {},
          ),
        );
        expect(action.isEnabled(const EscapeIntent()), isTrue);

        $history.pushModal(ModalRouteEntry(name: 'modal', pop: () {}));
        expect(action.isEnabled(const EscapeIntent()), isFalse);
        $history.pop();

        $history.pushContextMenu(
          ContextMenuRouteEntry(name: 'menu', pop: () {}),
        );
        expect(action.isEnabled(const EscapeIntent()), isFalse);
        $history.pop();

        expect(action.isEnabled(const EscapeIntent()), isTrue);
      },
    );
  });

  group(
    'Batch D: pushLocalState inserts below active modals and context menus',
    () {
      test(
        'inserts local state below ModalRouteEntry and ContextMenuRouteEntry so \$pop() dismisses modal first',
        () {
          $history.reset(historyCosmosRoute);
          var modalPopped = false;
          var contextMenuPopped = false;
          var localStatePopped = false;

          late final ModalRouteEntry modal;
          modal = ModalRouteEntry(
            name: 'active_modal',
            pop: () {
              modalPopped = true;
              $history.remove(modal);
            },
          );
          final contextMenu = ContextMenuRouteEntry(
            name: 'active_menu',
            pop: () => contextMenuPopped = true,
          );
          final localState = LocalStateRouteEntry(
            id: 'cosmos:panel',
            ownerRoute: historyCosmosRoute,
            onPop: () => localStatePopped = true,
          );

          $history.pushModal(modal);
          $history.pushContextMenu(contextMenu);
          $history.pushLocalState(localState);

          expect($history.current, same(contextMenu));

          $pop();
          expect(contextMenuPopped, isTrue);
          expect(modalPopped, isFalse);
          expect(localStatePopped, isFalse);
          expect($history.current, same(modal));

          $pop();
          expect(modalPopped, isTrue);
          expect(localStatePopped, isFalse);
          expect($history.current, same(localState));

          $pop();
          expect(localStatePopped, isTrue);
          expect($history.isCurrentLocalState, isFalse);
        },
      );
    },
  );

  group('Batch D: History raw formatting helpers', () {
    test(
      'normalizes negative zero, sub-second durations, and RFC3339 time',
      () {
        expect(formatPercent(-0.0), '0.0%');
        expect(formatDeltaPct(-0.04), '0.0%');
        expect(formatDurationMs(500), '<1s');
        expect(
          formatLocalTime('2026-12-15T12:30:00Z'),
          matches(RegExp(r'^\d{2}:\d{2}$')),
        );
      },
    );
  });

  group('Batch F: TransitionCalculatior.compareRoute for History routes', () {
    test('classifies top-level sibling and History entity transitions', () {
      expect(
        $transition.compareRoute('/library', historyRoute),
        RouteRelation.sameLevelBehind,
      );
      expect(
        $transition.compareRoute(historyRoute, '/library'),
        RouteRelation.sameLevelAhead,
      );
      expect(
        $transition.compareRoute(historyRoute, '/settings'),
        RouteRelation.sameLevelBehind,
      );
      expect(
        $transition.compareRoute(historyTopChartsRoute, historyEntityRoute),
        RouteRelation.child,
      );
      expect(
        $transition.compareRoute(historyEntityRoute, historyEntityRoute),
        RouteRelation.child,
      );
      expect(
        $transition.compareRoute(historyEntityRoute, historyTopChartsRoute),
        RouteRelation.parent,
      );
    });
  });

  group('Batch F: HistoryScopeProvider disposed mutator safety', () {
    test('all mutators safely no-op after dispose without throwing', () {
      final provider = HistoryScopeProvider(
        initialScope: const HistoryPeriodScopeYear(year: 2025),
      );
      provider.dispose();

      expect(
        () => provider.setScope(const HistoryPeriodScopeAll()),
        returnsNormally,
      );
      expect(() => provider.setActiveYear(2024), returnsNormally);
      expect(
        () => provider.setSelectedCalendarDate('2025-06-15'),
        returnsNormally,
      );
      expect(() => provider.setSelectedClockHour(14), returnsNormally);
      expect(() => provider.resetForLibraryChange(), returnsNormally);
    });
  });

  group('Full-scope audit: NavigationAction modal guard', () {
    testWidgets(
      'is a no-op while a modal is active and does not push above ModalRouteEntry',
      (tester) async {
        $history.reset('/library');
        $router.update('/library', null);
        await tester.pumpWidget(
          FluentApp(
            home: Navigator(
              key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
              initialRoute: '/library',
              onGenerateRoute: (settings) => FluentPageRoute<void>(
                settings: settings,
                builder: (_) => Text(settings.name ?? ''),
              ),
            ),
          ),
        );

        final modal = ModalRouteEntry(
          name: 'history_period_dialog',
          pop: () {},
        );
        $history.pushModal(modal);
        expect($history.isCurrentModal, isTrue);

        NavigationAction().invoke(NavigationIntent(historyRoute));
        await tester.pumpAndSettle();

        expect($history.current, same(modal));
        expect($router.path, '/library');
        expect($history.containsPage(historyRoute), isFalse);
      },
    );

    testWidgets(
      'blocks NavigationAction, OpenAction, showCoverArtWall, and showLyrics when a context menu is stacked over a modal',
      (tester) async {
        $history.reset('/library');
        $router.update('/library', null);
        await tester.pumpWidget(
          FluentApp(
            home: Navigator(
              key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
              initialRoute: '/library',
              onGenerateRoute: (settings) => FluentPageRoute<void>(
                settings: settings,
                builder: (_) => Text(settings.name ?? ''),
              ),
            ),
          ),
        );

        final modal = ModalRouteEntry(
          name: 'history_period_dialog',
          pop: () {},
        );
        final menu = ContextMenuRouteEntry(name: 'nested_menu', pop: () {});
        $history.pushModal(modal);
        $history.pushContextMenu(menu);

        expect($history.isCurrentModal, isFalse);
        expect($history.hasModal, isTrue);
        expect(OpenAction().isEnabled(const OpenIntent()), isFalse);

        NavigationAction().invoke(NavigationIntent(historyRoute));
        showCoverArtWall();
        showLyrics();
        await tester.pumpAndSettle();

        expect($history.current, same(menu));
        expect($router.path, '/library');
        expect($history.containsPage(historyRoute), isFalse);
        expect($history.containsPage('/cover_wall'), isFalse);
        expect($history.containsPage('/lyrics'), isFalse);
      },
    );
  });

  group('Full-scope audit: DeviceType layout overflow regression tests', () {
    const viewports = <String, Size>{
      'dock (120x600)': Size(120, 600),
      'zune narrow (160x600)': Size(160, 600),
      'zune wide (320x600)': Size(320, 600),
      'fish (540x280)': Size(540, 280),
      'desktop (1280x800)': Size(1280, 800),
    };

    for (final entry in viewports.entries) {
      testWidgets(
        'renders History stage, raw widgets, CosmosSidebar, and period dialog without overflow at ${entry.key}',
        (tester) async {
          final errors = <FlutterErrorDetails>[];
          final originalOnError = FlutterError.onError;
          FlutterError.onError = (details) {
            errors.add(details);
          };
          addTearDown(() {
            FlutterError.onError = originalOnError;
          });

          tester.view.devicePixelRatio = 1.0;
          tester.view.physicalSize = entry.value;
          addTearDown(() {
            tester.view.resetPhysicalSize();
            tester.view.resetDevicePixelRatio();
          });

          final screenSize = ScreenSizeProvider.withWriter(
            null,
            (_) async {},
            persistenceEnabled: false,
          );
          final responsive = ResponsiveProvider(screenSize);
          final historyScope = _NoIpcHistoryScopeProvider();
          final sidebarController = CosmosSidebarController();
          addTearDown(() {
            sidebarController.dispose();
            historyScope.dispose();
            responsive.dispose();
            screenSize.dispose();
          });

          Widget buildHarness(Widget child) {
            return MultiProvider(
              providers: [
                ChangeNotifierProvider<ScreenSizeProvider>.value(
                  value: screenSize,
                ),
                ChangeNotifierProvider<ResponsiveProvider>.value(
                  value: responsive,
                ),
                ChangeNotifierProvider<HistoryScopeProvider>.value(
                  value: historyScope,
                ),
              ],
              child: FluentApp(
                localizationsDelegates: AppLocalizations.localizationsDelegates,
                supportedLocales: AppLocalizations.supportedLocales,
                home: child,
              ),
            );
          }

          await tester.pumpWidget(
            buildHarness(
              HistoryStageScrollView(
                builder: (context, isHorizontal) => [
                  SectionContainer(
                    title: 'Listening',
                    orientation: isHorizontal
                        ? SectionTitleOrientation.vertical
                        : SectionTitleOrientation.horizontal,
                    child: HistoryRawPane(
                      children: [
                        const HistoryRawMetricRow(
                          label: 'Listened time',
                          value: '42h 15m',
                          detail: 'Prev: 38h 10m (+10.7%)',
                        ),
                        const HistoryTrackRow(
                          rank: 1,
                          title: 'Boards of Canada',
                          subtitle: '128 plays · 8h 40m',
                          trailing: Text('+3'),
                        ),
                        const HistoryRawStateBanner(isLoading: true),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          );
          await tester.pump();

          await tester.pumpWidget(
            buildHarness(
              Align(
                alignment: Alignment.topLeft,
                child: SizedBox(
                  width: entry.value.width,
                  height: entry.value.height,
                  child: CosmosSidebar(
                    controller: sidebarController,
                    maxAvailableWidth: entry.value.width,
                  ),
                ),
              ),
            ),
          );
          await tester.pump();

          sidebarController.openPanel(CosmosSidebarMode.routes);
          await tester.pump();

          final dialogHostKey = UniqueKey();
          await tester.pumpWidget(
            buildHarness(SizedBox.expand(key: dialogHostKey)),
          );
          await tester.pump();

          final dialogFuture = showHistoryPeriodDialog(
            tester.element(find.byKey(dialogHostKey)),
          );
          await tester.pumpAndSettle();
          expect(find.byType(NoShortcuts), findsOneWidget);

          $pop();
          await tester.pumpAndSettle();
          await dialogFuture;

          expect(
            errors,
            isEmpty,
            reason:
                'Unexpected FlutterError(s) at ${entry.key}: ${errors.map((e) => e.exceptionAsString()).join('; ')}',
          );
        },
      );
    }
  });

  group(
    'Full-scope audit: Timeline UTC ISO-week and Calendar scope alignment',
    () {
      test('handles spring-forward DST week without off-by-one drift', () {
        expect(isDateInIsoWeekUtc('2026-03-02', '2026-03-02'), isTrue);
        expect(isDateInIsoWeekUtc('2026-03-08', '2026-03-02'), isTrue);
        expect(isDateInIsoWeekUtc('2026-03-09', '2026-03-02'), isFalse);
        expect(isDateInIsoWeekUtc('2026-03-01', '2026-03-02'), isFalse);
      });

      test(
        'detects out-of-range RollingDays and Custom scopes while keeping All',
        () {
          expect(
            shouldSwitchCalendarScopeForDate(
              const HistoryPeriodScopeAll(),
              '2022-05-01',
              todayLocalDate: '2026-12-15',
            ),
            isFalse,
          );
          expect(
            shouldSwitchCalendarScopeForDate(
              const HistoryPeriodScopeRollingDays(days: 7),
              '2026-12-09',
              todayLocalDate: '2026-12-15',
            ),
            isFalse,
          );
          expect(
            shouldSwitchCalendarScopeForDate(
              const HistoryPeriodScopeRollingDays(days: 7),
              '2026-12-08',
              todayLocalDate: '2026-12-15',
            ),
            isTrue,
          );
          expect(
            shouldSwitchCalendarScopeForDate(
              const HistoryPeriodScopeCustom(
                startDate: '2026-01-01',
                endDate: '2026-03-31',
              ),
              '2026-03-08',
              todayLocalDate: '2026-12-15',
            ),
            isFalse,
          );
          expect(
            shouldSwitchCalendarScopeForDate(
              const HistoryPeriodScopeCustom(
                startDate: '2026-01-01',
                endDate: '2026-03-31',
              ),
              '2026-04-01',
              todayLocalDate: '2026-12-15',
            ),
            isTrue,
          );
        },
      );
    },
  );

  group('Global shortcut uniqueness and ControllerAction modal guard', () {
    test(
      'buildShortcuts has strictly unique SingleActivator keys with zero overwrites',
      () {
        final seen = <SingleActivator, String>{};
        final collisions = <String>[];

        void record(SingleActivator activator, String owner) {
          final existing = seen[activator];
          if (existing != null) {
            collisions.add(
              '$activator claimed by both "$existing" and "$owner"',
            );
          } else {
            seen[activator] = owner;
          }
        }

        record(const SingleActivator(LogicalKeyboardKey.goBack), 'base:goBack');
        record(const SingleActivator(LogicalKeyboardKey.escape), 'base:escape');
        record(
          const SingleActivator(LogicalKeyboardKey.backspace),
          'base:backspace',
        );
        record(
          const SingleActivator(LogicalKeyboardKey.keyO, control: true),
          'base:open',
        );

        void collectNavigation(List<NavigationItem> items) {
          for (final item in items) {
            if (item.shortcuts != null) {
              for (final activator in item.shortcuts!) {
                record(activator, 'navigation:${item.path}');
              }
            }
            if (item.children != null) {
              collectNavigation(item.children!);
            }
          }
        }

        collectNavigation(navigationItems);

        for (final entry in controllerItems) {
          if (entry.shortcuts != null) {
            for (final activator in entry.shortcuts!) {
              record(activator, 'controller:${entry.id}');
            }
          }
        }

        expect(
          collisions,
          isEmpty,
          reason: 'Duplicate shortcuts found: ${collisions.join(', ')}',
        );

        final table = buildShortcuts();
        expect(table.length, seen.length);

        const altL = SingleActivator(LogicalKeyboardKey.keyL, alt: true);
        const ctrlL = SingleActivator(LogicalKeyboardKey.keyL, control: true);
        expect(table[altL], isA<NavigationIntent>());
        expect((table[altL] as NavigationIntent).path, '/library');
        expect(table[ctrlL], isA<ControllerIntent>());
        expect((table[ctrlL] as ControllerIntent).entry.id, 'lyric');
      },
    );

    test(
      'ControllerAction blocks modal/nav shortcuts while a modal is active',
      () {
        $history.reset('/library');
        addTearDown(() => $history.reset('/library'));

        var modalShortcutCalls = 0;
        var transportShortcutCalls = 0;

        ControllerEntry makeEntry(String id, VoidCallback onCall) =>
            ControllerEntry(
              id: id,
              capability: (_, _) => const RequestCapabilityAvailable(),
              icon: (_) => FluentIcons.play,
              titleBuilder: (_) => id,
              subtitleBuilder: (_) => id,
              shortcuts: const [],
              onShortcut: (_) => onCall(),
              tooltipBuilder: (_) => id,
              controllerButtonBuilder: (_, _) => const SizedBox.shrink(),
              flyoutEntryBuilder: (_, _) async =>
                  MenuFlyoutItem(text: Text(id), onPressed: null),
            );

        final action = ControllerAction(_NoContext());
        final blockedEntries = [
          for (final id in [
            'playlist',
            'play_on',
            'cover_wall',
            'lyric',
            'visualizer_lab',
          ])
            makeEntry(id, () => modalShortcutCalls++),
        ];
        final transportEntry = makeEntry(
          'toggle',
          () => transportShortcutCalls++,
        );

        // Without a modal, both modal-opening and transport shortcuts work.
        for (final entry in blockedEntries) {
          final intent = ControllerIntent(entry);
          expect(action.isEnabled(intent), isTrue, reason: entry.id);
        }
        expect(action.isEnabled(ControllerIntent(transportEntry)), isTrue);

        // Push a modal and a context menu above it.
        $history.pushModal(ModalRouteEntry(name: 'queue', pop: () {}));
        $history.pushContextMenu(
          ContextMenuRouteEntry(name: 'menu', pop: () {}),
        );

        for (final entry in blockedEntries) {
          final intent = ControllerIntent(entry);
          expect(action.isEnabled(intent), isFalse, reason: entry.id);
          action.invoke(intent);
        }
        expect(modalShortcutCalls, 0);

        // Transport shortcuts remain available while a modal is active.
        final transportIntent = ControllerIntent(transportEntry);
        expect(action.isEnabled(transportIntent), isTrue);
        action.invoke(transportIntent);
        expect(transportShortcutCalls, 1);
      },
    );
  });

  group('Audit Rounds A & B: NavigationBackButton & ModalRouteWrapper', () {
    testWidgets(
      'NavigationBackButton triggers back only on primary tap and ignores back/secondary mouse buttons',
      (tester) async {
        $history.reset('/library');
        $history.push(_page(historyRoute));
        var localPopped = 0;
        $history.pushLocalState(
          LocalStateRouteEntry(
            id: 'back-button-test',
            ownerRoute: historyRoute,
            onPop: () => localPopped++,
          ),
        );
        $router.update(historyRoute, null);
        addTearDown(() {
          $history.reset('/library');
          $router.update('/library', null);
        });

        await tester.pumpWidget(
          ChangeNotifierProvider<RouterPathProvider>.value(
            value: $router,
            child: const FluentApp(home: Center(child: NavigationBackButton())),
          ),
        );
        await tester.pump();

        final center = tester.getCenter(find.byType(NavigationBackButton));

        // Mouse Back button must not trigger NavigationBackButton's tap handler.
        final backGesture = await tester.startGesture(
          center,
          kind: PointerDeviceKind.mouse,
          buttons: kBackMouseButton,
        );
        await backGesture.up();
        await tester.pump();
        expect(localPopped, 0);

        // Secondary (right) mouse button must not trigger NavigationBackButton.
        final secondaryGesture = await tester.startGesture(
          center,
          kind: PointerDeviceKind.mouse,
          buttons: kSecondaryMouseButton,
        );
        await secondaryGesture.up();
        await tester.pump();
        expect(localPopped, 0);

        // Primary tap triggers backward navigation once.
        await tester.tap(find.byType(NavigationBackButton));
        await tester.pump();
        expect(localPopped, 1);
      },
    );

    testWidgets('ModalRouteWrapper wraps its dialog child in NoShortcuts', (
      tester,
    ) async {
      $history.reset('/library');
      addTearDown(() => $history.reset('/library'));

      await tester.pumpWidget(
        FluentApp(
          home: ModalRouteWrapper(
            name: 'audit_modal',
            builder: (context, close) => const Text('audit dialog body'),
          ),
        ),
      );
      await tester.pump();

      expect(find.byType(NoShortcuts), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(NoShortcuts),
          matching: find.text('audit dialog body'),
        ),
        findsOneWidget,
      );
    });
  });

  group(
    'Audit Round 8: Refactored NavigationHistory, CosmosSidebarController & HistoryStageSection',
    () {
      test(
        'NavigationHistory tracks pending/active modals, clears pending on reset, and resolves pages across mixed entries',
        () {
          final history = NavigationHistory()..reset('/library');

          expect(history.hasModalNamed('history_period_dialog'), isFalse);
          expect(history.hasModal, isFalse);

          history.markModalPending('history_period_dialog');
          expect(history.hasModalNamed('history_period_dialog'), isTrue);
          expect(history.hasModal, isFalse);

          history.unmarkModalPending('history_period_dialog');
          expect(history.hasModalNamed('history_period_dialog'), isFalse);

          history.markModalPending('history_period_dialog');
          history.reset('/library');
          expect(history.hasModalNamed('history_period_dialog'), isFalse);

          history
            ..push(_page(historyRoute))
            ..pushLocalState(
              LocalStateRouteEntry(
                id: 'history:local',
                ownerRoute: historyRoute,
                onPop: () {},
              ),
            )
            ..push(_page(historyCosmosRoute))
            ..pushLocalState(
              LocalStateRouteEntry(
                id: 'cosmos:panel',
                ownerRoute: historyCosmosRoute,
                onPop: () {},
              ),
            )
            ..pushModal(
              ModalRouteEntry(name: 'history_period_dialog', pop: () {}),
            );

          expect(history.hasModalNamed('history_period_dialog'), isTrue);
          expect(history.hasModal, isTrue);
          expect(history.currentPage?.name, historyCosmosRoute);
          expect(history.previousPage?.name, historyRoute);
          expect(history.containsPage(historyRoute), isTrue);
          expect(history.containsPage('/library'), isTrue);
          expect(history.containsPage(historyCosmosRoute), isFalse);
        },
      );

      test(
        'CosmosSidebarController with injected NavigationHistory recovers cleanly after popTo and replace purge its LocalStateRouteEntry',
        () {
          final isolatedHistory = NavigationHistory()
            ..reset('/library')
            ..push(_page(historyRoute))
            ..push(_page(historyCosmosRoute));
          final controller = CosmosSidebarController(
            initialMode: CosmosSidebarMode.routes,
            openInitially: true,
            history: isolatedHistory,
          );
          addTearDown(controller.dispose);

          expect(controller.level, 1);
          expect(isolatedHistory.isCurrentLocalState, isTrue);
          expect($history.isCurrentLocalState, isFalse);

          // Simulate popTo purging Cosmos and its local state externally.
          isolatedHistory.popTo(historyRoute);
          expect(isolatedHistory.isCurrentLocalState, isFalse);

          isolatedHistory.push(_page(historyCosmosRoute));
          controller.openDetail('route:after-pop-to');
          expect(controller.level, 2);
          expect(isolatedHistory.isCurrentLocalState, isTrue);

          controller.stepBack();
          expect(controller.level, 1);
          expect(isolatedHistory.isCurrentLocalState, isFalse);

          // Simulate replace purging local state externally, then re-open panel.
          isolatedHistory.replace(_page(historyCosmosRoute));
          controller.stepBack();
          expect(controller.level, 0);

          controller.openPanel(CosmosSidebarMode.routes);
          expect(controller.level, 1);
          expect(isolatedHistory.isCurrentLocalState, isTrue);

          controller.stepBack();
          expect(controller.level, 0);
          expect(isolatedHistory.isCurrentLocalState, isFalse);
          expect($history.isCurrentLocalState, isFalse);
        },
      );

      testWidgets(
        'HistoryStageSection honors desktopOrientation inside HistoryStageLayoutScope(isHorizontal: true)',
        (tester) async {
          await tester.pumpWidget(
            const FluentApp(
              home: HistoryStageLayoutScope(
                isHorizontal: true,
                paneWidth: 340,
                availableHeight: 600,
                child: HistoryStageSection(
                  title: 'Default',
                  child: SizedBox(width: 240, height: 120, child: Text('Body')),
                ),
              ),
            ),
          );

          final rotation = tester.widget<RotatedBox>(
            find.ancestor(
              of: find.text('DEFAULT'),
              matching: find.byType(RotatedBox),
            ),
          );
          expect(rotation.quarterTurns, 1);
          expect(find.byType(SectionContainer), findsOneWidget);
          expect(tester.getTopLeft(find.text('Body')).dx, greaterThan(0));

          await tester.pumpWidget(
            const FluentApp(
              home: HistoryStageLayoutScope(
                isHorizontal: true,
                paneWidth: 340,
                availableHeight: 600,
                child: HistoryStageSection(
                  title: 'Horizontal Desktop',
                  desktopOrientation: SectionTitleOrientation.horizontal,
                  child: SizedBox(width: 240, height: 120, child: Text('Body')),
                ),
              ),
            ),
          );

          expect(find.text('Horizontal Desktop'), findsOneWidget);
          expect(find.byType(RotatedBox), findsNothing);
          expect(find.byType(SectionContainer), findsOneWidget);
          expect(tester.getTopLeft(find.text('Body')).dy, greaterThan(0));
        },
      );
    },
  );
}
