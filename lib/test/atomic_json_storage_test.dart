import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:rune/utils/atomic_json_storage.dart';

void main() {
  late Directory tempDir;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('rune-atomic-storage');
  });

  tearDown(() async {
    if (await tempDir.exists()) {
      await tempDir.delete(recursive: true);
    }
  });

  File primaryFile() => File('${tempDir.path}${Platform.pathSeparator}rune.gs');
  File backupFile() => File('${tempDir.path}${Platform.pathSeparator}rune.bak');

  test(
    'writes atomically, persists across reload, and rotates previous snapshot to .bak',
    () async {
      final store = AtomicJsonStorage('rune', tempDir.path);
      await store.init();

      await store.write('color_mode', 'dark');
      await store.write('theme_color', 0xFF0078D7);

      // Primary has both keys; backup holds the previous valid snapshot.
      final primaryJson =
          jsonDecode(await primaryFile().readAsString())
              as Map<String, dynamic>;
      final backupJson =
          jsonDecode(await backupFile().readAsString()) as Map<String, dynamic>;
      expect(primaryJson, {'color_mode': 'dark', 'theme_color': 0xFF0078D7});
      expect(backupJson, {'color_mode': 'dark'});

      // Reloading in a fresh instance preserves all keys.
      final reloaded = AtomicJsonStorage('rune', tempDir.path);
      await reloaded.init();
      expect(reloaded.read('color_mode'), 'dark');
      expect(reloaded.read('theme_color'), 0xFF0078D7);
    },
  );

  test('recovers from 0-byte primary file using .bak', () async {
    final store = AtomicJsonStorage('rune', tempDir.path);
    await store.init();
    await store.write('color_mode', 'light');
    await store.write('enable_dynamic_colors', true);

    // Simulate a torn / truncated 0-byte primary file.
    await primaryFile().writeAsBytes(const <int>[], flush: true);

    final recovered = AtomicJsonStorage('rune', tempDir.path);
    await recovered.init();
    expect(recovered.read('color_mode'), 'light');
    // Primary should be restored on disk.
    final restored =
        jsonDecode(await primaryFile().readAsString()) as Map<String, dynamic>;
    expect(restored['color_mode'], 'light');
  });

  test('recovers from corrupt JSON primary file using .bak', () async {
    final store = AtomicJsonStorage('rune', tempDir.path);
    await store.init();
    await store.write('color_mode', 'dark');
    await store.write('accent', 'blue');

    await primaryFile().writeAsString('{"color_mode": "da', flush: true);

    final recovered = AtomicJsonStorage('rune', tempDir.path);
    await recovered.init();
    expect(recovered.read('color_mode'), 'dark');
  });

  test('in-memory storage keeps JSON encoding validation', () async {
    final store = AtomicJsonStorage.inMemory('rune');
    await store.init();

    await expectLater(
      store.write('invalid', double.nan),
      throwsA(isA<JsonUnsupportedObjectError>()),
    );
  });

  test('serializes concurrent writes without corrupting .gs or .bak', () async {
    final store = AtomicJsonStorage('rune', tempDir.path);
    await store.init();

    await Future.wait([for (var i = 0; i < 20; i++) store.write('k$i', i)]);

    final reloaded = AtomicJsonStorage('rune', tempDir.path);
    await reloaded.init();
    for (var i = 0; i < 20; i++) {
      expect(reloaded.read('k$i'), i);
    }

    // Both primary and backup must be valid JSON objects.
    expect(
      jsonDecode(await primaryFile().readAsString()),
      isA<Map<String, dynamic>>(),
    );
    expect(
      jsonDecode(await backupFile().readAsString()),
      isA<Map<String, dynamic>>(),
    );
  });

  test('flush waits for queued writes to finish on disk', () async {
    final store = AtomicJsonStorage('rune', tempDir.path);
    await store.init();

    // Fire writes without awaiting them individually, then flush.
    store.write('first', 1);
    store.write('second', 2);
    await store.flush();

    final primaryJson =
        jsonDecode(await primaryFile().readAsString()) as Map<String, dynamic>;
    expect(primaryJson, {'first': 1, 'second': 2});
  });
}
