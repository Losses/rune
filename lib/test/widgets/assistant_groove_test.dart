import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_groove.dart';

VisualizerFrameSignal _frame({
  double energy = 0,
  double bass = 0,
  double beat = 0,
  double onset = 0,
  bool isCoverWall = false,
}) => VisualizerFrameSignal(
  sceneName: 'Bellamy',
  time: 0,
  dt: 0,
  songTime: 0,
  seed: 0,
  songSeed: 0,
  frameIndex: 0,
  firstFrame: false,
  coversCount: 0,
  quality: 1,
  accentR: 0,
  accentG: 0,
  accentB: 0,
  hasAccent: false,
  energy: energy,
  bass: bass,
  mid: 0,
  treble: 0,
  beat: beat,
  phase: 0,
  bpm: 0,
  onset: onset,
  isCoverWall: isCoverWall,
  wantsCovers: false,
  musicFloats: const [],
  inputs: const [],
  params: const [],
  shot: const [],
  look: const [],
  post: const [],
  spectrum: const [],
  waveform: const [],
  state: const [],
  transitionKind: 0,
  transitionProgress: 0,
  transitionSeed: 0,
  transitionColor: const [],
  transitionCutin: const [],
  transitionExtra: const [],
);

VisualizerStatusResponse _status({required bool running}) =>
    VisualizerStatusResponse(
      runtime: running
          ? const VisualizerRuntimeStatusRunning(
              adapter: 'test',
              transport: VisualizerTransport.flutterShader,
            )
          : const VisualizerRuntimeStatusStopped(
              adapter: 'test',
              transport: VisualizerTransport.flutterShader,
            ),
      targetFps: 0,
      measuredFps: 0,
      presetName: '',
      presetPath: '',
      presetCount: 0,
      inputs: VisualizerInputs.none,
    );

void main() {
  group('groove picker', () {
    test('a move starts only on a hit', () {
      final picker = GroovePicker();
      expect(picker.pick(energy: 0.9, bass: 0.9, hit: false), isNull);
      expect(picker.pick(energy: 0.9, bass: 0.9, hit: true), 'Bounce');
    });

    test('a busy spectrum bounces with rare flourishes', () {
      final picker = GroovePicker();
      final moves = [
        for (var i = 0; i < 64; i++)
          picker.pick(energy: 0.9, bass: 0, hit: true),
      ];
      expect(moves[0], 'Bounce');
      expect(moves[1], 'Wink');
      expect(moves[2], 'EarTwist');
      expect(moves[3], 'BigHop');
      expect(moves[4], 'Bounce');
      expect(moves[63], 'HeadCircle');
    });

    test('a groove nods first and then sways in cycles', () {
      final picker = GroovePicker();
      final moves = [
        for (var i = 0; i < 24; i++)
          picker.pick(energy: 0.5, bass: 0, hit: true),
      ];
      expect(moves.sublist(0, 8), List.filled(8, 'Nod'));
      expect(moves.sublist(8, 16), [
        'SwayLeft', 'Nod', 'SwayRight', 'Nod', //
        'SwayLeft', 'Nod', 'SwayRight', 'Nod',
      ]);
      expect(moves.sublist(16, 22), [
        'SwayLeft', 'SwayRight', 'SwayRight', //
        'SwayLeft', 'SwayRight', 'SwayRight',
      ]);
    });

    test('a quiet passage steps from side to side on the kick', () {
      final picker = GroovePicker();
      expect(picker.pick(energy: 0.1, bass: 0.8, hit: true), 'SideStepRight');
      expect(picker.pick(energy: 0.1, bass: 0.8, hit: true), 'SideStepLeft');
      expect(picker.pick(energy: 0.1, bass: 0.8, hit: true), 'SideStepRight');
    });

    test('a quiet passage without a kick leaves the idle life alone', () {
      final picker = GroovePicker();
      expect(picker.pick(energy: 0.1, bass: 0.2, hit: true), isNull);
    });

    test('the energy spans its usual range before the thresholds', () {
      // The span's top is busy and its bottom quiet, as the scene's bind spreads
      // intensity over [0.2, 0.85].
      expect(GroovePicker().pick(energy: 0.85, bass: 0, hit: true), 'Bounce');
      expect(GroovePicker().pick(energy: 0.2, bass: 0, hit: true), isNull);
      // Just below the groove threshold (0.3 of the span) the passage is quiet.
      expect(GroovePicker().pick(energy: 0.39, bass: 0, hit: true), isNull);
    });
  });

  group('assistant groove dance queue', () {
    late StreamController<VisualizerFrameSignal> frames;
    late StreamController<CharacterEvent> events;
    late List<CharacterCommand> sent;
    late Character character;
    late AssistantGroove groove;
    var nextId = 1;

    setUp(() {
      // Synchronous delivery so the fakeAsync zone drains every frame and event
      // during `add`, instead of scheduling cross-zone microtasks that
      // `flushMicrotasks` would miss.
      frames = StreamController.broadcast(sync: true);
      events = StreamController.broadcast(sync: true);
      sent = [];
      nextId = 1;
      character = Character.withStreams(
        'Bellamy',
        send: (command) async {
          sent.add(command);
          return CharacterCommandResponse(
            character: 'Bellamy',
            requestId: Uint64.fromBigInt(BigInt.from(nextId++)),
          );
        },
        status: () async => throw StateError('unused'),
        events: events.stream,
        frames: const Stream.empty(),
      );
    });

    tearDown(() {
      groove.dispose();
      frames.close();
      events.close();
    });

    // Build the groove inside the fakeAsync zone so its stream subscriptions and
    // status timer are owned by that zone; `flushMicrotasks` then drains every
    // frame, event and queued-move continuation deterministically.
    AssistantGroove buildGroove() => AssistantGroove(
      character: character,
      frames: frames.stream,
      events: events.stream,
      readStatus: () async => _status(running: true),
      startEngine: (_) {},
      stopEngine: () {},
      activeSurfaces: () => 0,
    );

    List<String> plays() => [
      for (final command in sent)
        if (command is CharacterCommandPlay) command.animation,
    ];

    test('a hit queues one move and the next waits for its completion', () {
      fakeAsync((async) {
        groove = buildGroove();
        frames.add(_frame(energy: 0.9, beat: 1));
        async.flushMicrotasks();
        expect(plays(), ['Bounce']);

        frames.add(_frame(energy: 0.9, beat: 1));
        async.flushMicrotasks();
        expect(plays(), ['Bounce']);

        events.add(
          CharacterEventRequestComplete(
            id: Uint64.fromBigInt(BigInt.from(1)),
            outcome: CharacterOutcome.completed,
          ),
        );
        async.flushMicrotasks();
        frames.add(_frame(energy: 0.9, onset: 1));
        async.flushMicrotasks();
        expect(plays(), ['Bounce', 'Wink']);
      });
    });

    test('the cover wall carries no music to dance to', () {
      fakeAsync((async) {
        groove = buildGroove();
        frames.add(_frame(energy: 0.9, beat: 1, isCoverWall: true));
        async.flushMicrotasks();
        expect(plays(), isEmpty);
      });
    });

    test('a move that never completes lets go after four seconds of frames', () {
      fakeAsync((async) {
        groove = buildGroove();
        frames.add(_frame(energy: 0.9, beat: 1));
        async.flushMicrotasks();
        expect(plays(), ['Bounce']);
        for (var i = 0; i < 241; i++) {
          frames.add(_frame(energy: 0.9));
        }
        async.flushMicrotasks();
        frames.add(_frame(energy: 0.9, beat: 1));
        async.flushMicrotasks();
        expect(plays(), ['Bounce', 'Wink']);
      });
    });
  });

  group('assistant groove engine ownership', () {
    test('starts the engine at the character clock when none runs', () {
      fakeAsync((async) {
        final starts = <int>[];
        final stops = <int>[];
        final groove = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => 0,
        );
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, [20]);
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, [20]);
        groove.dispose();
        expect(stops, [1]);
        groove.dispose();
        expect(stops, [1]);
      });
    });

    test('a mounted surface owns the engine instead', () {
      fakeAsync((async) {
        final starts = <int>[];
        final stops = <int>[];
        var surfaces = 1;
        final groove = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => surfaces,
        );
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, isEmpty);
        groove.dispose();
        expect(stops, isEmpty);

        // The surface leaves while the groove owns the engine: the dispose
        // must not stop the engine the surface still draws with.
        surfaces = 0;
        final owner = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => surfaces,
        );
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, [20]);
        surfaces = 1;
        async.elapse(const Duration(milliseconds: 600));
        owner.dispose();
        expect(stops, isEmpty);
      });
    });

    test('a running engine is left alone', () {
      fakeAsync((async) {
        final starts = <int>[];
        final groove = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: const Stream.empty(),
          readStatus: () async => _status(running: true),
          startEngine: starts.add,
          stopEngine: () {},
          activeSurfaces: () => 0,
        );
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, isEmpty);
        groove.dispose();
      });
    });
  });
}