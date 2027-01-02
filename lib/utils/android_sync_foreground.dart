import 'dart:io';

import 'package:device_info_plus/device_info_plus.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';

import 'dialogs/information/confirm.dart';
import 'dialogs/information/information.dart';
import 'l10n.dart';
import 'router/navigation.dart';
import 'rune_log.dart';

bool? _debugOnAndroid;
int? _debugAndroidSdkInt;

/// Stands in for the Android platform check in a test, which sets it back to
/// null when it is done.
@visibleForTesting
set debugOnAndroid(bool? value) => _debugOnAndroid = value;

/// Stands in for the device's Android SDK level in a test, which sets it back
/// to null when it is done.
@visibleForTesting
set debugAndroidSdkInt(int? value) => _debugAndroidSdkInt = value;

const MethodChannel _channel = MethodChannel('ci.not.rune/sync_foreground');

bool? _reportedActive;
bool _handlerAttached = false;
bool _batteryOffered = false;
bool _interruptedNoticed = false;

/// Forgets what the platform was told and closes the channel handler, for a
/// test that starts from a fresh app run.
@visibleForTesting
void resetAndroidSyncForeground() {
  _channel.setMethodCallHandler(null);
  _reportedActive = null;
  _handlerAttached = false;
  _batteryOffered = false;
  _interruptedNoticed = false;
}

/// Tells the Android runner whether a library scan, analysis, deduplication, or
/// replica metadata sync runs, so its foreground service keeps the process alive
/// while Rune is not in the foreground. Only a change reaches the platform. The
/// first active run offers the battery optimization exemption once, and a
/// service the system refused or timed out is reported in a dialog.
Future<void> updateAndroidSyncForeground(bool active) async {
  if (!(_debugOnAndroid ?? Platform.isAndroid)) return;
  if (!_handlerAttached) {
    _handlerAttached = true;
    _channel.setMethodCallHandler(_platformCall);
  }
  if (_reportedActive == active) return;
  final previous = _reportedActive;
  _reportedActive = active;
  try {
    await _channel.invokeMethod<void>('setActive', active);
  } on PlatformException catch (error) {
    _reportedActive = previous;
    warn$('Could not set the Android sync service: $error');
    return;
  } on MissingPluginException {
    _reportedActive = previous;
    return;
  }
  _interruptedNoticed = false;
  if (active) await _offerBatteryExemption();
}

Future<int> _androidSdkInt() async {
  final debug = _debugAndroidSdkInt;
  if (debug != null) return debug;
  try {
    final info = await DeviceInfoPlugin().androidInfo;
    return info.version.sdkInt;
  } catch (error) {
    warn$('Could not read the Android SDK level: $error');
    return 33;
  }
}

Future<void> _offerBatteryExemption() async {
  if (_batteryOffered) return;
  // The system's exemption screen exists since Android 6.
  if (await _androidSdkInt() < 23) return;
  final bool ignoring;
  try {
    ignoring =
        await _channel.invokeMethod<bool>('isIgnoringBatteryOptimizations') ??
        true;
  } on PlatformException {
    return;
  } on MissingPluginException {
    return;
  }
  if (ignoring) return;
  if (!$$hasRootNavigator) return;
  final context = $$state().context;
  if (!context.mounted) return;
  _batteryOffered = true;
  final s = S.of(context);
  final open = await showConfirmDialog(
    context: context,
    title: s.syncBatteryOptimizationTitle,
    subtitle: s.syncBatteryOptimizationMessage,
    yesLabel: s.syncBatteryOptimizationAllow,
    noLabel: s.cancel,
  );
  if (open != true) return;
  try {
    await _channel.invokeMethod<void>('requestIgnoreBatteryOptimizations');
  } on PlatformException catch (error) {
    warn$('Could not open the battery optimization screen: $error');
  } on MissingPluginException {
    return;
  }
}

Future<void> _platformCall(MethodCall call) async {
  if (call.method != 'interrupted') return;
  final reason = call.arguments;
  if (reason is! String || _interruptedNoticed) return;
  if (!$$hasRootNavigator) return;
  final context = $$state().context;
  if (!context.mounted) return;
  _interruptedNoticed = true;
  final s = S.of(context);
  await showInformationDialog(
    context: context,
    title: s.syncInterruptedTitle,
    subtitle: reason == 'timeout'
        ? s.syncInterruptedTimeout
        : s.syncInterruptedRefused,
  );
}