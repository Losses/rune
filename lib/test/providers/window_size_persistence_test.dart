import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/providers/responsive_providers.dart';

void main() {
  group('parseSavedWindowSize and isValidSavedWindowSize', () {
    test('accepts valid window sizes at or above the minimum threshold', () {
      expect(parseSavedWindowSize('1280.0,720.0'), const Size(1280, 720));
      expect(parseSavedWindowSize('300,200'), const Size(300, 200));
      expect(isValidSavedWindowSize(const Size(1280, 720)), isTrue);
      expect(isValidSavedWindowSize(kMinSavedWindowSize), isTrue);
    });

    test('rejects collapsed, negative, non-finite, and malformed sizes', () {
      expect(parseSavedWindowSize('0.714286,35.0'), isNull);
      expect(parseSavedWindowSize('0,0'), isNull);
      expect(parseSavedWindowSize('299,200'), isNull);
      expect(parseSavedWindowSize('300,199'), isNull);
      expect(parseSavedWindowSize('-1280,720'), isNull);
      expect(parseSavedWindowSize('NaN,720'), isNull);
      expect(parseSavedWindowSize('Infinity,720'), isNull);
      expect(parseSavedWindowSize('1280'), isNull);
      expect(parseSavedWindowSize('not,a,size'), isNull);
      expect(parseSavedWindowSize(null), isNull);
    });
  });

  testWidgets('ScreenSizeProvider ignores collapsed sizes when persisting', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1.4;
    tester.view.physicalSize = const Size(1, 49); // 0.714286 x 35.0 logical
    addTearDown(tester.view.reset);

    final saved = <String>[];
    final sizes = ScreenSizeProvider.withWriter(
      null,
      (value) async => saved.add(value),
    );
    addTearDown(sizes.dispose);

    await tester.pump(const Duration(seconds: 2));
    expect(saved, isEmpty);

    // Resize to valid logical 1280x720 at 1.4x fractional scaling.
    tester.view.physicalSize = const Size(1280 * 1.4, 720 * 1.4);
    await tester.pump();
    await tester.pump(const Duration(seconds: 2));
    expect(saved, ['1280.0,720.0']);

    // Collapsing back below the minimum threshold must not overwrite saved size.
    tester.view.physicalSize = const Size(140, 140); // 100 x 100 logical
    await tester.pump();
    await tester.pump(const Duration(seconds: 2));
    expect(saved, ['1280.0,720.0']);
  });

  testWidgets(
    'ScreenSizeProvider does not persist before enablePersistence is called',
    (tester) async {
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(800, 600);
      addTearDown(tester.view.reset);

      final saved = <String>[];
      final sizes = ScreenSizeProvider.withWriter(
        null,
        (value) async => saved.add(value),
        persistenceEnabled: false,
      );
      addTearDown(sizes.dispose);

      // Transient pre-restore metrics should not be written.
      await tester.pump(const Duration(seconds: 2));
      expect(saved, isEmpty);

      // Once window restoration finishes, subsequent resizes are persisted.
      sizes.enablePersistence();
      tester.view.physicalSize = const Size(1440, 900);
      await tester.pump();
      await tester.pump(const Duration(seconds: 2));
      expect(saved, ['1440.0,900.0']);
    },
  );
}
