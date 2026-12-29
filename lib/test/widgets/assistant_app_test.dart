import 'dart:async';

import 'package:flutter/gestures.dart'
    show PointerDeviceKind, kMiddleMouseButton;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_app.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_bubble.dart';
import 'package:rune/widgets/assistant/assistant_cast.dart';
import 'package:rune/widgets/assistant/assistant_figure.dart';
import 'package:rune/widgets/assistant/assistant_playback.dart';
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
  late AssistantPlaybackModel playback;
  late Character character;
  late ValueNotifier<AssistantSkin> skin;

  setUp(() {
    bubble = AssistantBubbleController();
    playback = AssistantPlaybackModel();
    character = _character();
    skin = ValueNotifier(kBellamyClassicSkin);
  });

  tearDown(() {
    bubble.dispose();
    playback.dispose();
    skin.dispose();
  });

  Future<void> pumpApp(
    WidgetTester tester, {
    void Function(Offset delta)? onDrag,
    VoidCallback? onDragStart,
    VoidCallback? onDragEnd,
    bool Function()? announceEnabled,
    void Function(bool value)? onAnnounceChanged,
    void Function(String name)? onSkinChanged,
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
            playback: playback,
            figure: BellamyFigure(),
            locale: const Locale('en'),
            onDrag: onDrag ?? (_) {},
            onDragStart: onDragStart ?? () {},
            onDragEnd: onDragEnd ?? () {},
            announceEnabled: announceEnabled ?? () => false,
            onAnnounceChanged: onAnnounceChanged ?? (_) {},
            skins: kBellamySkins,
            skin: skin,
            onSkinChanged: onSkinChanged ?? (_) {},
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

  testWidgets('the middle button opens the options bubble', (tester) async {
    await pumpApp(tester);
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));
    expect(bubble.content, isA<AssistantOptionsBubble>());
  });

  testWidgets('hovering the label lights the row marker', (tester) async {
    await pumpApp(tester);
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));
    bool lit() => tester.widgetList<DecoratedBox>(find.byType(DecoratedBox)).any(
      (w) {
        final d = w.decoration;
        if (d is! BoxDecoration) return false;
        final g = d.gradient;
        return g is RadialGradient && g.colors.contains(const Color(0xFF0055BB));
      },
    );
    expect(lit(), isFalse);
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await tester.pump();
    await mouse.moveTo(tester.getCenter(find.text('Dance along to the music')));
    await tester.pump();
    expect(lit(), isTrue);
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
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));

    await tester.tap(find.text('Announce track changes'));
    await tester.pump();
    expect(written, isTrue);
    expect(enabled, isTrue);
    expect(bubble.content, isA<AssistantOptionsBubble>());
  });

  testWidgets('tapping a single-select option dismisses the bubble', (
    tester,
  ) async {
    await pumpApp(tester);
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));
    expect(bubble.content, isA<AssistantOptionsBubble>());

    await tester.tap(find.text('Dance along to the music'));
    await tester.pump();
    expect(bubble.isOpen, isFalse);
  });

  testWidgets('tapping a media control button dismisses the bubble', (
    tester,
  ) async {
    var toggledPlay = false;
    await pumpApp(tester);
    bubble.show(
      AssistantMediaBubble(onPlayPause: () => toggledPlay = true),
    );
    await tester.pump();
    expect(bubble.content, isA<AssistantMediaBubble>());

    await tester.tap(find.byIcon(Symbols.play_arrow));
    await tester.pump();
    expect(toggledPlay, isTrue);
    expect(bubble.isOpen, isFalse);
  });

  testWidgets('the options skin choice cycles to the next skin and dismisses', (
    tester,
  ) async {
    String? written;
    await pumpApp(
      tester,
      onSkinChanged: (name) {
        written = name;
        skin.value = kBellamyCharacter.skinNamed(name);
      },
    );
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));

    await tester.tap(find.text('Skin: Classic'));
    await tester.pump();
    expect(written, kBellamySkins[1].name);
    expect(bubble.isOpen, isFalse);

    // Re-opening shows the new skin label.
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));
    expect(find.text('Skin: ${kBellamySkins[1].name}'), findsOneWidget);
  });

  testWidgets('a drag moves the window without flashing the media bubble', (
    tester,
  ) async {
    final deltas = <Offset>[];
    var bubbleEverOpened = false;
    bubble.addListener(() {
      if (bubble.isOpen) bubbleEverOpened = true;
    });
    final calls = <String>[];
    await pumpApp(
      tester,
      onDrag: (delta) {
        calls.add('drag');
        deltas.add(delta);
      },
      onDragStart: () => calls.add('start'),
      onDragEnd: () => calls.add('end'),
    );
    await tester.drag(characterDetector(), const Offset(40, 30));
    await tester.pump(const Duration(milliseconds: 400));
    // W1: exactly one start, before the first delta, and one end.
    expect(calls.where((c) => c == 'start'), hasLength(1));
    expect(calls.where((c) => c == 'end'), hasLength(1));
    expect(calls.first, 'start');
    expect(calls.last, 'end');
    expect(bubbleEverOpened, isFalse);
    expect(bubble.isOpen, isFalse);
    expect(deltas, isNotEmpty);
    final total = deltas.fold<Offset>(Offset.zero, (a, b) => a + b);
    expect(total.dx, greaterThan(0));
    expect(total.dy, greaterThan(0));
  });

  testWidgets('W2 a click opens the bubble without starting a drag', (
    tester,
  ) async {
    var starts = 0;
    await pumpApp(tester, onDragStart: () => starts++);
    await tester.tap(characterDetector());
    await tester.pump(const Duration(milliseconds: 350));
    expect(starts, 0);
    expect(bubble.isOpen, isTrue);
  });

  testWidgets('W3 the middle button opens options without starting a drag', (
    tester,
  ) async {
    var starts = 0;
    await pumpApp(tester, onDragStart: () => starts++);
    await tester.tap(characterDetector(), buttons: kMiddleMouseButton);
    await tester.pump(const Duration(milliseconds: 350));
    expect(starts, 0);
    expect(bubble.content, isA<AssistantOptionsBubble>());
  });
}
