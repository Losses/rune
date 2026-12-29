import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/widgets/assistant/assistant_groove.dart';
import 'package:rune/widgets/playback_controller/fft_visualize.dart';
import 'package:rune/widgets/visualizer/visualizer_surface.dart';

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
  surfaceWidth: 0,
  surfaceHeight: 0,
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
      onVisibilityChanged: (_) {},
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

    test('a character that hears the music itself gets it and no moves', () {
      fakeAsync((async) {
        final heard = <List<double>>[];
        groove = AssistantGroove(
          character: character,
          frames: frames.stream,
          music: Stream.fromIterable(const [
            VisualizerMusicSignal(music: [1, 2]),
            VisualizerMusicSignal(music: [3, 4]),
          ]),
          events: events.stream,
          readStatus: () async => _status(running: true),
          startEngine: (_) {},
          stopEngine: () {},
          activeSurfaces: () => 0,
          onVisibilityChanged: (_) {},
          onMusic: heard.add,
        );
        frames.add(_frame(energy: 0.9, beat: 1));
        async.flushMicrotasks();
        expect(heard, [
          [1, 2],
          [3, 4],
        ]);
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
          characterFrames: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => 0,
          onVisibilityChanged: (_) {},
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

    test(
      'starts the engine again when a surface stopped it between two polls',
      () {
        fakeAsync((async) {
          final starts = <int>[];
          var running = false;
          final groove = AssistantGroove(
            character: Character('Hawkin'),
            frames: const Stream.empty(),
            events: const Stream.empty(),
            characterFrames: const Stream.empty(),
            readStatus: () async => _status(running: running),
            startEngine: (fps) {
              starts.add(fps);
              running = true;
            },
            stopEngine: () {},
            activeSurfaces: () => 0,
            onVisibilityChanged: (_) {},
          );
          async.elapse(const Duration(seconds: 5));
          expect(starts, [20]);
          running = false;
          async.elapse(const Duration(seconds: 3));
          expect(starts, [20, 20]);
          groove.dispose();
        });
      },
    );

    test('a mounted surface owns the engine instead', () {
      fakeAsync((async) {
        final starts = <int>[];
        final stops = <int>[];
        var surfaces = 1;
        final groove = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: const Stream.empty(),
          characterFrames: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => surfaces,
          onVisibilityChanged: (_) {},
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
          characterFrames: const Stream.empty(),
          readStatus: () async => _status(running: false),
          startEngine: starts.add,
          stopEngine: () => stops.add(1),
          activeSurfaces: () => surfaces,
          onVisibilityChanged: (_) {},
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
          characterFrames: const Stream.empty(),
          readStatus: () async => _status(running: true),
          startEngine: starts.add,
          stopEngine: () {},
          activeSurfaces: () => 0,
          onVisibilityChanged: (_) {},
        );
        async.elapse(const Duration(milliseconds: 600));
        expect(starts, isEmpty);
        groove.dispose();
      });
    });

    test('reports assistant visibility across show, hide, frames and dispose', () {
      fakeAsync((async) {
        final events = StreamController<CharacterEvent>.broadcast(sync: true);
        final characterFrames =
            StreamController<CharacterFrameSignal>.broadcast(sync: true);
        final reported = <bool>[];
        final groove = AssistantGroove(
          character: Character('Bellamy'),
          frames: const Stream.empty(),
          events: events.stream,
          characterFrames: characterFrames.stream,
          readStatus: () async => _status(running: true),
          startEngine: (_) {},
          stopEngine: () {},
          activeSurfaces: () => 0,
          onVisibilityChanged: reported.add,
        );
        expect(reported, [true]);

        events.add(const CharacterEventHide());
        expect(reported, [true, false]);

        events.add(const CharacterEventShow());
        expect(reported, [true, false, true]);

        characterFrames.add(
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
            facing: -1,
            state: CharacterState.idle,
            visible: false,
            idleOn: true,
            blocks: const [],
            jumps: const [],
          ),
        );
        expect(reported, [true, false, true, false]);

        characterFrames.add(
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
            facing: -1,
            state: CharacterState.idle,
            visible: true,
            idleOn: true,
            blocks: const [],
            jumps: const [],
          ),
        );
        expect(reported, [true, false, true, false, true]);

        groove.dispose();
        expect(reported, [true, false, true, false, true, false]);

        events.close();
        characterFrames.close();
      });
    });
  });

  group('FFT and visualizer visibility combinations', () {
    test('FFTVisualizerRegistry combines main window and assistant visibility', () {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final token = Object();

      // Main visualizer mounted while window visible -> enabled.
      registry.register(token);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true]);

      // Main window hides without assistant -> disabled.
      registry.setWindowVisibility(false);
      expect(registry.shouldCalculateFFT, isFalse);
      expect(sent, [true, false]);

      // Assistant opens while main window is hidden -> enabled.
      registry.setAssistantVisibility(true);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true, false, true]);

      // Main visualizer unmounts while assistant is still visible -> stays enabled.
      registry.unregister(token);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true, false, true]);

      // Main window becomes visible -> still enabled, no duplicate signal.
      registry.setWindowVisibility(true);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true, false, true]);

      // Assistant hides with no main visualizer -> disabled.
      registry.setAssistantVisibility(false);
      expect(registry.shouldCalculateFFT, isFalse);
      expect(sent, [true, false, true, false]);

      // Re-register main visualizer while window visible -> enabled.
      registry.register(token);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true, false, true, false, true]);

      // Assistant opens then closes while main window & visualizer stay visible -> stays enabled.
      registry.setAssistantVisibility(true);
      registry.setAssistantVisibility(false);
      expect(registry.shouldCalculateFFT, isTrue);
      expect(sent, [true, false, true, false, true]);
    });

    test('VisualizerVisibilityCoordinator keeps engine visible for assistant', () {
      final sent = <bool>[];
      final coordinator = VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (visible, _) => sent.add(visible),
      );

      // Surface mounts while main window visible -> visible.
      coordinator.registerSurface(windowVisible: true);
      expect(coordinator.isEngineVisible, isTrue);
      expect(sent, [true]);

      // Main window hides without assistant -> hidden.
      coordinator.setMainWindowVisibility(false);
      expect(coordinator.isEngineVisible, isFalse);
      expect(sent, [true, false]);

      // Assistant becomes visible while main window is hidden -> visible.
      coordinator.setAssistantVisibility(true);
      expect(coordinator.isEngineVisible, isTrue);
      expect(sent, [true, false, true]);

      // Surface unmounts while assistant is visible -> stays visible.
      coordinator.unregisterSurface();
      expect(coordinator.isEngineVisible, isTrue);
      expect(sent, [true, false, true]);

      // Assistant hides with no surface -> hidden.
      coordinator.setAssistantVisibility(false);
      expect(coordinator.isEngineVisible, isFalse);
      expect(sent, [true, false, true, false]);

      // Assistant opens alone (no surface) -> visible.
      coordinator.setAssistantVisibility(true);
      expect(coordinator.isEngineVisible, isTrue);
      expect(sent, [true, false, true, false, true]);
    });

    test(
      'an assistant that hears the music asks for it and for no picture',
      () {
        final sent = <(bool, bool)>[];
        final coordinator = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (visible, followed) =>
              sent.add((visible, followed)),
        );
        coordinator.registerSurface(windowVisible: true);
        coordinator.setAssistantVisibility(true);
        expect(sent, [(true, false)]);

        // The other character takes its place.
        coordinator.setAssistantVisibility(true, hears: true);
        coordinator.setAssistantVisibility(true, hears: true);
        expect(sent, [(true, false), (true, true)]);

        // Nobody sees the picture any more, but the music goes on.
        coordinator.unregisterSurface();
        expect(sent.last, (false, true));

        coordinator.setAssistantVisibility(false, hears: true);
        expect(sent, [
          (true, false),
          (true, true),
          (false, true),
          (false, false),
        ]);
      },
    );
  });
}