import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/windows_shader_warmup_process.dart';

class _FakeProcess implements Process {
  final StreamController<List<int>> stdoutController =
      StreamController<List<int>>();
  final StreamController<List<int>> stderrController =
      StreamController<List<int>>();
  final Completer<int> exitCompleter = Completer<int>();
  bool killed = false;

  void emitStdoutLine(String line) {
    stdoutController.add(utf8.encode('$line\n'));
  }

  void finish([int code = 0]) {
    if (!exitCompleter.isCompleted) {
      exitCompleter.complete(code);
    }
    if (!stdoutController.isClosed) {
      unawaited(stdoutController.close());
    }
    if (!stderrController.isClosed) {
      unawaited(stderrController.close());
    }
  }

  @override
  Stream<List<int>> get stdout => stdoutController.stream;

  @override
  Stream<List<int>> get stderr => stderrController.stream;

  @override
  Future<int> get exitCode => exitCompleter.future;

  @override
  bool kill([ProcessSignal signal = ProcessSignal.sigterm]) {
    killed = true;
    finish(-1);
    return true;
  }

  @override
  int get pid => 4242;

  @override
  IOSink get stdin => throw UnimplementedError();
}

void main() {
  group('parseWarmupProgressLine', () {
    test('parses valid progress and done JSON events', () {
      final progress = parseWarmupProgressLine(
        '{"event":"progress","completed":3,"total":12,"asset":"lib/shaders/visualizer/armillary.frag"}',
      );
      expect(progress, isA<WarmupProgressEvent>());
      final p = progress! as WarmupProgressEvent;
      expect(p.completed, 3);
      expect(p.total, 12);
      expect(p.asset, 'lib/shaders/visualizer/armillary.frag');

      final done = parseWarmupProgressLine('{"event":"done"}');
      expect(done, isA<WarmupDoneEvent>());
    });

    test('clamps out-of-range completed count and ignores noise', () {
      final clamped = parseWarmupProgressLine(
        '{"event":"progress","completed":99,"total":10,"asset":"a.frag"}',
      );
      expect((clamped! as WarmupProgressEvent).completed, 10);

      expect(parseWarmupProgressLine(''), isNull);
      expect(parseWarmupProgressLine('flutter: ANGLE D3D11 init'), isNull);
      expect(parseWarmupProgressLine('{broken json'), isNull);
      expect(parseWarmupProgressLine('{"event":"unknown"}'), isNull);
      expect(
        parseWarmupProgressLine('{"event":"progress","completed":1,"total":0}'),
        isNull,
      );
    });
  });

  group('WindowsShaderWarmupProcess', () {
    test('parses live stdout JSON progress and resets on done/exit', () async {
      final launches = <(String, List<String>)>[];
      final fake = _FakeProcess();
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          launches.add((exe, args));
          return fake;
        },
        executablePath: () => r'C:\Rune\rune.exe',
      );

      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
        profile: 'dev',
      );

      expect(launches, hasLength(1));
      expect(launches.single.$1, r'C:\Rune\rune.exe');
      expect(launches.single.$2, [
        '--warmup-shaders',
        '--parent-pid=$pid',
        '--warmup-tier',
        't2',
        '--profile',
        'dev',
      ]);
      expect(coordinator.isRunning, isTrue);
      expect(coordinator.progress.value.running, isTrue);

      fake.emitStdoutLine('flutter: noisy startup log');
      fake.emitStdoutLine(
        '{"event":"progress","completed":3,"total":12,"asset":"lib/shaders/visualizer/crt_wall_view.frag"}',
      );
      await Future<void>.delayed(Duration.zero);

      expect(coordinator.progress.value.running, isTrue);
      expect(coordinator.progress.value.completed, 3);
      expect(coordinator.progress.value.total, 12);
      expect(
        coordinator.progress.value.currentAsset,
        'lib/shaders/visualizer/crt_wall_view.frag',
      );

      fake.emitStdoutLine('{"event":"done"}');
      await Future<void>.delayed(Duration.zero);
      expect(coordinator.progress.value.running, isFalse);

      fake.finish(0);
      await Future<void>.delayed(Duration.zero);
      expect(coordinator.isRunning, isFalse);
    });

    test('deduplicates concurrent starts for the same build and tier', () async {
      var launchCount = 0;
      final fake = _FakeProcess();
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          launchCount += 1;
          return fake;
        },
      );

      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );
      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );

      expect(launchCount, 1);
      expect(fake.killed, isFalse);

      coordinator.cancel();
      expect(fake.killed, isTrue);
      expect(coordinator.isRunning, isFalse);
      expect(coordinator.progress.value.running, isFalse);
    });

    test('replaces active subprocess when tier changes', () async {
      final spawned = <_FakeProcess>[];
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          final p = _FakeProcess();
          spawned.add(p);
          return p;
        },
      );

      await coordinator.start(
        tier: VisualizerTier.t1,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );
      await coordinator.start(
        tier: VisualizerTier.t3,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );

      expect(spawned, hasLength(2));
      expect(spawned[0].killed, isTrue);
      expect(spawned[1].killed, isFalse);
      expect(coordinator.activeSignature, 'build-1:t3');

      coordinator.cancel();
      expect(spawned[1].killed, isTrue);
    });

    test('skips spawning when shaders are already warmed', () async {
      var launchCount = 0;
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          launchCount += 1;
          return _FakeProcess();
        },
        isAlreadyWarmed:
            ({
              required tier,
              required disabledScenePaths,
              required buildSignature,
            }) async => true,
      );

      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );

      expect(launchCount, 0);
      expect(coordinator.isRunning, isFalse);
    });

    test('forwards disabledScenePaths via --warmup-disabled-scenes', () async {
      final launches = <(String, List<String>)>[];
      final fake = _FakeProcess();
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          launches.add((exe, args));
          return fake;
        },
      );

      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {'builtin:Paperclip', 'builtin:CRT Wall'},
        buildSignature: 'build-1',
      );

      expect(launches, hasLength(1));
      expect(launches.single.$2, [
        '--warmup-shaders',
        '--parent-pid=$pid',
        '--warmup-tier',
        't2',
        '--warmup-disabled-scenes=builtin:CRT Wall,builtin:Paperclip',
      ]);

      coordinator.cancel();
    });

    test('watchdog kills stalled child and resets when progress arrives', () {
      fakeAsync((async) {
        final fake = _FakeProcess();
        final coordinator = WindowsShaderWarmupProcess.forTesting(
          startProcess: (exe, args) async => fake,
          stallTimeout: const Duration(seconds: 10),
        );

        unawaited(
          coordinator.start(
            tier: VisualizerTier.t2,
            disabledScenePaths: const {},
            buildSignature: 'build-1',
          ),
        );
        async.flushMicrotasks();
        expect(coordinator.isRunning, isTrue);

        // Progress arriving before the timeout resets the stall timer.
        async.elapse(const Duration(seconds: 8));
        expect(fake.killed, isFalse);
        fake.emitStdoutLine(
          '{"event":"progress","completed":1,"total":5,"asset":"a.frag"}',
        );
        async.flushMicrotasks();

        // Still alive 8s after progress (16s total).
        async.elapse(const Duration(seconds: 8));
        expect(fake.killed, isFalse);
        expect(coordinator.isRunning, isTrue);

        // No further progress for 2 more seconds (10s since last progress) ->
        // watchdog kills the child and marks finished.
        async.elapse(const Duration(seconds: 2));
        expect(fake.killed, isTrue);
        expect(coordinator.isRunning, isFalse);
        expect(coordinator.progress.value.running, isFalse);
      });
    });
  });
}
