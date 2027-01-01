import 'dart:async';

import 'package:flutter/foundation.dart';

import '../../bindings/bindings.dart';
import '../rune_log.dart';
import '../settings_manager.dart';
import 'request_failure.dart';

typedef NodeInitializer = Future<void> Function();

bool _nodeInitialized = false;
Future<bool>? _inFlightInit;
NodeInitializer _initializer = _defaultInitializeNode;

/// Whether the Rust node has been initialized in this process.
bool get isNodeInitialized => _nodeInitialized;

Future<void> _defaultInitializeNode() async {
  final configPath = await getSettingsPath();
  final cachePath = await getCachePath();
  await awaitResponse(
    'InitializeNodeRequest',
    InitializeNodeResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => InitializeNodeRequest(
      configPath: configPath,
      cachePath: cachePath,
      callId: callId,
    ).sendSignalToRust(),
  );
}

/// Ensures the Rust node is initialized, coalescing concurrent callers and
/// retrying automatically if an earlier attempt failed or timed out.
Future<bool> ensureNodeInitialized() {
  if (_nodeInitialized) {
    return Future<bool>.value(true);
  }
  final pending = _inFlightInit;
  if (pending != null) {
    return pending;
  }

  final future = _runInitialize();
  _inFlightInit = future;
  return future;
}

Future<bool> _runInitialize() async {
  try {
    await _initializer();
    _nodeInitialized = true;
    return true;
  } on TimeoutException {
    error$('Device initialization did not answer within 30 seconds');
    return false;
  } on RequestFailure catch (failure) {
    error$('Could not initialize this device: ${failure.detail}');
    return false;
  } on Object catch (error) {
    error$('Could not initialize this device: $error');
    return false;
  } finally {
    _inFlightInit = null;
  }
}

@visibleForTesting
void configureNodeInitializerForTest(NodeInitializer initializer) {
  _initializer = initializer;
  _nodeInitialized = false;
  _inFlightInit = null;
}

@visibleForTesting
void resetNodeInitializationForTest() {
  _initializer = _defaultInitializeNode;
  _nodeInitialized = false;
  _inFlightInit = null;
}
