import 'dart:io';
import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';

import '../utils/storage_key_manager.dart';
import 'atomic_json_storage.dart';
import 'rune_log.dart';

const storageName = 'rune';

Future<String> getSettingsPath() async {
  if (Platform.isLinux || Platform.isWindows) {
    return (await getApplicationSupportDirectory()).path;
  }

  return (await getApplicationDocumentsDirectory()).path;
}

/// Returns the platform-appropriate volatile cache directory for Rune, or
/// `null` on web or when the directory cannot be resolved (for example in
/// widget tests without a mocked `path_provider`).
Future<String?> getCachePath() async {
  if (kIsWeb) return null;
  try {
    return (await getApplicationCacheDirectory()).path;
  } catch (error) {
    warn$('Could not resolve application cache directory: $error');
    return null;
  }
}

/// Returns [value] if it is a [T], or null as if the setting was never saved,
/// so that one stored value of the wrong type cannot stop Rune from starting.
T? castSetting<T>(String key, Object? value) {
  if (value is T?) return value;

  warn$("Ignoring setting $key: expected $T, found ${value.runtimeType}");
  return null;
}

class SettingsManager {
  static final SettingsManager _instance = SettingsManager._internal();
  static bool _useInMemoryForTesting = false;
  factory SettingsManager() => _instance;

  /// Uses non-persistent settings; call before the first [SettingsManager] access.
  @visibleForTesting
  static void useInMemoryForTesting() {
    _useInMemoryForTesting = true;
  }

  late AtomicJsonStorage _storage;
  bool _initialized = false;
  Future<void>? _initFuture;

  final Map<String, StreamController<dynamic>> _controllers = {};

  SettingsManager._internal() {
    _initFuture = _init();
  }

  Future<void> _init() async {
    if (_initialized) return;

    if (_useInMemoryForTesting) {
      _storage = AtomicJsonStorage.inMemory(storageName);
      await _storage.init();
      _initialized = true;
      return;
    }

    final path = await getSettingsPath();
    info$("Initializing config file at: $path");

    _storage = AtomicJsonStorage(storageName, path);

    await _storage.init();

    _initialized = true;
  }

  Future<T?> getValue<T>(String key) async {
    // Always await the same future setValue awaits, so a read issued after a
    // write observes it (microtasks on one future run in issue order).
    await _initFuture;
    String storageKey = StorageKeyManager.getStorageKey(key);
    return castSetting<T>(storageKey, _storage.read(storageKey));
  }

  Future<void> setValue<T>(String key, T value) async {
    await _initFuture;
    String storageKey = StorageKeyManager.getStorageKey(key);
    final existing = _storage.read(storageKey);
    if (existing == value) return;
    await _storage.write(storageKey, value);

    // Notify listeners if any
    if (_controllers.containsKey(storageKey)) {
      _controllers[storageKey]!.add(value);
    }
  }

  Future<void> removeValue<T>(String key) async {
    await _initFuture;
    String storageKey = StorageKeyManager.getStorageKey(key);
    await _storage.remove(storageKey);

    // Notify listeners if any
    if (_controllers.containsKey(storageKey)) {
      _controllers[storageKey]!.add(null);
    }
  }

  /// Waits for all pending settings writes to be flushed to disk.
  Future<void> flush() async {
    await _initFuture;
    await _storage.flush();
  }

  StreamSubscription listenValue<T>(
    String key,
    void Function(T? value) callback,
  ) {
    String storageKey = StorageKeyManager.getStorageKey(key);

    if (!_controllers.containsKey(storageKey)) {
      _controllers[storageKey] = StreamController<T?>.broadcast();
    }

    return (_controllers[storageKey]! as StreamController<T?>).stream.listen(
      callback,
    );
  }
}
