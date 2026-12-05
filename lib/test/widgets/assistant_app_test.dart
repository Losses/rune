import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_app.dart';
import 'package:rune/widgets/assistant/assistant_bubble.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

Character _character() => Character.withStreams(
  'Bellamy',
  send: (command) async => CharacterCommandResponse(
    character: 'Bellamy',
    requestId: Uint64.fromBigInt(BigInt.from(1)),
  ),
  status: () async => throw StateError('unused'),
  events: const Stream.empty(),
  frames: const Stream.empty(),
);

void main() {
  late AssistantBubbleController bubble;
  late PlaybackStatusProvider status;
  late Character character;

  setUp(() {
    bubble = AssistantBubbleController();
    status = PlaybackStatusProvider(statusStream: const Stream.empty());
    character = _character();
  });

  tearDown(() {
    bubble.dispose();
    status.dispose();
  });

  Future<void> pumpApp(
    WidgetTester tester, {
    void Function(Offset delta)? onDrag,
    bool Function()? announceEnabled,
    void Function(bool value)? onAnnounceChanged,
  }) async {
    await tester.pumpWidget(
      MediaQuery(
        data: const MediaQueryData(devicePixelRatio: 1),
        child: SizedBox(
          width: 400,
          height: 400,
          child: AssistantApp(
            character: character,
            bubble: bubble,
            status: status,
            characterSize: const Size(240, 220),
            locale: const Locale('en'),
            onDrag: onDrag ?? (_) {},
            announceEnabled: announceEnabled ?? () => false,
            onAnnounceChanged: onAnnounceChanged ?? (_) {},
          ),
        ),
      ),
    );
    await tester.pump();
  }

  Finder characterDetector() => find.ancestor(
    of: find.byType(AssistantCharacterView),
    matching: find.byType(GestureDetector),
  );

  testWidgets('a click toggles the media bubble', (tester) async {
    await pumpApp(tester);
    expect(bubble.isOpen, isFalse);

    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 350));
    expect(bubble.content, isA<AssistantMediaBubble>());

    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 350));
    expect(bubble.isOpen, isFalse);
  });

  testWidgets('a double click opens the options bubble', (tester) async {
    await pumpApp(tester);
    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 40));
    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 350));
    expect(bubble.content, isA<AssistantOptionsBubble>());
  });

  testWidgets('the options announce checkbox writes the setting', (
    tester,
  ) async {
    var enabled = false;
    bool? written;
    await pumpApp(
      tester,
      announceEnabled: () => enabled,
      onAnnounceChanged: (value) {
        written = value;
        enabled = value;
      },
    );
    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 40));
    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 350));

    await tester.tap(find.text('Announce track changes'));
    await tester.pump();
    expect(written, isTrue);
    expect(enabled, isTrue);
  });

  testWidgets('a drag moves the window', (tester) async {
    final deltas = <Offset>[];
    await pumpApp(tester, onDrag: deltas.add);
    await tester.drag(characterDetector(), const Offset(40, 30));
    // Let the double-tap recognizer's timeout lapse so no timer outlives the
    // widget tree.
    await tester.pump(const Duration(milliseconds: 400));
    expect(deltas, isNotEmpty);
    final total = deltas.fold<Offset>(Offset.zero, (a, b) => a + b);
    expect(total.dx, greaterThan(0));
    expect(total.dy, greaterThan(0));
  });
}