import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../config/navigation.dart';
import '../../main.dart' show cafeMode, rootNavigatorKey;
import '../../providers/router_path.dart';
import '../../utils/navigation/utils/escape_from_cover_art_wall.dart';
import '../../utils/navigation/utils/escape_from_lyrics.dart';
import '../../utils/navigation/utils/navigation_backward.dart';
import '../../utils/router/history.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

Route<void> _plainRoute(RouteSettings settings) {
  return PageRouteBuilder<void>(
    settings: settings,
    transitionDuration: Duration.zero,
    reverseTransitionDuration: Duration.zero,
    pageBuilder: (context, _, _) => Text('route:${settings.name}'),
  );
}

void main() {
  setUp(() {
    cafeMode = false;
    $router.update('/library', null);
    $history.reset();
  });

  testWidgets(
    'root replace to / updates router path and does not block returning to /library',
    (tester) async {
      await tester.pumpWidget(
        FluentApp(
          navigatorKey: rootNavigatorKey,
          initialRoute: '/library',
          onGenerateRoute: _plainRoute,
        ),
      );
      await tester.pumpAndSettle();

      $$replace('/');
      await tester.pumpAndSettle();

      expect($router.path, '/');
      expect($history.currentPage?.name, '/');
      expect(find.text('route:/'), findsOneWidget);

      // The root navigation item's onTap guard checks `path != '/library'`.
      final rootNavItem = navigationItems.firstWhere((item) => item.path == '/');
      final context = tester.element(find.text('route:/'));
      rootNavItem.onTap!(context);
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect($history.currentPage?.name, '/library');
      expect(find.text('route:/library'), findsOneWidget);
    },
  );

  testWidgets(
    'root replace to /cover_wall keeps router path in sync and allows escaping to /library',
    (tester) async {
      await tester.pumpWidget(
        FluentApp(
          navigatorKey: rootNavigatorKey,
          initialRoute: '/',
          onGenerateRoute: (settings) {
            if (settings.name == '/') {
              return _plainRoute(settings);
            }
            return PageRouteBuilder<void>(
              settings: settings,
              transitionDuration: Duration.zero,
              reverseTransitionDuration: Duration.zero,
              pageBuilder: (context, _, _) => Navigator(
                key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
                initialRoute: settings.name,
                onGenerateRoute: _plainRoute,
              ),
            );
          },
        ),
      );
      await tester.pumpAndSettle();

      $$replace('/cover_wall');
      await tester.pumpAndSettle();

      expect($router.path, '/cover_wall');
      expect($history.currentPage?.name, '/cover_wall');
      expect(find.text('route:/cover_wall'), findsOneWidget);

      expect(escapeFromCoverArtWall(), isTrue);
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(find.text('route:/library'), findsOneWidget);

      // Return to '/' first so the nested navigator unmounts before mounting again.
      $$replace('/');
      await tester.pumpAndSettle();
      $$replace('/cover_wall');
      await tester.pumpAndSettle();
      expect($router.path, '/cover_wall');

      expect(navigationBackward(), isTrue);
      await tester.pumpAndSettle();

      expect($router.path, '/library');
      expect(find.text('route:/library'), findsOneWidget);

      // Shallow-stack /lyrics must also fall back to /library instead of '/'.
      $$replace('/');
      await tester.pumpAndSettle();
      $$replace('/lyrics');
      await tester.pumpAndSettle();
      expect($router.path, '/lyrics');

      expect(escapeFromLyrics(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');

      $$replace('/');
      await tester.pumpAndSettle();
      $$replace('/lyrics');
      await tester.pumpAndSettle();
      expect($router.path, '/lyrics');

      expect(navigationBackward(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(find.text('route:/library'), findsOneWidget);
    },
  );
}
