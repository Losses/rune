import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/android_multicast_lock.dart';

const _channel = MethodChannel('ci.not.rune/multicast_lock');

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  tearDown(() {
    debugOnAndroid = null;
    resetAndroidMulticastLock();
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, null);
  });

  test('off Android the multicast lock never touches the platform', () async {
    debugOnAndroid = false;
    final holder = Object();
    final calls = <MethodCall>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, (call) async {
          calls.add(call);
          return null;
        });

    await setAndroidMulticastLock(true, holder: holder);
    await setAndroidMulticastLock(false, holder: holder);
    expect(calls, isEmpty);
  });

  test('ref-counts multiple holders and sends only state transitions', () async {
    debugOnAndroid = true;
    final holderA = Object();
    final holderB = Object();
    final activeValues = <bool>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, (call) async {
          expect(call.method, 'setActive');
          activeValues.add(call.arguments as bool);
          return null;
        });

    await setAndroidMulticastLock(true, holder: holderA);
    await setAndroidMulticastLock(true, holder: holderA);
    await setAndroidMulticastLock(true, holder: holderB);
    await setAndroidMulticastLock(false, holder: holderA);
    await setAndroidMulticastLock(false, holder: holderA);
    await setAndroidMulticastLock(false, holder: holderB);
    await setAndroidMulticastLock(false, holder: holderB);
    expect(activeValues, [true, false]);
  });

  test('rolls back state when platform call throws PlatformException', () async {
    debugOnAndroid = true;
    final holder = Object();
    var shouldFail = true;
    final activeValues = <bool>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, (call) async {
          if (shouldFail) {
            shouldFail = false;
            throw PlatformException(code: 'security');
          }
          activeValues.add(call.arguments as bool);
          return null;
        });

    await setAndroidMulticastLock(true, holder: holder);
    await setAndroidMulticastLock(true, holder: holder);
    expect(activeValues, [true]);
  });

  test(
    'rolls back state when platform call throws MissingPluginException',
    () async {
      debugOnAndroid = true;
      final holder = Object();
      var shouldFail = true;
      final activeValues = <bool>[];
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(_channel, (call) async {
            if (shouldFail) {
              shouldFail = false;
              throw MissingPluginException();
            }
            activeValues.add(call.arguments as bool);
            return null;
          });

      await setAndroidMulticastLock(true, holder: holder);
      await setAndroidMulticastLock(true, holder: holder);
      expect(activeValues, [true]);
    },
  );

  test(
    'stale failure from older acquire does not clobber newer release state',
    () async {
      debugOnAndroid = true;
      final holder = Object();
      final acquireCompleter = Completer<void>();
      final activeValues = <bool>[];
      var callIndex = 0;

      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(_channel, (call) {
            activeValues.add(call.arguments as bool);
            final index = callIndex++;
            if (index == 0) {
              return acquireCompleter.future;
            }
            return Future<void>.value();
          });

      final acquireFuture = setAndroidMulticastLock(true, holder: holder);
      await setAndroidMulticastLock(false, holder: holder);

      acquireCompleter.completeError(PlatformException(code: 'security'));
      await acquireFuture;

      // Release already succeeded as the latest generation, so another release
      // must remain a no-op rather than re-sending false after stale rollback.
      await setAndroidMulticastLock(false, holder: holder);
      expect(activeValues, [true, false]);
    },
  );
}
