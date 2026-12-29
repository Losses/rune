import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_app.dart';
import 'package:rune/widgets/assistant/assistant_bounds.dart';
import 'package:rune/widgets/assistant/assistant_cast.dart';
import 'package:rune/widgets/assistant/assistant_display.dart';
import 'package:rune/widgets/assistant/assistant_hand_engine.dart';
import 'package:rune/widgets/assistant/assistant_hand_worker.dart';
import 'package:rune/widgets/assistant/assistant_ipc.dart';
import 'package:rune/widgets/assistant/assistant_hawkin.dart';
import 'package:rune/widgets/assistant/assistant_process.dart';
import 'package:rune/widgets/assistant/assistant_window_channel.dart';

/// A hand that writes down what it is told and shows a solid square.
class _FakeHand implements HandDancer {
  final List<Float32List> heard = [];
  final List<double> ages = [];
  final List<int> played = [];
  final List<int> worn = [];
  final List<(double, double)> leeways = [];
  double seconds = 0;
  double travel = 0;
  bool acting = false;
  bool hearing = false;

  /// Whether it is slow: a picture then only comes when [pending] is called.
  bool late = false;
  final List<void Function()> pending = [];
  int draws = 0;
  final List<HandPatch> reused = [];
  bool disposed = false;

  @override
  void hear(Float32List signal, {double age = 0}) {
    heard.add(signal);
    ages.add(age);
  }

  @override
  void wear(int skin) => worn.add(skin);

  @override
  void play(int number) => played.add(number);

  @override
  Future<HandPicture> show(HandMoment moment) {
    seconds += moment.seconds;
    leeways.add((moment.left, moment.right));
    draws++;
    final HandMoment(:width, :height) = moment;
    final pixels = Uint8List(width * height * 4);
    for (var y = 0; y < height ~/ 2; y++) {
      pixels.fillRange(y * width * 4, (y * width + width ~/ 2) * 4, 255);
    }
    final picture = HandPicture(
      step: HandStep(travel: travel, acting: acting, hearing: hearing),
      patch: late
          ? null
          : HandPatch(
              left: 0,
              top: 0,
              width: width,
              height: height,
              pixels: pixels,
            ),
    );
    if (!late) return SynchronousFuture(picture);
    final asked = Completer<HandPicture>();
    pending.add(() => asked.complete(picture));
    return asked.future;
  }

  @override
  void reuse(HandPatch patch) => reused.add(patch);

  @override
  void dispose() => disposed = true;
}

class _FakePlatform implements AssistantWindowPlatform {
  final List<Rect> rects = [];
  final List<List<Rect>> inputs = [];

  @override
  AssistantDesktopSpace get desktopSpace => AssistantDesktopSpace.logical;

  @override
  bool get nativeDrag => false;

  @override
  Future<List<double>> displayInfo() async => [
    0, 0, 1920, 1080, 0, 0, 1920, 1040, 1, 1, //
  ];

  @override
  Future<void> setRect(Rect rect) async => rects.add(rect);

  @override
  Future<void> setInput(List<Rect> rects) async => inputs.add(rects);

  @override
  Future<bool> startDrag(int dragId) async => false;

  @override
  Future<Rect?> cancelDrag() async => null;

  @override
  Stream<AssistantDragEnd> get dragEnded => const Stream.empty();

  @override
  Future<void> showWindow() async {}

  @override
  Future<void> detach() async {}

  @override
  Stream<String> get events => const Stream.empty();
}

void main() {
  test('every stored name leads to a character that exists', () {
    expect(assistantCharacterNamed('Hawkin'), kHawkinCharacter);
    expect(assistantCharacterNamed('Gone'), kBellamyCharacter);
    expect(assistantCharacterNamed(null), kBellamyCharacter);
    expect(kBellamyCharacter.name, kAssistantDefaultSkin);
  });

  test('every animation the window asks for is in the catalog', () {
    final catalog = File(
      'visualizer/characters/hawkin.toml',
    ).readAsStringSync();
    final figure = HawkinFigure(createEngine: _FakeHand.new);
    for (final name in [...figure.dances, figure.thanks, 'Sleep']) {
      expect(catalog, contains('name = "$name"\n'));
    }
    figure.dispose();
  });

  test('the gloves are those of the native hand, in its order', () {
    final source = File('hand-puppet/src/skin.rs').readAsStringSync();
    final list = source.substring(source.indexOf('pub const SKINS'));
    final names = [
      'Classic',
      for (final match in RegExp(
        r'^        name: "(\w+)"',
        multiLine: true,
      ).allMatches(list))
        match.group(1),
    ];
    expect(kHawkinSkins.map((skin) => skin.name), names);
    expect(
      kHawkinSkins.map((skin) => skin.id),
      List.generate(names.length, (i) => i),
    );
  });

  test('the hand is drawn at the full rate while music plays', () {
    final hand = _FakeHand();
    final figure = HawkinFigure(createEngine: () => hand);
    addTearDown(figure.dispose);
    figure.step(1 / 60, 1);
    expect(figure.fps, kHawkinRestingFps);
    hand.hearing = true;
    figure.step(1 / 60, 1);
    expect(figure.fps, kHawkinMovingFps);
    hand.hearing = false;
    hand.acting = true;
    figure.step(1 / 60, 1);
    expect(figure.fps, kHawkinMovingFps);
  });

  test('no time is lost while pictures are underway', () async {
    final hand = _FakeHand()..late = true;
    final figure = HawkinFigure(createEngine: () => hand);
    addTearDown(figure.dispose);
    for (var i = 0; i < 5; i++) {
      figure.step(0.5, 1);
    }
    expect((hand.draws, hand.seconds), (2, 1.0));
    hand.pending.removeAt(0)();
    await Future<void>.delayed(Duration.zero);
    figure.step(0.5, 1);
    expect((hand.draws, hand.seconds), (3, 3.0));
  });

  test('every picture stays for the same number of refreshes', () {
    expect(
      [
        for (final screen in [
          50.0,
          60.0,
          59.94,
          75.0,
          120.0,
          144.0,
          165.0,
          240.0,
        ])
          evenFps(60, screen),
      ],
      [50, 60, 60, 75, 60, 72, 55, 60],
    );
    expect(evenFps(30, 144), 29);
  });

  test('input runs follow the solid part of the picture', () {
    final pixels = Uint8List(8 * 4 * 4);
    for (final x in [2, 3, 4]) {
      pixels[(1 * 8 + x) * 4 + 3] = 255;
    }
    pixels[(2 * 8 + 6) * 4 + 3] = 90;
    HandPatch at(int left, int top) =>
        HandPatch(left: left, top: top, width: 8, height: 4, pixels: pixels);
    expect(handInputRuns(at(0, 0), 8, 4, const Size(32, 16)), [
      const Rect.fromLTWH(8, 4, 12, 4),
    ]);
    // The patch is only a part of the picture.
    expect(handInputRuns(at(5, 3), 16, 8, const Size(64, 32)), [
      const Rect.fromLTWH(28, 16, 12, 4),
    ]);
  });

  test('a bubble too tall for the room above the hand stays in the window', () {
    final figure = HawkinFigure(createEngine: _FakeHand.new);
    final layout = assistantWindowLayout(
      characterSize: figure.boxSize,
      bubbleSize: const Size(240, 202),
      headInBox: figure.headInBox,
    );
    expect(layout.size, kAssistantOverlaySize);
    expect(layout.bubbleBox!.top, 0);
    expect(layout.bubbleBox!.left <= layout.tailTipX, isTrue);
    expect(layout.bubbleBox!.right >= layout.tailTipX, isTrue);
    figure.dispose();
  });

  group('in its window', () {
    late _FakePlatform platform;
    late _FakeHand hand;
    late List<String> lines;
    late AssistantWindowProcess process;

    void feed(AssistantHostMessage message) =>
        process.handleLine(encodeAssistantIpcLine(message.toJson()));

    AssistantFrameMessage cue(int count, int number) => AssistantFrameMessage(
      visible: true,
      facing: -1,
      left: 0,
      top: 0,
      blocks: Float32List.fromList([count.toDouble(), number.toDouble()]),
      jumps: Float32List(2),
    );

    Future<void> boot(WidgetTester tester) async {
      platform = _FakePlatform();
      hand = _FakeHand();
      lines = [];
      Widget? mounted;
      process = AssistantWindowProcess(
        platform: platform,
        sendLine: lines.add,
        exitProcess: (_) {},
        delay: (_) async {},
        runWidget: (widget) => mounted = widget,
        createHand: () => hand,
      );
      feed(
        AssistantInitMessage(
          characterName: 'Hawkin',
          skin: 'Mint',
          announceEnabled: false,
          locale: AssistantIpcLocale.fromLocale(const Locale('en')),
          theme: const AssistantIpcTheme(
            brightness: Brightness.light,
            accentColor: 0xFF3366CC,
          ),
          playback: const AssistantPlaybackSnapshot(
            trackKey: 'a',
            isLiked: false,
          ),
        ),
      );
      await tester.pump();
      expect(mounted, isA<AssistantApp>());
      await tester.pumpWidget(
        MediaQuery(
          data: const MediaQueryData(devicePixelRatio: 1),
          child: SizedBox(width: 340, height: 360, child: mounted),
        ),
      );
      feed(cue(0, -2));
      await tester.pump();
    }

    Future<void> run(WidgetTester tester, int frames) async {
      for (var i = 0; i < frames; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    testWidgets('opens in the same place as the sheep and keeps time', (
      tester,
    ) async {
      await boot(tester);
      expect(platform.rects.last, const Rect.fromLTWH(1556, 656, 340, 360));
      await run(tester, 60);
      expect(hand.seconds, closeTo(0.96, 0.06));
      expect(hand.draws, greaterThan(0));
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('does each act the runtime asks for once', (tester) async {
      await boot(tester);
      feed(cue(1, 19));
      feed(cue(1, 19));
      feed(cue(2, 19));
      await tester.pump();
      expect(hand.played, [19, 19]);
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('wears its stored glove and every one that is chosen', (
      tester,
    ) async {
      await boot(tester);
      expect(hand.worn, [4]);
      feed(const AssistantSettingsMessage(skin: 'Midnight'));
      expect(hand.worn, [4, 7]);
      final app = tester.widget<AssistantApp>(find.byType(AssistantApp));
      expect(app.skins, kHawkinSkins);
      app.onSkinChanged('Sky');
      expect(hand.worn, [4, 7, 5]);
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('hears the music the main process forwards', (tester) async {
      await boot(tester);
      final now = DateTime.now().microsecondsSinceEpoch;
      feed(
        AssistantMusicMessage(
          signal: Float32List.fromList([1, 2.5]),
          heardAt: now - 100000,
        ),
      );
      expect(hand.heard.single, [1, 2.5]);
      // The age has the time in it that the picture takes to the screen.
      expect(hand.ages.single, inExclusiveRange(0.1, 0.6));
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('takes the window along when it walks, inside the screen', (
      tester,
    ) async {
      await boot(tester);
      await run(tester, 6);
      final (left, right) = hand.leeways.last;
      expect(left / kHawkinMetresPerPixel, closeTo(1556, 0.01));
      expect(right / kHawkinMetresPerPixel, closeTo(24, 0.01));

      hand.travel = -100 * kHawkinMetresPerPixel;
      await run(tester, 6);
      expect(platform.rects.last.left, closeTo(1456, 0.01));
      expect(platform.rects.last.top, 656);

      hand.travel = 900 * kHawkinMetresPerPixel;
      await run(tester, 6);
      expect(platform.rects.last.left, 1580);
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('answers a new like with a heart and nothing else', (
      tester,
    ) async {
      await boot(tester);
      List<String> plays() => [
        for (final line in lines)
          if (AssistantChildMessage.fromJson(decodeAssistantIpcLine(line)!)
              case final AssistantPlayAnimationMessage message)
            message.animation,
      ];
      void playback(String track, bool liked) => feed(
        AssistantPlaybackMessage(
          playback: AssistantPlaybackSnapshot(trackKey: track, isLiked: liked),
        ),
      );
      playback('b', true);
      playback('b', false);
      expect(plays(), isEmpty);
      playback('b', true);
      playback('b', true);
      expect(plays(), ['SmallHeart']);
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('a hand that cannot be made leaves the window working', (
      tester,
    ) async {
      final figure = HawkinFigure(
        createEngine: () => throw ArgumentError('no library'),
      );
      figure.hear(Float32List(3));
      figure.step(0.1, 1);
      expect(figure.image.value, isNull);
      figure.dispose();
    });
  });

  testWidgets('shows the picture the hand draws', (tester) async {
    final hand = _FakeHand();
    final figure = HawkinFigure(createEngine: () => hand);
    final events = StreamController<CharacterEvent>.broadcast();
    final character = Character.withStreams(
      'Hawkin',
      send: (_) async => throw StateError('unused'),
      status: () async => throw StateError('unused'),
      events: events.stream,
      frames: const Stream.empty(),
    );
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: MediaQuery(
          data: const MediaQueryData(devicePixelRatio: 2),
          child: AssistantHandView(character: character, figure: figure),
        ),
      ),
    );
    await tester.runAsync(() async {
      for (var i = 0; i < 20 && figure.image.value == null; i++) {
        await tester.pump(const Duration(milliseconds: 40));
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
    });
    final HandImage(:image, :place) = figure.image.value!;
    expect((image.width, image.height), (680, 720));
    expect(place, const Rect.fromLTWH(0, 0, 1, 1));
    // The memory of a picture is used again, except that of the last one.
    expect(hand.reused.toSet().length, hand.draws - 1);

    // Hidden, it no longer moves.
    events.add(const CharacterEventHide());
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 20));
    }
    final before = hand.draws + hand.seconds;
    await tester.pump(const Duration(seconds: 1));
    expect(hand.draws + hand.seconds, before);
    await tester.pumpWidget(const SizedBox());
    figure.dispose();
    expect(hand.disposed, isTrue);
    await events.close();
  });
}
