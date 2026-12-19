import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../l10n/app_localizations.dart';
import '../../main.dart' show cafeMode, rootNavigatorKey;
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../providers/visualizer_lab.dart';
import '../../utils/navigation/back_action.dart';
import '../../utils/navigation/back_intent.dart';
import '../../utils/platform.dart';
import '../../utils/router/history.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/directional_input/directional_focus.dart';
import '../../widgets/directional_input/directional_input_scope.dart';
import '../../widgets/router/library_back_scope.dart';
import '../../widgets/router/no_effect_page_route.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool strictOrientation = true]) =>
      false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool overlayOpen = false;

  @override
  void setOverlayOpen(bool open) => overlayOpen = open;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Sends the Back of the system that no key handler took, as the engine does,
/// and returns how many times the app answered by asking the system to leave
/// it.
Future<int> _systemBack(WidgetTester tester) async {
  var exits = 0;
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.platform,
    (call) async {
      if (call.method == 'SystemNavigator.pop') exits++;
      return null;
    },
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      null,
    ),
  );
  await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
    SystemChannels.navigation.name,
    SystemChannels.navigation.codec.encodeMethodCall(
      const MethodCall('popRoute'),
    ),
    (_) {},
  );
  return exits;
}

Widget _button(String label) => Button(
  focusNode: FocusNode(debugLabel: label),
  onPressed: () {},
  child: Text(label),
);

bool _focused(WidgetTester tester, String label) => tester
    .widget<Button>(find.widgetWithText(Button, label))
    .focusNode!
    .hasPrimaryFocus;

/// The open library as the app shows it: its page over the welcome page in
/// the app's navigator, a navigation bar with a link for each page at the top
/// of the library, and the pages in a navigator of their own.
Widget _library({required String path, required _Lab lab}) => MultiProvider(
  providers: [
    ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
    ChangeNotifierProvider<ResponsiveProvider>(create: (_) => _Responsive()),
  ],
  child: FluentApp(
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    navigatorKey: rootNavigatorKey,
    builder: (context, child) => DirectionalInputScope(child: child!),
    initialRoute: path,
    onGenerateRoute: (settings) {
      if (settings.name == '/') {
        return PageRouteBuilder<void>(
          settings: settings,
          pageBuilder: (context, _, _) => const Text('Welcome'),
        );
      }
      return RuneLibraryPageRoute<void>(
        settings: settings,
        builder: (context) => LibraryBackScope(
          child: Column(
            children: [
              DirectionalRegion(
                region: ShellRegion.navigation,
                child: Row(
                  children: [
                    for (final (link, label) in [
                      ('/library', 'Library'),
                      ('/settings', 'Settings'),
                    ])
                      DirectionalInitialFocus(
                        enabled: link == path,
                        child: _button(label),
                      ),
                  ],
                ),
              ),
              Expanded(
                child: DirectionalRegion(
                  region: ShellRegion.content,
                  child: Navigator(
                    key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
                    initialRoute: settings.name,
                    onGenerateRoute: (settings) => PageRouteBuilder<void>(
                      settings: settings,
                      transitionDuration: Duration.zero,
                      reverseTransitionDuration: Duration.zero,
                      pageBuilder: (context, _, _) =>
                          Center(child: _button('Item of ${settings.name}')),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      );
    },
  ),
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  tearDown(() => debugIsTvOS = null);

  group('with a remote and a library open', () {
    late _Lab lab;

    Future<void> open(WidgetTester tester, String path) async {
      debugIsTvOS = true;
      cafeMode = false;
      $router.update(path, null);
      $history.reset(path);
      lab = _Lab();
      addTearDown(lab.dispose);
      addTearDown(() {
        $router.update('/library', null);
        $history.reset();
      });
      await tester.pumpWidget(_library(path: path, lab: lab));
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Item of $path'), isTrue);
    }

    bool back() => BackAction().invoke(const BackIntent());

    testWidgets('Back on a page at the top moves the focus to its link, and '
        'is the system\'s from there', (tester) async {
      await open(tester, '/settings');

      expect(back(), isTrue);
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Settings'), isTrue);
      expect($router.path, '/settings');

      expect(back(), isFalse);
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Settings'), isTrue);
      expect($router.path, '/settings');
      expect(find.text('Item of /settings'), findsOneWidget);
    });

    testWidgets('a Back that no key handler took does the same, and is passed '
        'on from the navigation bar without leaving the library', (
      tester,
    ) async {
      await open(tester, '/library');

      expect(await _systemBack(tester), 0);
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Library'), isTrue);

      // Not handled, so the framework hands it to the system, once. The
      // library stays as it is for the way back.
      expect(await _systemBack(tester), 1);
      await tester.pumpAndSettle();
      expect(find.text('Welcome'), findsNothing);
      expect(find.text('Item of /library'), findsOneWidget);
      expect($router.path, '/library');
    });

    testWidgets('Back on a page below the top goes back a page', (
      tester,
    ) async {
      await open(tester, '/library');
      $push('/artists');
      await tester.pumpAndSettle();
      expect(_focused(tester, 'Item of /artists'), isTrue);

      expect(back(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
      expect(find.text('Item of /library'), findsOneWidget);
    });

    testWidgets('Back closes the visualizer lab before it leaves its page', (
      tester,
    ) async {
      await open(tester, '/cover_wall');
      lab.overlayOpen = true;

      expect(back(), isTrue);
      await tester.pumpAndSettle();
      expect(lab.overlayOpen, isFalse);
      expect($router.path, '/cover_wall');

      expect(back(), isTrue);
      await tester.pumpAndSettle();
      expect($router.path, '/library');
    });
  });

  test('Back with nothing to go back from is left to the system with a '
      'remote', () {
    debugIsTvOS = true;
    final action = BackAction();
    expect(
      action.toKeyEventResult(const BackIntent(), false),
      KeyEventResult.ignored,
    );
    expect(
      action.toKeyEventResult(const BackIntent(), true),
      KeyEventResult.handled,
    );
  });

  test('Back is always taken without a remote', () {
    final action = BackAction();
    expect(
      action.toKeyEventResult(const BackIntent(), false),
      KeyEventResult.handled,
    );
  });

  test('Back before a library is open has nothing to go back from', () {
    expect(BackAction().invoke(const BackIntent()), isFalse);
  });
}
