import 'dart:ffi' hide Size;
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:ffi/ffi.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:rune/bindings/bindings.dart'
    show CharacterFrameSignal, CharacterState;
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_bellamy.dart';
import 'package:rune/widgets/assistant/assistant_bounds.dart';
import 'package:rune/widgets/assistant/assistant_figure.dart';
import 'package:rune/widgets/assistant/assistant_hand_engine.dart';
import 'package:rune/widgets/assistant/assistant_hawkin.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';

/// `Rock` in `visualizer/characters/hawkin.toml`.
const int _rock = 19;

/// The music in the order of `VisualizerMusicSignal.music`: lively, at 120
/// beats a minute, [clock] beats in.
Float32List _music(double clock) => Float32List(62)
  ..[1] = 1
  ..[41] = clock
  ..[42] = 4
  ..[43] = 1
  ..[44] = 0.9
  ..[45] = 0.9
  ..[48] = -1
  ..[58] = 120
  ..[61] = 1;

/// A song that nobody has analysed, [seconds] in: there are no beats, only a
/// drum that hits 100 times a minute.
Float32List _drums(double seconds) => Float32List(62)
  ..[0] = seconds
  ..[1] = 1
  ..[20] = math.exp(-(seconds % 0.6) / 0.06)
  ..[42] = 4
  ..[44] = 0.5
  ..[45] = 0.5
  ..[48] = -1
  ..[61] = 1;

/// How many pixels of a picture are solid.
int _solid(Uint8List pixels) {
  var count = 0;
  for (var i = 3; i < pixels.length; i += 4) {
    if (pixels[i] == 255) count++;
  }
  return count;
}

/// The middle of all solid pixels of a picture.
Offset _middle(Uint8List pixels, int width) {
  var (x, y, count) = (0, 0, 0);
  for (var i = 3; i < pixels.length; i += 4) {
    if (pixels[i] != 255) continue;
    x += i ~/ 4 % width;
    y += i ~/ 4 ~/ width;
    count++;
  }
  return Offset(x / count, y / count);
}

/// Draws the hand and puts what is seen of it into a whole picture.
Uint8List _draw(NativeHandEngine hand) {
  const width = 340;
  const height = 360;
  final into = malloc<Uint8>(width * height * 4);
  final whole = Uint8List(width * height * 4);
  final part = hand.draw(width, height, kHawkinHalfHeight, into);
  if (part != null) {
    final row = part.width * 4;
    final pixels = into.asTypedList(row * part.height);
    for (var y = 0; y < part.height; y++) {
      final to = ((part.top + y) * width + part.left) * 4;
      whole.setRange(to, to + row, pixels, y * row);
    }
  }
  malloc.free(into);
  return whole;
}

/// The hand of the app's own native library, as the assistant process uses it.
void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('the native hand dances to music and stops with it', (_) async {
    final hand = NativeHandEngine.open(seed: 1);
    addTearDown(hand.dispose);
    final still = _draw(hand);
    expect(_solid(still), inInclusiveRange(4000, 30000));

    var acting = 0;
    var (left, right) = (340.0, 0.0);
    for (var frame = 0; frame < 60 * 20; frame++) {
      hand.hear(_music(frame / 30));
      final step = hand.advance(1 / 60);
      expect(step.hearing, isTrue);
      if (step.acting) acting++;
      if (frame > 60 * 4 && frame < 60 * 8) {
        final x = _middle(_draw(hand), 340).dx;
        left = math.min(left, x);
        right = math.max(right, x);
      }
    }
    // It waves about its place all the time, and a song does not begin with gestures.
    expect(right - left, greaterThan(40));
    expect((left + right) / 2, closeTo(155, 10));
    expect(acting, 0);

    for (var frame = 0; frame < 60 * 5; frame++) {
      hand.advance(1 / 60);
    }
    expect(hand.advance(1 / 60).acting, isFalse);
  });

  testWidgets('the native hand goes with the drums of a song without beats', (
    _,
  ) async {
    final hand = NativeHandEngine.open(seed: 1);
    addTearDown(hand.dispose);
    // It is on the same side again after two beats.
    const beat = 36;
    const round = beat * 2;
    final places = <double>[];
    final sums = List.filled(round, 0.0);
    for (var frame = 0; frame < 60 * 24; frame++) {
      if (frame % 3 == 0) hand.hear(_drums(frame / 60));
      hand.advance(1 / 60);
      final x = _middle(_draw(hand), 340).dx;
      places.add(x);
      if (frame >= beat * 8) sums[frame % round] += x;
    }
    // It waves from the first bar on.
    for (var from = 60; from + round <= places.length; from += round) {
      final bar = places.sublist(from, from + round);
      expect(
        bar.reduce(math.max) - bar.reduce(math.min),
        greaterThan(30),
        reason: 'in the second after ${from / 60}',
      );
    }
    // It gets to a side on a drum, and the fingers get there a little later.
    for (final farthest in [sums.reduce(math.max), sums.reduce(math.min)]) {
      final at = (sums.indexOf(farthest) + beat ~/ 2) % beat - beat ~/ 2;
      expect(at, inInclusiveRange(-4, 9));
    }
  });

  testWidgets('the hand stands where the sheep stands', (_) async {
    final hand = NativeHandEngine.open(seed: 1);
    addTearDown(hand.dispose);
    for (var frame = 0; frame < 60; frame++) {
      hand.advance(1 / 60);
    }
    final middle = _middle(_draw(hand), 340);

    final blocks = Float32List(kBellamySheepBlockFloats)
      ..[5] = 0xfffaeb.toDouble()
      ..[16] = 1
      ..[18] = 1;
    final box = assistantWindowLayout(
      characterSize: BellamyFigure().boxSize,
    ).characterBox;
    final canvas = bellamyCanvasInBox(box);
    var (sum, count) = (Offset.zero, 0.0);
    for (final run in await bellamySheepInputRects(blocks, canvas, cell: 1)) {
      sum += (run.center + canvas.topLeft) * run.width;
      count += run.width;
    }
    expect((middle - sum / count).distance, lessThan(8));
  });

  testWidgets('every colored glove has a decoration of its own', (_) async {
    final hand = NativeHandEngine.open(seed: 1);
    addTearDown(hand.dispose);
    final pictures = <List<int>>[];
    for (final skin in kHawkinSkins) {
      hand.wear(skin.id);
      for (var frame = 0; frame < 60; frame++) {
        hand.advance(1 / 60);
      }
      final pixels = _draw(hand);
      pictures.add([for (var i = 3; i < pixels.length; i += 4) pixels[i]]);
    }
    // The outline tells the decorations apart, whatever the colors are.
    int difference(List<int> a, List<int> b) {
      var count = 0;
      for (var i = 0; i < a.length; i++) {
        if ((a[i] - b[i]).abs() > 100) count++;
      }
      return count;
    }

    for (var i = 1; i < pictures.length; i++) {
      expect(
        difference(pictures[0], pictures[i]),
        greaterThan(15),
        reason: kHawkinSkins[i].name,
      );
    }
  });

  testWidgets('the view shows the act the runtime asks for', (tester) async {
    final figure = HawkinFigure();
    addTearDown(figure.dispose);
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Center(
          child: SizedBox.fromSize(
            size: figure.boxSize,
            child: AssistantHandView(
              character: Character.withStreams(
                'Hawkin',
                send: (_) async => throw StateError('unused'),
                status: () async => throw StateError('unused'),
                events: const Stream.empty(),
                frames: const Stream<CharacterFrameSignal>.empty(),
              ),
              figure: figure,
            ),
          ),
        ),
      ),
    );
    // The hand starts in an isolate of its own.
    final start = Stopwatch()..start();
    while (figure.image.value == null &&
        start.elapsed < const Duration(seconds: 10)) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(figure.fps, kHawkinRestingFps);
    final canvas = Offset.zero & figure.boxSize;
    CharacterFrameSignal cue(int count, int number) => CharacterFrameSignal(
      character: 'Hawkin',
      x: 0,
      y: 0,
      hx: 0,
      hy: 0,
      flags: 0,
      ears: const [],
      spin: 0,
      left: 0,
      top: 0,
      facing: -1,
      state: CharacterState.idle,
      visible: true,
      idleOn: true,
      blocks: [count.toDouble(), number.toDouble()],
      jumps: const [0, 0],
    );
    final before = await figure.inputRuns(cue(0, 0), canvas);
    expect(before, isNotEmpty);
    figure.follow(cue(1, _rock));
    // The horns stand higher than the fingers of the resting hand. How long a
    // frame takes depends on the machine, so wait for them.
    final limit = Stopwatch()..start();
    var highest = before.first.top;
    var acted = false;
    while (highest >= before.first.top - 12 &&
        limit.elapsed < const Duration(seconds: 10)) {
      await tester.pump(const Duration(milliseconds: 16));
      acted |= figure.fps == kHawkinMovingFps;
      final runs = await figure.inputRuns(cue(1, _rock), canvas);
      if (runs.isNotEmpty) highest = math.min(highest, runs.first.top);
    }
    expect(acted, isTrue);
    expect(highest, lessThan(before.first.top - 12));
    // Only the part with the hand in it goes to the GPU.
    final HandImage(:image, :place) = figure.image.value!;
    expect(image.width, inExclusiveRange(50, 340));
    expect(place.width * 340, closeTo(image.width, 0.01));
    await tester.pumpWidget(const SizedBox());
  });
}
