import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

CharacterFrameSignal _frame({int facing = -1}) => CharacterFrameSignal(
  character: 'Bellamy',
  x: 0,
  y: 0,
  hx: 0,
  hy: 0,
  flags: 0,
  ears: const [0, 0],
  spin: 0,
  left: 0,
  top: 0,
  facing: facing,
  state: CharacterState.idle,
  visible: true,
  idleOn: true,
);

void main() {
  testWidgets('the character mirrors when it faces right', (tester) async {
    final frames = StreamController<CharacterFrameSignal>();
    addTearDown(frames.close);
    final character = Character.withStreams(
      'Bellamy',
      send: (command) async =>
          CharacterCommandResponse(character: 'Bellamy', requestId: null),
      status: () async => throw StateError('unused'),
      events: const Stream.empty(),
      frames: frames.stream,
    );
    await tester.pumpWidget(
      MediaQuery(
        data: const MediaQueryData(devicePixelRatio: 1),
        child: SizedBox(
          width: 240,
          height: 220,
          child: AssistantCharacterView(character: character),
        ),
      ),
    );

    double scaleX() => tester
        .widget<Transform>(find.byType(Transform))
        .transform
        .storage[0];

    // The art faces left: no mirror until a frame says the character faces
    // right, and back again when it turns around.
    expect(scaleX(), 1.0);
    frames.add(_frame(facing: 1));
    await tester.pump();
    expect(scaleX(), -1.0);
    frames.add(_frame(facing: -1));
    await tester.pump();
    expect(scaleX(), 1.0);

    // Only the character's own drawing flips.
    expect(
      find.descendant(
        of: find.byType(Transform),
        matching: find.byType(CustomPaint),
      ),
      findsOneWidget,
    );
  });
}