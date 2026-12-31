import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../main.dart' as app_main;
import '../../providers/router_path.dart';
import '../../utils/router/history.dart';
import '../../utils/router/modal_route_entry.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';
import '../../widgets/shortcuts/router_actions_manager.dart';

void main() {
  Future<void> showSettings() async {
    await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .handlePlatformMessage(
          'ci.not.rune/menu',
          const StandardMethodCodec().encodeMethodCall(
            const MethodCall('showSettings'),
          ),
          (_) {},
        );
  }

  testWidgets('native Settings respects library and modal navigation guards', (
    tester,
  ) async {
    app_main.cafeMode = false;
    $history.reset();
    $router.update('/library', null);
    addTearDown(() {
      $history.reset();
      $router.update('/library', null);
    });

    await tester.pumpWidget(const NavigationShortcutManager(SizedBox()));
    await showSettings();
    expect($router.path, '/library');

    await tester.pumpWidget(
      NavigationShortcutManager(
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
      ),
    );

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
