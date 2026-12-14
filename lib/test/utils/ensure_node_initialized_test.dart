import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import '../../utils/api/ensure_node_initialized.dart';

void main() {
  tearDown(resetNodeInitializationForTest);

  test('retries after failure and caches success once initialized', () async {
    var attempts = 0;
    configureNodeInitializerForTest(() async {
      attempts++;
      if (attempts == 1) {
        throw TimeoutException('timed out');
      }
    });

    expect(isNodeInitialized, isFalse);
    expect(await ensureNodeInitialized(), isFalse);
    expect(isNodeInitialized, isFalse);
    expect(attempts, 1);

    expect(await ensureNodeInitialized(), isTrue);
    expect(isNodeInitialized, isTrue);
    expect(attempts, 2);

    // Subsequent calls return immediately without re-running initialization.
    expect(await ensureNodeInitialized(), isTrue);
    expect(attempts, 2);
  });

  test('coalesces concurrent calls into a single initialization', () async {
    var attempts = 0;
    final gate = Completer<void>();
    configureNodeInitializerForTest(() {
      attempts++;
      return gate.future;
    });

    final first = ensureNodeInitialized();
    final second = ensureNodeInitialized();
    expect(attempts, 1);

    gate.complete();
    expect(await first, isTrue);
    expect(await second, isTrue);
    expect(attempts, 1);
  });
}
