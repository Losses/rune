import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../main.dart' show cafeMode;
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../screens/cover_wall/widgets/back_button.dart' as cover_wall;
import '../../screens/lyrics/widgets/lyrics_layout.dart';
import '../../utils/navigation/utils/escape_from_cover_art_wall.dart';
import '../../utils/navigation/utils/escape_from_lyrics.dart';
import '../../utils/router/context_menu_route_entry.dart';
import '../../utils/router/history.dart';
import '../../utils/router/local_state_route_entry.dart';
import '../../utils/router/modal_route_entry.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/playback_controller/cover_wall_button.dart';
import '../../widgets/playback_controller/lyric_button.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

List<String> _historyNames() => [
  for (final entry in $history.history) entry.name,
];

Route<void> _route(RouteSettings settings) {
  return PageRouteBuilder<void>(
    settings: settings,
    transitionDuration: Duration.zero,
    reverseTransitionDuration: Duration.zero,
    pageBuilder: (context, _, _) {
      return switch (settings.name) {
        '/cover_wall' => const Stack(
          children: [
            Text('route:/cover_wall'),
            Positioned(top: 0, left: 0, child: cover_wall.BackButton()),
          ],
        ),
        '/lyrics' => const Stack(
          children: [
            Text('route:/lyrics'),
            Positioned(top: 0, left: 0, child: LyricsBackButton()),
          ],
        ),
        _ => Text('route:${settings.name}'),
      };
    },
  );
}

Future<void> _pumpNavigator(
  WidgetTester tester, {
  String initialRoute = '/library',
  Size size = const Size(400, 800),
}) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  addTearDown(tester.view.reset);

  cafeMode = false;
  $router.update(initialRoute, null);
  $history.reset(initialRoute);

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
        ChangeNotifierProvider<ResponsiveProvider>(
          create: (_) => ResponsiveProvider(sizes, () async => null),
        ),
        ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
      ],
      child: FluentApp(
        navigatorKey: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
        initialRoute: initialRoute,
        onGenerateRoute: _route,
        builder: (context, child) => RevealEffectContext(child: child!),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  setUp(() {
    cafeMode = false;
    $router.update('/library', null);
    $history.reset();
  });

  tearDown(() {
    cafeMode = false;
    $router.update('/library', null);
    $history.reset();
  });

  testWidgets(
    'Cover Wall back button pops to /library and repeated stale taps do not re-push /cover_wall',
    (tester) async {
      await _pumpNavigator(tester);

      showCoverArtWall();
      await tester.pumpAndSettle();
      expect($router.path, '/cover_wall');
      expect(_historyNames(), ['/library', '/cover_wall']);

      await tester.tap(find.byType(cover_wall.BackButton));
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/library'), findsOneWidget);

      // Repeated escape calls while already on /library must be no-ops.
      expect(escapeFromCoverArtWall(), isFalse);
      expect(escapeFromCoverArtWall(), isFalse);
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/cover_wall'), findsNothing);
    },
  );

  testWidgets(
    'Lyrics back button pops to /library and repeated stale taps do not re-push /lyrics',
    (tester) async {
      await _pumpNavigator(tester);

      showLyrics();
      await tester.pumpAndSettle();
      expect($router.path, '/lyrics');
      expect(_historyNames(), ['/library', '/lyrics']);

      await tester.tap(find.byType(LyricsBackButton));
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/library'), findsOneWidget);

      // Repeated escape calls while already on /library must be no-ops.
      expect(escapeFromLyrics(), isFalse);
      expect(escapeFromLyrics(), isFalse);
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/lyrics'), findsNothing);
    },
  );

  testWidgets(
    'repeated \$push calls for /cover_wall or /lyrics do not stack duplicates',
    (tester) async {
      await _pumpNavigator(tester);

      $push('/cover_wall');
      $push('/cover_wall');
      $push('/cover_wall');
      await tester.pumpAndSettle();

      expect($router.path, '/cover_wall');
      expect(_historyNames(), ['/library', '/cover_wall']);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);

      $push('/lyrics');
      $push('/lyrics');
      $push('/lyrics');
      await tester.pumpAndSettle();

      expect($router.path, '/lyrics');
      expect(_historyNames(), ['/library', '/lyrics']);

      expect(escapeFromLyrics(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
    },
  );

  testWidgets(
    'switching between /cover_wall and /lyrics replaces the top route and escapes cleanly to /library',
    (tester) async {
      await _pumpNavigator(tester);

      showCoverArtWall();
      await tester.pumpAndSettle();
      expect(_historyNames(), ['/library', '/cover_wall']);

      showLyrics();
      await tester.pumpAndSettle();
      expect($router.path, '/lyrics');
      expect(_historyNames(), ['/library', '/lyrics']);

      showCoverArtWall();
      await tester.pumpAndSettle();
      expect($router.path, '/cover_wall');
      expect(_historyNames(), ['/library', '/cover_wall']);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/library'), findsOneWidget);
    },
  );

  testWidgets(
    'escapeFromCoverArtWall and escapeFromLyrics drain pre-existing duplicate entries',
    (tester) async {
      await _pumpNavigator(tester);

      // Simulate a stack that already accumulated duplicate /cover_wall entries.
      $history.push(const RouteSettings(name: '/cover_wall'));
      $state().pushNamed('/cover_wall');
      $history.push(const RouteSettings(name: '/cover_wall'));
      $state().pushNamed('/cover_wall');
      $router.update('/cover_wall', null);
      await tester.pumpAndSettle();
      expect(_historyNames(), ['/library', '/cover_wall', '/cover_wall']);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);

      // Simulate a stack that already accumulated duplicate /lyrics entries.
      $history.push(const RouteSettings(name: '/lyrics'));
      $state().pushNamed('/lyrics');
      $history.push(const RouteSettings(name: '/lyrics'));
      $state().pushNamed('/lyrics');
      $router.update('/lyrics', null);
      await tester.pumpAndSettle();
      expect(_historyNames(), ['/library', '/lyrics', '/lyrics']);

      expect(escapeFromLyrics(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
    },
  );

  testWidgets(
    'escapeFromCoverArtWall replaces with /library on a shallow stack without looping',
    (tester) async {
      await _pumpNavigator(tester, initialRoute: '/cover_wall');
      expect(find.text('route:/cover_wall'), findsOneWidget);
      expect(_historyNames(), ['/cover_wall']);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/library'), findsOneWidget);
    },
  );

  testWidgets(
    'escapeFromLyrics replaces with /library on a shallow stack without looping',
    (tester) async {
      await _pumpNavigator(tester, initialRoute: '/lyrics');
      expect(find.text('route:/lyrics'), findsOneWidget);
      expect(_historyNames(), ['/lyrics']);

      expect(escapeFromLyrics(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(_historyNames(), ['/library']);
      expect(find.text('route:/library'), findsOneWidget);
    },
  );

  testWidgets(
    'escapeFromCoverArtWall and escapeFromLyrics return false without throwing when navigator is unmounted',
    (tester) async {
      await tester.pumpWidget(const SizedBox.shrink());
      expect($hasLibraryNavigator, isFalse);

      $router.update('/cover_wall', null);
      $history.reset('/cover_wall');
      expect(escapeFromCoverArtWall(), isFalse);
      expect($router.path, '/cover_wall');
      expect(_historyNames(), ['/cover_wall']);

      $router.update('/lyrics', null);
      $history.reset('/lyrics');
      expect(escapeFromLyrics(), isFalse);
      expect($router.path, '/lyrics');
      expect(_historyNames(), ['/lyrics']);
    },
  );

  testWidgets(
    'escapeFromCoverArtWall and escapeFromLyrics do not pop modal, context menu, or local state overlays',
    (tester) async {
      await _pumpNavigator(tester);

      for (final (route, escape) in [
        ('/cover_wall', escapeFromCoverArtWall),
        ('/lyrics', escapeFromLyrics),
      ]) {
        $push(route);
        await tester.pumpAndSettle();
        expect($router.path, route);
        expect(_historyNames(), ['/library', route]);

        // Dismissible ModalRouteEntry
        var modalPopped = 0;
        final dismissibleModal = ModalRouteEntry(
          name: 'modal:dismissible',
          canPop: () => (true, null),
          pop: () => modalPopped++,
        );
        $history.pushModal(dismissibleModal);
        expect(escape(), isFalse);
        expect(modalPopped, 0);
        expect($router.path, route);
        expect(_historyNames(), ['/library', route, 'modal:dismissible']);
        $history.remove(dismissibleModal);

        // Non-dismissible ModalRouteEntry
        modalPopped = 0;
        final nonDismissibleModal = ModalRouteEntry(
          name: 'modal:locked',
          canPop: () => (false, null),
          pop: () => modalPopped++,
        );
        $history.pushModal(nonDismissibleModal);
        expect(escape(), isFalse);
        expect(modalPopped, 0);
        expect($router.path, route);
        expect(_historyNames(), ['/library', route, 'modal:locked']);
        $history.remove(nonDismissibleModal);

        // ContextMenuRouteEntry
        var menuPopped = 0;
        final menu = ContextMenuRouteEntry(
          name: 'menu:test',
          pop: () => menuPopped++,
        );
        $history.pushContextMenu(menu);
        expect(escape(), isFalse);
        expect(menuPopped, 0);
        expect($router.path, route);
        expect(_historyNames(), ['/library', route, 'menu:test']);
        $history.remove(menu);

        // LocalStateRouteEntry
        var localPopped = 0;
        final localState = LocalStateRouteEntry(
          id: 'selection',
          ownerRoute: route,
          onPop: () => localPopped++,
        );
        $history.pushLocalState(localState);
        expect(escape(), isFalse);
        expect(localPopped, 0);
        expect($router.path, route);
        expect(_historyNames(), ['/library', route, 'local:$route:selection']);
        $history.remove(localState);

        // Clean escape after overlays are removed.
        expect(escape(), isTrue);
        await tester.pumpAndSettle();
        expect($router.path, '/library');
        expect(_historyNames(), ['/library']);
      }
    },
  );

  testWidgets(
    '\$push pops back to existing /cover_wall or /lyrics below current page without duplicating',
    (tester) async {
      await _pumpNavigator(tester);

      $push('/cover_wall');
      await tester.pumpAndSettle();
      $push('/album');
      await tester.pumpAndSettle();
      expect(_historyNames(), ['/library', '/cover_wall', '/album']);

      expect($push('/cover_wall'), isNull);
      await tester.pumpAndSettle();
      expect($router.path, '/cover_wall');
      expect(_historyNames(), ['/library', '/cover_wall']);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();

      $push('/lyrics');
      await tester.pumpAndSettle();
      $push('/artist');
      await tester.pumpAndSettle();
      expect(_historyNames(), ['/library', '/lyrics', '/artist']);

      expect($push('/lyrics'), isNull);
      await tester.pumpAndSettle();
      expect($router.path, '/lyrics');
      expect(_historyNames(), ['/library', '/lyrics']);
    },
  );

  testWidgets(
    '\$push(\'/search\') when /search is already the current page is a no-op returning null',
    (tester) async {
      await _pumpNavigator(tester);

      $push('/search');
      await tester.pumpAndSettle();
      expect($router.path, '/search');
      expect(_historyNames(), ['/library', '/search']);

      expect($push('/search'), isNull);
      await tester.pumpAndSettle();
      expect($router.path, '/search');
      expect(_historyNames(), ['/library', '/search']);
    },
  );
}
