import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/l10n/app_localizations_en.dart';
import 'package:rune/main.dart' show rootNavigatorKey;
import 'package:rune/utils/android_sync_foreground.dart';
import 'package:rune/utils/router/history.dart';

final _s = AppLocalizationsEn();

const _channel = MethodChannel('ci.not.rune/sync_foreground');

class _FakeSyncPlatform {
  _FakeSyncPlatform({this.ignoringBatteryOptimizations = true});

  bool ignoringBatteryOptimizations;
  int failSetActiveTimes = 0;

  final activeCalls = <bool>[];
  int batteryQueries = 0;
  int batteryRequests = 0;

  Future<Object?> handle(MethodCall call) async {
    switch (call.method) {
      case 'setActive':
        if (failSetActiveTimes > 0) {
          failSetActiveTimes--;
          throw PlatformException(code: 'refused');
        }
        activeCalls.add(call.arguments as bool);
        return null;
      case 'isIgnoringBatteryOptimizations':
        batteryQueries++;
        return ignoringBatteryOptimizations;
      case 'requestIgnoreBatteryOptimizations':
        batteryRequests++;
        return null;
      default:
        throw MissingPluginException(call.method);
    }
  }
}

void _install(_FakeSyncPlatform platform) {
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(_channel, platform.handle);
  addTearDown(
    () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, null),
  );
}

Future<void> _interrupt(String reason) async {
  final data = const StandardMethodCodec().encodeMethodCall(
    MethodCall('interrupted', reason),
  );
  await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .handlePlatformMessage(_channel.name, data, (_) {});
}

Widget _app() {
  return FluentApp(
    navigatorKey: rootNavigatorKey,
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    home: const Text('home'),
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  tearDown(() {
    debugOnAndroid = null;
    debugAndroidSdkInt = null;
    resetAndroidSyncForeground();
  });

  test('off Android the work state never touches the platform', () async {
    debugOnAndroid = false;
    final platform = _FakeSyncPlatform();
    _install(platform);

    await updateAndroidSyncForeground(true);
    await updateAndroidSyncForeground(false);
    expect(platform.activeCalls, isEmpty);
    expect(platform.batteryQueries, 0);
  });

  test('active work tells the platform once per change', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakeSyncPlatform();
    _install(platform);

    await updateAndroidSyncForeground(true);
    await updateAndroidSyncForeground(true);
    expect(platform.activeCalls, [true]);

    await updateAndroidSyncForeground(false);
    await updateAndroidSyncForeground(false);
    expect(platform.activeCalls, [true, false]);

    await updateAndroidSyncForeground(true);
    expect(platform.activeCalls, [true, false, true]);
  });

  test('a refused setActive is retried on the next update', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakeSyncPlatform()..failSetActiveTimes = 1;
    _install(platform);

    await updateAndroidSyncForeground(true);
    expect(platform.activeCalls, isEmpty);

    await updateAndroidSyncForeground(true);
    expect(platform.activeCalls, [true]);
  });

  test('below Android 6 no battery exemption is offered', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 22;
    final platform = _FakeSyncPlatform(ignoringBatteryOptimizations: false);
    _install(platform);

    await updateAndroidSyncForeground(true);
    expect(platform.activeCalls, [true]);
    expect(platform.batteryQueries, 0);
    expect(platform.batteryRequests, 0);
  });

  testWidgets(
    'active work without the exemption offers it once and opens the screen',
    (tester) async {
      debugOnAndroid = true;
      debugAndroidSdkInt = 33;
      final platform = _FakeSyncPlatform(ignoringBatteryOptimizations: false);
      _install(platform);
      $history.reset();
      addTearDown($history.reset);

      await tester.pumpWidget(_app());
      final first = updateAndroidSyncForeground(true);
      await tester.pumpAndSettle();

      expect(find.text(_s.syncBatteryOptimizationTitle), findsOneWidget);
      await tester.tap(
        find.widgetWithText(FilledButton, _s.syncBatteryOptimizationAllow),
      );
      await tester.pumpAndSettle();
      await first;
      expect(platform.batteryRequests, 1);

      // A later work run does not ask again.
      await updateAndroidSyncForeground(false);
      final second = updateAndroidSyncForeground(true);
      await tester.pumpAndSettle();
      await second;
      expect(find.text(_s.syncBatteryOptimizationTitle), findsNothing);
      expect(platform.batteryRequests, 1);
    },
  );

  testWidgets('declining the exemption offer does not ask again', (
    tester,
  ) async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakeSyncPlatform(ignoringBatteryOptimizations: false);
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    final first = updateAndroidSyncForeground(true);
    await tester.pumpAndSettle();

    expect(find.text(_s.syncBatteryOptimizationTitle), findsOneWidget);
    await tester.tap(find.widgetWithText(Button, _s.cancel));
    await tester.pumpAndSettle();
    await first;
    expect(platform.batteryRequests, 0);

    await updateAndroidSyncForeground(false);
    final second = updateAndroidSyncForeground(true);
    await tester.pumpAndSettle();
    await second;
    expect(find.text(_s.syncBatteryOptimizationTitle), findsNothing);
    expect(platform.batteryRequests, 0);
  });

  testWidgets('an exempt app is never asked', (tester) async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakeSyncPlatform();
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    await updateAndroidSyncForeground(true);
    await tester.pumpAndSettle();

    expect(platform.activeCalls, [true]);
    expect(platform.batteryQueries, 1);
    expect(find.text(_s.syncBatteryOptimizationTitle), findsNothing);
  });

  testWidgets('a foreground refusal is surfaced once per work run', (
    tester,
  ) async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakeSyncPlatform();
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    await updateAndroidSyncForeground(true);
    await tester.pumpAndSettle();

    // The delivery completes only once the dialog it opens is closed.
    final first = _interrupt('refused');
    await tester.pumpAndSettle();
    expect(find.text(_s.syncInterruptedTitle), findsOneWidget);
    expect(find.text(_s.syncInterruptedRefused), findsOneWidget);
    await tester.tap(find.widgetWithText(Button, _s.close));
    await tester.pumpAndSettle();
    await first;

    // The same run does not nag again.
    await _interrupt('refused');
    await tester.pumpAndSettle();
    expect(find.text(_s.syncInterruptedTitle), findsNothing);

    // The next work run surfaces a new refusal.
    await updateAndroidSyncForeground(false);
    await updateAndroidSyncForeground(true);
    final second = _interrupt('refused');
    await tester.pumpAndSettle();
    expect(find.text(_s.syncInterruptedTitle), findsOneWidget);
    await tester.tap(find.widgetWithText(Button, _s.close));
    await tester.pumpAndSettle();
    await second;
  });

  testWidgets('a dataSync timeout is surfaced with its own message', (
    tester,
  ) async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 35;
    final platform = _FakeSyncPlatform();
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    await updateAndroidSyncForeground(true);
    await tester.pumpAndSettle();

    final delivered = _interrupt('timeout');
    await tester.pumpAndSettle();
    expect(find.text(_s.syncInterruptedTitle), findsOneWidget);
    expect(find.text(_s.syncInterruptedTimeout), findsOneWidget);
    await tester.tap(find.widgetWithText(Button, _s.close));
    await tester.pumpAndSettle();
    await delivered;
  });
}