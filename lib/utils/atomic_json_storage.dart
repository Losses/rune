import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'rune_log.dart';

/// A crash-safe, atomic JSON key-value store compatible with `.gs` / `.bak`
/// files previously managed by `get_storage`.
///
/// Guarantees:
/// - All disk writes are serialized and truly awaited by [write] / [remove].
/// - Writes go to a temporary file with `flush: true`, then atomically replace
///   the primary `.gs` file via rename.
/// - `.bak` always holds the **previous** known-good snapshot (rotated before
///   replacing `.gs`), never an unawaited copy of a freshly wiped state.
/// - On startup, if `.gs` is missing, 0-byte, or corrupt JSON, recovery falls
///   back to `.bak` without overwriting `.bak`.
/// - No persistent file handle is kept open between operations.
class AtomicJsonStorage {
  final String name;
  final String directoryPath;

  Map<String, dynamic> _data = <String, dynamic>{};
  List<int>? _lastCommittedBytes;
  bool _initialized = false;
  Future<void>? _initFuture;
  Future<void> _writeQueue = Future<void>.value();
  int _tmpSeq = 0;
  final bool _inMemory;

  AtomicJsonStorage(this.name, this.directoryPath) : _inMemory = false;

  /// Creates a non-persistent store that keeps values for this process only.
  AtomicJsonStorage.inMemory(this.name) : directoryPath = '', _inMemory = true;

  String get _primaryPath => '$directoryPath${Platform.pathSeparator}$name.gs';
  String get _backupPath => '$directoryPath${Platform.pathSeparator}$name.bak';

  /// Initializes the store by loading from `.gs`, falling back to `.bak` on
  /// missing, empty, or corrupt primary files.
  Future<void> init() {
    return _initFuture ??= _initImpl();
  }

  Future<void> _initImpl() async {
    if (_initialized) return;
    if (_inMemory) {
      _initialized = true;
      return;
    }

    final dir = Directory(directoryPath);
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }

    final primary = await _tryReadJsonMap(_primaryPath);
    if (primary.map != null) {
      _data = primary.map!;
      _lastCommittedBytes = primary.rawBytes;
      // Seed backup if missing or empty so a valid fallback exists immediately.
      final bakFile = File(_backupPath);
      final bakMissingOrEmpty =
          !await bakFile.exists() || await bakFile.length() == 0;
      if (bakMissingOrEmpty) {
        try {
          await _writeFileAtomically(_backupPath, primary.rawBytes!);
        } catch (e) {
          warn$('Failed to seed backup $_backupPath: $e');
        }
      }
      _initialized = true;
      return;
    }

    // Primary is missing, empty, corrupt, or unreadable — try backup.
    final backup = await _tryReadJsonMap(_backupPath);
    if (backup.map != null) {
      warn$(
        'Primary settings file $_primaryPath was ${primary.reason}; '
        'recovered from $_backupPath.',
      );
      _data = backup.map!;
      _lastCommittedBytes = backup.rawBytes;
      try {
        await _writeFileAtomically(_primaryPath, backup.rawBytes!);
      } catch (e) {
        warn$('Failed to restore $_primaryPath from backup: $e');
      }
      _initialized = true;
      return;
    }

    if (primary.reason != 'missing') {
      warn$(
        'Settings file $_primaryPath was ${primary.reason} and backup '
        '$_backupPath was ${backup.reason}; starting with empty settings.',
      );
    }
    _data = <String, dynamic>{};
    _initialized = true;
  }

  /// Reads the current in-memory value for [key].
  dynamic read(String key) => _data[key];

  /// Returns an iterable snapshot of all stored keys.
  Iterable<String> getKeys() => List<String>.of(_data.keys);

  /// Updates [key] to [value] and awaits the atomic disk flush.
  Future<void> write(String key, dynamic value) async {
    if (!_initialized) await init();
    _data[key] = value;
    await _enqueueFlush();
  }

  /// Removes [key] and awaits the atomic disk flush.
  Future<void> remove(String key) async {
    if (!_initialized) await init();
    if (!_data.containsKey(key)) return;
    _data.remove(key);
    await _enqueueFlush();
  }

  /// Waits for all queued disk writes to complete.
  Future<void> flush() async {
    if (_initFuture != null) {
      await _initFuture;
    }
    Future<void> pending;
    do {
      pending = _writeQueue;
      await pending;
    } while (!identical(pending, _writeQueue));
  }

  Future<void> _enqueueFlush() {
    final snapshot = utf8.encode(jsonEncode(_data));
    if (_inMemory) return Future<void>.value();
    final next = _writeQueue.then((_) => _flushBytes(snapshot));
    // Keep the queue alive even if a single write fails.
    _writeQueue = next.catchError((Object e) {
      warn$('AtomicJsonStorage flush error for $_primaryPath: $e');
    });
    return next;
  }

  Future<void> _flushBytes(List<int> newBytes) async {
    // Rotate the previous known-good snapshot into `.bak` before replacing `.gs`.
    final prevBytes = _lastCommittedBytes;
    if (prevBytes != null && prevBytes.isNotEmpty) {
      try {
        await _writeFileAtomically(_backupPath, prevBytes);
      } catch (e) {
        warn$('Failed to rotate backup $_backupPath: $e');
      }
    }

    await _writeFileAtomically(_primaryPath, newBytes);
    _lastCommittedBytes = newBytes;
  }

  Future<void> _writeFileAtomically(String targetPath, List<int> bytes) async {
    final dir = Directory(directoryPath);
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }

    final tmpPath = '$targetPath.tmp.$pid.${_tmpSeq++}';
    final tmpFile = File(tmpPath);
    try {
      await tmpFile.writeAsBytes(bytes, flush: true);
      await _renameWithRetry(tmpFile, targetPath);
    } catch (_) {
      try {
        if (await tmpFile.exists()) {
          await tmpFile.delete();
        }
      } catch (_) {}
      rethrow;
    }
  }

  Future<void> _renameWithRetry(File tmpFile, String targetPath) async {
    const delaysMs = <int>[15, 40, 80, 150];
    for (var attempt = 0; ; attempt++) {
      try {
        await tmpFile.rename(targetPath);
        return;
      } on FileSystemException {
        if (attempt >= delaysMs.length) rethrow;
        await Future<void>.delayed(Duration(milliseconds: delaysMs[attempt]));
      }
    }
  }

  Future<_ReadResult> _tryReadJsonMap(String path) async {
    final file = File(path);
    if (!await file.exists()) {
      return const _ReadResult(reason: 'missing');
    }

    const delaysMs = <int>[20, 50, 100, 200];
    List<int>? bytes;
    for (var attempt = 0; ; attempt++) {
      try {
        bytes = await file.readAsBytes();
        break;
      } on PathNotFoundException {
        return const _ReadResult(reason: 'missing');
      } on FileSystemException catch (e) {
        if (attempt >= delaysMs.length) {
          return _ReadResult(reason: 'unreadable ($e)');
        }
        await Future<void>.delayed(Duration(milliseconds: delaysMs[attempt]));
      }
    }

    if (bytes.isEmpty) {
      return const _ReadResult(reason: 'empty');
    }

    try {
      final decoded = jsonDecode(utf8.decode(bytes));
      if (decoded is Map<String, dynamic>) {
        return _ReadResult(
          map: Map<String, dynamic>.of(decoded),
          rawBytes: bytes,
        );
      }
      if (decoded is Map) {
        return _ReadResult(
          map: decoded.map((k, v) => MapEntry(k.toString(), v)),
          rawBytes: bytes,
        );
      }
      return const _ReadResult(reason: 'not a JSON object');
    } catch (e) {
      return _ReadResult(reason: 'corrupt JSON ($e)');
    }
  }
}

class _ReadResult {
  final Map<String, dynamic>? map;
  final List<int>? rawBytes;
  final String reason;

  const _ReadResult({this.map, this.rawBytes, this.reason = 'ok'});
}
