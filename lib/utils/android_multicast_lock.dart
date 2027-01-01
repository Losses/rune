import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'rune_log.dart';

bool? _debugOnAndroid;

/// Stands in for the Android platform check in a test, which sets it back to
/// null when it is done.
@visibleForTesting
set debugOnAndroid(bool? value) => _debugOnAndroid = value;

const MethodChannel _channel = MethodChannel('ci.not.rune/multicast_lock');

final Set<Object> _activeHolders = <Object>{};
bool? _reportedActive;
int _requestGeneration = 0;

/// Forgets all active holders and the last reported multicast lock state, for tests.
@visibleForTesting
void resetAndroidMulticastLock() {
  _activeHolders.clear();
  _reportedActive = null;
  _requestGeneration = 0;
}

/// Acquires or releases the Android Wi-Fi multicast lock on behalf of [holder].
///
/// The lock stays active while at least one holder is active. Only state
/// transitions are sent to the platform, and stale failures from older calls
/// never overwrite newer state.
Future<void> setAndroidMulticastLock(
  bool active, {
  required Object holder,
}) async {
  if (!(_debugOnAndroid ?? Platform.isAndroid)) return;
  if (active) {
    _activeHolders.add(holder);
  } else {
    _activeHolders.remove(holder);
  }
  final targetActive = _activeHolders.isNotEmpty;
  if (_reportedActive == targetActive) return;

  final previous = _reportedActive;
  final generation = ++_requestGeneration;
  _reportedActive = targetActive;
  try {
    await _channel.invokeMethod<void>('setActive', targetActive);
  } on PlatformException catch (error) {
    if (generation == _requestGeneration) {
      _reportedActive = previous;
    }
    warn$('Could not update Android multicast lock: $error');
  } on MissingPluginException {
    if (generation == _requestGeneration) {
      _reportedActive = previous;
    }
  }
}
