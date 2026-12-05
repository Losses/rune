import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/main.dart' show rootNavigatorKey;
import 'package:rune/utils/add_library_flows.dart';
import 'package:rune/utils/android_media_permission.dart';
import 'package:rune/utils/router/history.dart';

const _channel = MethodChannel('ci.not.rune/media_permissions');

const _notification = 'notification';
const _manageExternalStorage = 'allFiles';
const _audio = 'audio';

class _FakePermissionPlatform {
  _FakePermissionPlatform({
    required this.statuses,
    this.sdkInt = 33,
    this.requestResults = const {},
    this.afterSettings = const {},
  });

  final Map<String, bool> statuses;
  final int sdkInt;
  final Map<String, bool> requestResults;
  final Map<String, bool> afterSettings;

  final requested = <String>[];
  int settingsOpens = 0;

  Future<Object?> handle(MethodCall call) async {
    switch (call.method) {
      case 'sdkInt':
        return sdkInt;
      case 'request':
        final permission = call.arguments as String;
        requested.add(permission);
        return requestResults[permission] ?? statuses[permission] ?? false;
      case 'openSettings':
        settingsOpens++;
        statuses.addAll(afterSettings);
        return statuses[call.arguments] ?? false;
      default:
        throw MissingPluginException(call.method);
    }
  }
}

void _install(_FakePermissionPlatform platform) {
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(_channel, platform.handle);
  addTearDown(
    () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, null),
  );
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
  });

  test('off Android the flow proceeds without touching permissions', () async {
    debugOnAndroid = false;
    final platform = _FakePermissionPlatform(statuses: {});
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, isEmpty);
  });

  test('Android 13+ requests the audio media permission', () async {
    debugOnAndroid = true;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: false,
        _manageExternalStorage: true,
        _notification: true,
      },
      requestResults: {_audio: true},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, contains(_audio));
  });

  test(
    'below Android 13 delegates media read and skips notifications',
    () async {
      debugOnAndroid = true;
      final platform = _FakePermissionPlatform(
        sdkInt: 32,
        statuses: {_audio: false, _manageExternalStorage: true},
        requestResults: {_audio: true},
      );
      _install(platform);

      expect(await requestAndroidPermission(), isTrue);
      expect(platform.requested, contains(_audio));
      expect(platform.requested, isNot(contains(_notification)));
    },
  );

  test('below Android 11 skips the all-files access permission', () async {
    debugOnAndroid = true;
    final platform = _FakePermissionPlatform(
      sdkInt: 29,
      statuses: {_audio: true},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, isNot(contains(_manageExternalStorage)));
  });

  test('a denied all-files access still goes through its request', () async {
    debugOnAndroid = true;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: true,
        _manageExternalStorage: false,
        _notification: true,
      },
      requestResults: {_manageExternalStorage: true},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, contains(_manageExternalStorage));
  });

  test(
    'Android 13+ asks for the playback notification without blocking',
    () async {
      debugOnAndroid = true;
      final platform = _FakePermissionPlatform(
        statuses: {
          _audio: true,
          _manageExternalStorage: true,
          _notification: false,
        },
        requestResults: {_notification: false},
      );
      _install(platform);

      expect(await requestAndroidPermission(), isTrue);
      expect(platform.requested, contains(_notification));
    },
  );

  testWidgets(
    'denied all-files access opens a settings dialog and rechecks access',
    (tester) async {
      debugOnAndroid = true;
      final platform = _FakePermissionPlatform(
        statuses: {_audio: true, _manageExternalStorage: false},
        afterSettings: {_manageExternalStorage: true},
      );
      _install(platform);
      $history.reset();
      addTearDown($history.reset);

      await tester.pumpWidget(_app());
      final result = requestAndroidPermission();
      await tester.pumpAndSettle();

      expect(find.text('Permission Needed'), findsOneWidget);
      await tester.tap(find.widgetWithText(FilledButton, 'Settings'));
      await tester.pumpAndSettle();

      expect(await result, isTrue);
      expect(platform.settingsOpens, 1);
    },
  );

  testWidgets('declining the settings dialog stops the flow', (tester) async {
    debugOnAndroid = true;
    final platform = _FakePermissionPlatform(
      statuses: {_audio: true, _manageExternalStorage: false},
    );
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    final result = requestAndroidPermission();
    await tester.pumpAndSettle();

    expect(find.text('Permission Needed'), findsOneWidget);
    await tester.tap(find.widgetWithText(Button, 'Cancel'));
    await tester.pumpAndSettle();

    expect(await result, isFalse);
    expect(platform.settingsOpens, 0);
  });

  testWidgets(
    'returning from settings without all-files access stops the flow',
    (tester) async {
      debugOnAndroid = true;
      final platform = _FakePermissionPlatform(
        statuses: {_audio: true, _manageExternalStorage: false},
      );
      _install(platform);
      $history.reset();
      addTearDown($history.reset);

      await tester.pumpWidget(_app());
      final result = requestAndroidPermission();
      await tester.pumpAndSettle();

      expect(find.text('Permission Needed'), findsOneWidget);
      await tester.tap(find.widgetWithText(FilledButton, 'Settings'));
      await tester.pumpAndSettle();

      expect(await result, isFalse);
      expect(platform.settingsOpens, 1);
    },
  );

  testWidgets('a denied media request opens the settings dialog', (
    tester,
  ) async {
    debugOnAndroid = true;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: false,
        _manageExternalStorage: true,
        _notification: true,
      },
      requestResults: {_audio: false},
      afterSettings: {_audio: true},
    );
    _install(platform);
    $history.reset();
    addTearDown($history.reset);

    await tester.pumpWidget(_app());
    final result = requestAndroidPermission();
    await tester.pumpAndSettle();

    expect(find.text('Permission Needed'), findsOneWidget);
    await tester.tap(find.widgetWithText(FilledButton, 'Settings'));
    await tester.pumpAndSettle();

    expect(await result, isTrue);
    expect(platform.settingsOpens, 1);
  });
}
