import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../main.dart' as app_main;
import '../../providers/router_path.dart';
import '../../utils/router/context_menu_route_entry.dart';
import '../../utils/router/history.dart';
import '../../utils/router/modal_route_entry.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';
import '../../widgets/shortcuts/router_actions_manager.dart';

void main() {
  Future<void> sendCommand(String channel, String method) async {
    await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .handlePlatformMessage(
          channel,
          const StandardMethodCodec().encodeMethodCall(MethodCall(method)),
          (_) {},
        );
  }

  Future<void> showSettings() =>
      sendCommand('ci.not.rune/menu', 'showSettings');

  Widget library() => FluentApp(
    home: Navigator(
      key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
      initialRoute: '/library',
      onGenerateRoute: (settings) => FluentPageRoute<void>(
        settings: settings,
        builder: (_) => Text(settings.name ?? ''),
      ),
    ),
  );

  setUp(() {
    app_main.cafeMode = false;
    $history.reset();
    $router.update('/library', null);
  });

  tearDown(() {
    $history.reset();
    $router.update('/library', null);
  });

  testWidgets(
    'native commands survive a shortcut manager replacement',
    (tester) async {
      const manager = NavigationShortcutManager(SizedBox());
      await tester.pumpWidget(
        const ColoredBox(color: Color(0xFF000000), child: manager),
      );
      await tester.pumpWidget(
        Stack(
          textDirection: TextDirection.ltr,
          children: [NavigationShortcutManager(library())],
        ),
      );

      if (defaultTargetPlatform == TargetPlatform.android) {
        $push('/settings');
        await tester.pumpAndSettle();
        expect($router.path, '/settings');
        await sendCommand('ci.not.rune/pop', 'pop');
        await tester.pumpAndSettle();
        expect($router.path, '/library');
      } else {
        await showSettings();
        await tester.pumpAndSettle();
        expect($router.path, '/settings');
      }
    },
    variant: TargetPlatformVariant(<TargetPlatform>{
      TargetPlatform.android,
      TargetPlatform.macOS,
    }),
  );

  testWidgets('native Settings reuses the page beneath a context menu', (
    tester,
  ) async {
    await tester.pumpWidget(NavigationShortcutManager(library()));
    await showSettings();
    await tester.pumpAndSettle();
    final settings = $history.currentPage;
    $push('/albums');
    await tester.pumpAndSettle();

    var closed = false;
    $history.pushContextMenu(
      ContextMenuRouteEntry(name: 'playback', pop: () => closed = true),
    );
    await showSettings();
    await tester.pumpAndSettle();

    expect(closed, isTrue);
    expect($history.currentPage, same(settings));
    expect($history.history.map((entry) => entry.name), [
      '/library',
      '/settings',
    ]);
    expect(find.text('/settings'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('native Settings respects library and modal navigation guards', (
    tester,
  ) async {
    await tester.pumpWidget(const NavigationShortcutManager(SizedBox()));
    await showSettings();
    expect($router.path, '/library');

    await tester.pumpWidget(NavigationShortcutManager(library()));

    // The native event can arrive before the dialog registers its route.
    $history.markModalPending('dialog');
    expect($history.hasModal, isFalse);
    await showSettings();
    expect($router.path, '/library');
    expect($history.history, hasLength(1));
    $history.unmarkModalPending('dialog');

    final modal = ModalRouteEntry(name: 'dialog', pop: () {});
    $history.pushModal(modal);
    await showSettings();
    expect($history.current, same(modal));
    expect($router.path, '/library');
    $history.remove(modal);

    await showSettings();
    await tester.pumpAndSettle();
    expect(find.text('/settings'), findsOneWidget);
    await showSettings();
    await tester.pumpAndSettle();
    expect($history.history.map((entry) => entry.name), [
      '/library',
      '/settings',
    ]);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
