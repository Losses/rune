import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

CharacterFrameSignal _frame({int facing = -1, bool visible = true}) =>
    CharacterFrameSignal(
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
      visible: visible,
      idleOn: true,
      blocks: const [],
      jumps: const [],
    );

Character _character({
  required Stream<CharacterEvent> events,
  required Stream<CharacterFrameSignal> frames,
}) => Character.withStreams(
  'Bellamy',
  send: (command) async =>
      CharacterCommandResponse(character: 'Bellamy', requestId: null),
  status: () async => throw StateError('unused'),
  events: events,
  frames: frames,
);

void main() {
  testWidgets('the character mirrors when it faces right', (tester) async {
    final frames = StreamController<CharacterFrameSignal>();
    addTearDown(frames.close);
    final skin = ValueNotifier(kBellamyClassicSkin);
    addTearDown(skin.dispose);
    final character = _character(
      events: const Stream.empty(),
      frames: frames.stream,
    );
    await tester.pumpWidget(
      MediaQuery(
        data: const MediaQueryData(devicePixelRatio: 1),
        child: SizedBox(
          width: 240,
          height: 220,
          child: AssistantCharacterView(character: character, skin: skin),
        ),
      ),
    );

    double scaleX() =>
        tester.widget<Transform>(find.byType(Transform)).transform.storage[0];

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

  testWidgets('the character fades in on show and out on hide, never scaling', (
    tester,
  ) async {
    final events = StreamController<CharacterEvent>();
    final frames = StreamController<CharacterFrameSignal>();
    addTearDown(events.close);
    addTearDown(frames.close);
    final skin = ValueNotifier(kBellamyClassicSkin);
    addTearDown(skin.dispose);
    final character = _character(events: events.stream, frames: frames.stream);
    await tester.pumpWidget(
      MediaQuery(
        data: const MediaQueryData(devicePixelRatio: 1),
        child: SizedBox(
          width: 240,
          height: 220,
          child: AssistantCharacterView(character: character, skin: skin),
        ),
      ),
    );

    double opacity() => tester
        .widget<FadeTransition>(find.byType(FadeTransition))
        .opacity
        .value;
    // The mirror is the only scale-bearing transform, and it stays at 1.
    double scaleX() =>
        tester.widget<Transform>(find.byType(Transform)).transform.storage[0];

    // The enter envelope plays from the first mount.
    await tester.pump();
    expect(opacity(), lessThan(1.0));
    await tester.pump(kAssistantPresenceDuration);
    expect(opacity(), 1.0);
    expect(scaleX(), 1.0);

    // A hide fades the character out; its size never changes.
    events.add(const CharacterEventHide());
    await tester.pump();
    await tester.pump(kAssistantPresenceDuration);
    expect(opacity(), 0.0);
    expect(scaleX(), 1.0);

    // A show brings it back.
    events.add(const CharacterEventShow());
    await tester.pump();
    await tester.pump(kAssistantPresenceDuration);
    expect(opacity(), 1.0);
  });
}
