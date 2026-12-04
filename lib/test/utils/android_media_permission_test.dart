import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/main.dart' show rootNavigatorKey;
import 'package:rune/utils/add_library_flows.dart';
import 'package:rune/utils/android_media_permission.dart';
import 'package:rune/utils/router/history.dart';

const _channel = MethodChannel('flutter.baseflow.com/permissions/methods');

const _storage = 15;
const _notification = 17;
const _manageExternalStorage = 22;
const _audio = 33;

const _denied = 0;
const _granted = 1;
const _restricted = 2;
const _permanentlyDenied = 4;

class _FakePermissionPlatform {
  _FakePermissionPlatform({
    required this.statuses,
    this.requestResults = const {},
    this.afterSettings = const {},
  });

  final Map<int, int> statuses;
  final Map<int, int> requestResults;
  final Map<int, int> afterSettings;

  final checked = <int>[];
  final requested = <List<int>>[];
  int settingsOpens = 0;

  Future<Object?> handle(MethodCall call) async {
    switch (call.method) {
      case 'checkPermissionStatus':
        final permission = call.arguments as int;
        checked.add(permission);
        return statuses[permission] ?? _denied;
      case 'requestPermissions':
        final permissions = (call.arguments as List).cast<int>();
        requested.add(permissions);
        return {
          for (final permission in permissions)
            permission:
                requestResults[permission] ?? statuses[permission] ?? _denied,
        };
      case 'openAppSettings':
        settingsOpens++;
        statuses.addAll(afterSettings);
        return true;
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
    debugAndroidSdkInt = null;
  });

  test('off Android the flow proceeds without touching permissions', () async {
    debugOnAndroid = false;
    final platform = _FakePermissionPlatform(statuses: {});
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.checked, isEmpty);
    expect(platform.requested, isEmpty);
  });

  test('Android 13+ requests the audio media permission', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: _denied,
        _manageExternalStorage: _granted,
        _notification: _granted,
      },
      requestResults: {_audio: _granted},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.checked, contains(_audio));
    expect(platform.requested, contains(equals([_audio])));
  });

  test('below Android 13 requests the legacy storage permission', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 32;
    final platform = _FakePermissionPlatform(
      statuses: {_storage: _denied, _manageExternalStorage: _granted},
      requestResults: {_storage: _granted},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, contains(equals([_storage])));
    expect(platform.requested.expand((it) => it), isNot(contains(_audio)));
  });

  test('below Android 11 skips the all-files access permission', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 29;
    final platform = _FakePermissionPlatform(statuses: {_storage: _granted});
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.checked, isNot(contains(_manageExternalStorage)));
  });

  test('a denied all-files access still goes through its request', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: _granted,
        _manageExternalStorage: _denied,
        _notification: _granted,
      },
      requestResults: {_manageExternalStorage: _granted},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, contains(equals([_manageExternalStorage])));
  });

  test('Android 13+ asks for the playback notification without blocking', () async {
    debugOnAndroid = true;
    debugAndroidSdkInt = 33;
    final platform = _FakePermissionPlatform(
      statuses: {
        _audio: _granted,
        _manageExternalStorage: _granted,
        _notification: _denied,
      },
      requestResults: {_notification: _denied},
    );
    _install(platform);

    expect(await requestAndroidPermission(), isTrue);
    expect(platform.requested, contains(equals([_notification])));
  });

  testWidgets(
    'permanently denied all-files access opens a settings dialog instead of proceeding',
    (tester) async {
      debugOnAndroid = true;
      debugAndroidSdkInt = 33;
      final platform = _FakePermissionPlatform(
        statuses: {_audio: _granted, _manageExternalStorage: _permanentlyDenied},
        afterSettings: {_manageExternalStorage: _granted},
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

  testWidgets(
    'declining the settings dialog stops the flow',
    (tester) async {
      debugOnAndroid = true;
      debugAndroidSdkInt = 33;
      final platform = _FakePermissionPlatform(
        statuses: {_audio: _granted, _manageExternalStorage: _permanentlyDenied},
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
    },
  );

  testWidgets(
    'restricted all-files access opens the settings dialog too',
    (tester) async {
      debugOnAndroid = true;
      debugAndroidSdkInt = 33;
      final platform = _FakePermissionPlatform(
        statuses: {_audio: _granted, _manageExternalStorage: _restricted},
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
    },
  );

  testWidgets(
    'a permanently denied media request opens the settings dialog',
    (tester) async {
      debugOnAndroid = true;
      debugAndroidSdkInt = 33;
      final platform = _FakePermissionPlatform(
        statuses: {
          _audio: _denied,
          _manageExternalStorage: _granted,
          _notification: _granted,
        },
        requestResults: {_audio: _permanentlyDenied},
        afterSettings: {_audio: _granted},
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
}