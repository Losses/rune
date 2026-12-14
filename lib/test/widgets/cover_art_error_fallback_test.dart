import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:rune/widgets/tile/cover_art.dart';
import 'package:rune/widgets/tile/fancy_cover.dart';

void main() {
  group('CoverArt decode error fallback', () {
    testWidgets(
      'falls back to EmptyCoverArt when local cover file fails to decode',
      (tester) async {
        final dir = await tester.runAsync(
          () => Directory.systemTemp.createTemp('rune-cover-error-test-'),
        );
        addTearDown(() async {
          await tester.runAsync(() => dir!.delete(recursive: true));
        });

        final corruptFile = File('${dir!.path}/truncated.jpg');
        await tester.runAsync(
          () => corruptFile.writeAsBytes(const <int>[0xFF, 0xD8, 0xFF, 0xE0]),
        );

        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: CoverArt(path: corruptFile.path, size: 64, hash: 2),
            ),
          ),
        );

        for (var i = 0; i < 10; i++) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 50)),
          );
          await tester.pump();
          if (find.byType(EmptyCoverArt).evaluate().isNotEmpty) {
            break;
          }
        }

        expect(tester.takeException(), isNull);
        expect(find.byType(EmptyCoverArt), findsOneWidget);
      },
    );

    testWidgets(
      'falls back to FancyCover when local cover file is missing and hint is set',
      (tester) async {
        final dir = await tester.runAsync(
          () => Directory.systemTemp.createTemp('rune-cover-missing-test-'),
        );
        addTearDown(() async {
          await tester.runAsync(() => dir!.delete(recursive: true));
        });

        final missingPath = '${dir!.path}/does-not-exist.jpg';

        await tester.pumpWidget(
          FluentApp(
            home: Center(
              child: CoverArt(
                path: missingPath,
                size: 64,
                hint: ('Title', 'Artist', 'Album'),
              ),
            ),
          ),
        );

        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 50)),
        );
        await tester.pump();

        expect(tester.takeException(), isNull);
        expect(find.byType(FancyCover), findsOneWidget);
      },
    );
  });
}
