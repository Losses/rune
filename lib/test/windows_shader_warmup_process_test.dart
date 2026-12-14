import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/engine/shader_warmup.dart';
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

  void completeAsset(String asset, {int exitCode = 0}) {
    emitStdoutLine(
      jsonEncode({
        'event': 'progress',
        'completed': 1,
        'total': 1,
        'asset': asset,
      }),
    );
    emitStdoutLine(jsonEncode(const {'event': 'done'}));
    finish(exitCode);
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

class _InMemoryStateStore implements ShaderWarmupStateStore {
  String? value;

  @override
  Future<String?> readRaw() async => value;

  @override
  Future<void> writeRaw(String value) async {
    this.value = value;
  }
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

  group('computeWarmupConcurrency', () {
    test('returns 1 on 8GB tight RAM or insufficient budget', () {
      expect(
        computeWarmupConcurrency(availableMemoryMb: 2500, processorCount: 8),
        1,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 2747, processorCount: 8),
        1,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 3000, processorCount: 8),
        1,
      );
    });

    test('scales to 2-3 workers on 16GB class available RAM', () {
      expect(
        computeWarmupConcurrency(availableMemoryMb: 3800, processorCount: 8),
        2,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 4500, processorCount: 8),
        3,
      );
    });

    test('caps at 4 workers on 32GB+ machines', () {
      expect(
        computeWarmupConcurrency(availableMemoryMb: 20000, processorCount: 16),
        4,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 64000, processorCount: 32),
        4,
      );
    });

    test('handles null RAM and low core counts safely', () {
      expect(
        computeWarmupConcurrency(availableMemoryMb: null, processorCount: 16),
        1,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 16000, processorCount: 2),
        1,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 16000, processorCount: 1),
        1,
      );
      expect(
        computeWarmupConcurrency(availableMemoryMb: 16000, processorCount: 0),
        1,
      );
    });
  });

  group('orderWarmupAssets', () {
    test('places lightweight shaders before heavy FXC shaders', () {
      final ordered = orderWarmupAssets(const [
        'lib/shaders/visualizer/growth_view.frag',
        'lib/shaders/visualizer/armillary.frag',
        'lib/shaders/visualizer/crt_wall_view.frag',
        'lib/shaders/visualizer/bellamy.frag',
        'lib/shaders/visualizer/neon_street_arch.frag',
        'lib/shaders/visualizer/torii_sea.frag',
        'lib/shaders/visualizer/growth_depth.frag',
        'lib/shaders/visualizer/neon_street_street.frag',
        'lib/shaders/visualizer/composite.frag',
      ]);

      expect(ordered.sublist(0, 3), [
        'lib/shaders/visualizer/armillary.frag',
        'lib/shaders/visualizer/bellamy.frag',
        'lib/shaders/visualizer/composite.frag',
      ]);
      expect(ordered.sublist(3), [
        'lib/shaders/visualizer/growth_view.frag',
        'lib/shaders/visualizer/crt_wall_view.frag',
        'lib/shaders/visualizer/neon_street_arch.frag',
        'lib/shaders/visualizer/torii_sea.frag',
        'lib/shaders/visualizer/growth_depth.frag',
        'lib/shaders/visualizer/neon_street_street.frag',
      ]);
    });
  });

  group('WindowsShaderWarmupProcess', () {
    test(
      'runs parallel workers up to RAM/CPU budget, aggregates unified progress, and persists state from parent',
      () async {
        final launches = <(String, List<String>, _FakeProcess)>[];
        final store = _InMemoryStateStore();
        final assets = const [
          'lib/shaders/visualizer/torii_sea.frag',
          'lib/shaders/visualizer/composite.frag',
          'lib/shaders/visualizer/armillary.frag',
          'lib/shaders/visualizer/bellamy.frag',
        ];

        final coordinator = WindowsShaderWarmupProcess.forTesting(
          startProcess: (exe, args) async {
            final fake = _FakeProcess();
            launches.add((exe, args, fake));
            return fake;
          },
          executablePath: () => r'C:\Rune\rune.exe',
          availableMemoryMbProvider: () => 4500, // budget -> 3 workers
          processorCountProvider: () => 8, // cpu -> 4 -> min(3,4) = 3
          stateStore: store,
          assetsProvider: (_, _) => assets,
        );

        await coordinator.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-1',
          profile: 'dev',
        );
        await Future<void>.delayed(Duration.zero);

        // 3 concurrent workers launched immediately with lightweight shaders first.
        expect(launches, hasLength(3));
        expect(launches[0].$1, r'C:\Rune\rune.exe');
        expect(launches[0].$2, [
          '--warmup-shaders',
          '--parent-pid=$pid',
          '--warmup-tier',
          't2',
          '--warmup-assets=lib/shaders/visualizer/composite.frag',
          '--profile',
          'dev',
        ]);
        expect(
          launches[1].$2,
          contains('--warmup-assets=lib/shaders/visualizer/armillary.frag'),
        );
        expect(
          launches[2].$2,
          contains('--warmup-assets=lib/shaders/visualizer/bellamy.frag'),
        );
        expect(coordinator.isRunning, isTrue);
        expect(coordinator.progress.value.running, isTrue);
        expect(coordinator.progress.value.completed, 0);
        expect(coordinator.progress.value.total, 4);

        // First worker finishes -> unified progress advances and 4th (heavy) shader spawns.
        launches[0].$3.completeAsset('lib/shaders/visualizer/composite.frag');
        await Future<void>.delayed(Duration.zero);
        await Future<void>.delayed(Duration.zero);

        expect(coordinator.completedAssets, {
          'lib/shaders/visualizer/composite.frag',
        });
        expect(coordinator.progress.value.completed, 1);
        expect(coordinator.progress.value.total, 4);
        expect(launches, hasLength(4));
        expect(
          launches[3].$2,
          contains('--warmup-assets=lib/shaders/visualizer/torii_sea.frag'),
        );

        // Complete remaining workers.
        launches[1].$3.completeAsset('lib/shaders/visualizer/armillary.frag');
        launches[2].$3.completeAsset('lib/shaders/visualizer/bellamy.frag');
        launches[3].$3.completeAsset('lib/shaders/visualizer/torii_sea.frag');
        await Future<void>.delayed(Duration.zero);
        await Future<void>.delayed(Duration.zero);

        expect(coordinator.isRunning, isFalse);
        expect(coordinator.progress.value.running, isFalse);
        expect(coordinator.areAssetsReady(assets), isTrue);

        // Parent coordinator persisted all completed assets to stateStore.
        expect(
          await VisualizerShaderWarmup.areAssetsWarmedFor(
            assets: assets,
            tier: VisualizerTier.t2,
            buildSignature: 'build-1',
            stateStore: store,
          ),
          isTrue,
        );
      },
    );

    test(
      'dynamically drops concurrency back to 1 when available RAM tightens mid-warmup',
      () async {
        var availMb = 16000; // starts at 4 workers
        final launches = <(_FakeProcess, String)>[];
        final assets = const [
          'a.frag',
          'b.frag',
          'c.frag',
          'd.frag',
          'e.frag',
          'f.frag',
        ];

        final coordinator = WindowsShaderWarmupProcess.forTesting(
          startProcess: (exe, args) async {
            final asset = args
                .firstWhere((a) => a.startsWith('--warmup-assets='))
                .substring('--warmup-assets='.length);
            final fake = _FakeProcess();
            launches.add((fake, asset));
            return fake;
          },
          availableMemoryMbProvider: () => availMb,
          processorCountProvider: () => 8,
          assetsProvider: (_, _) => assets,
        );

        await coordinator.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-ram',
        );
        await Future<void>.delayed(Duration.zero);
        expect(launches, hasLength(4));

        // System RAM tightens: concurrency budget drops to 1.
        availMb = 2200;

        // First 3 workers finish: 1 worker is still running, so NO new worker spawns yet.
        launches[0].$1.completeAsset('a.frag');
        launches[1].$1.completeAsset('b.frag');
        launches[2].$1.completeAsset('c.frag');
        await Future<void>.delayed(Duration.zero);
        await Future<void>.delayed(Duration.zero);
        expect(launches, hasLength(4));

        // 4th worker finishes (active drops to 0): exactly 1 worker spawns for e.frag.
        launches[3].$1.completeAsset('d.frag');
        await Future<void>.delayed(Duration.zero);
        await Future<void>.delayed(Duration.zero);
        expect(launches, hasLength(5));
        expect(launches[4].$2, 'e.frag');

        coordinator.stop();
      },
    );

    test(
      'prioritizeAssets moves requested assets to front of queue and waitForAssets resolves immediately when they finish',
      () async {
        final launches = <(_FakeProcess, String)>[];
        final assets = const [
          'light_1.frag',
          'light_2.frag',
          'light_3.frag',
          'torii_sea.frag',
        ];

        final coordinator = WindowsShaderWarmupProcess.forTesting(
          startProcess: (exe, args) async {
            final asset = args
                .firstWhere((a) => a.startsWith('--warmup-assets='))
                .substring('--warmup-assets='.length);
            final fake = _FakeProcess();
            launches.add((fake, asset));
            return fake;
          },
          availableMemoryMbProvider: () => 2500, // 1 worker at a time
          processorCountProvider: () => 8,
          assetsProvider: (_, _) => assets,
        );

        await coordinator.start(
          tier: VisualizerTier.t2,
          disabledScenePaths: const {},
          buildSignature: 'build-prio',
        );
        await Future<void>.delayed(Duration.zero);
        expect(launches, hasLength(1));
        expect(launches[0].$2, 'light_1.frag');

        // User opens Torii Sea while light_1 is compiling.
        coordinator.prioritizeAssets(const ['torii_sea.frag']);
        var toriiReady = false;
        final waitFuture = coordinator
            .waitForAssets(const ['torii_sea.frag'])
            .then((_) {
              toriiReady = true;
            });

        // Finish light_1 -> torii_sea must jump ahead of light_2 and light_3!
        launches[0].$1.completeAsset('light_1.frag');
        await Future<void>.delayed(Duration.zero);
        await Future<void>.delayed(Duration.zero);
        expect(launches, hasLength(2));
        expect(launches[1].$2, 'torii_sea.frag');
        expect(toriiReady, isFalse);

        // Finish torii_sea -> waitForAssets resolves immediately without waiting for light_2/light_3.
        launches[1].$1.completeAsset('torii_sea.frag');
        await waitFuture;
        expect(toriiReady, isTrue);
        expect(coordinator.areAssetsReady(const ['torii_sea.frag']), isTrue);
        expect(coordinator.isRunning, isTrue);

        coordinator.stop();
      },
    );

    test('stop() kills all active worker processes cleanly', () async {
      final spawned = <_FakeProcess>[];
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          final p = _FakeProcess();
          spawned.add(p);
          return p;
        },
        availableMemoryMbProvider: () => 20000,
        processorCountProvider: () => 16,
        assetsProvider: (_, _) => const ['a.frag', 'b.frag', 'c.frag', 'd.frag'],
      );

      await coordinator.start(
        tier: VisualizerTier.t2,
        disabledScenePaths: const {},
        buildSignature: 'build-stop',
      );
      await Future<void>.delayed(Duration.zero);
      expect(spawned, hasLength(4));

      coordinator.stop();
      for (final proc in spawned) {
        expect(proc.killed, isTrue);
      }
      expect(coordinator.isRunning, isFalse);
      expect(coordinator.progress.value.running, isFalse);
    });

    test('deduplicates concurrent starts and replaces active session on tier change', () async {
      final spawned = <_FakeProcess>[];
      final coordinator = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          final p = _FakeProcess();
          spawned.add(p);
          return p;
        },
        availableMemoryMbProvider: () => 2500,
        processorCountProvider: () => 4,
        assetsProvider: (_, _) => const ['a.frag', 'b.frag'],
      );

      await coordinator.start(
        tier: VisualizerTier.t1,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );
      await coordinator.start(
        tier: VisualizerTier.t1,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );
      await Future<void>.delayed(Duration.zero);
      expect(spawned, hasLength(1));
      expect(spawned[0].killed, isFalse);

      await coordinator.start(
        tier: VisualizerTier.t3,
        disabledScenePaths: const {},
        buildSignature: 'build-1',
      );
      await Future<void>.delayed(Duration.zero);
      expect(spawned, hasLength(2));
      expect(spawned[0].killed, isTrue);
      expect(spawned[1].killed, isFalse);
      expect(coordinator.activeSignature, 'build-1:t3');

      coordinator.stop();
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

    test('does not kill long-running workers with an artificial stall watchdog', () {
      fakeAsync((async) {
        final fake = _FakeProcess();
        final coordinator = WindowsShaderWarmupProcess.forTesting(
          startProcess: (exe, args) async => fake,
          availableMemoryMbProvider: () => 2500,
          processorCountProvider: () => 4,
          assetsProvider: (_, _) => const ['crt_wall_view.frag'],
        );

        unawaited(
          coordinator.start(
            tier: VisualizerTier.t2,
            disabledScenePaths: const {},
            buildSignature: 'build-long',
          ),
        );
        async.flushMicrotasks();
        expect(coordinator.isRunning, isTrue);

        // Even after 10 minutes with no progress event, the worker stays alive.
        async.elapse(const Duration(minutes: 10));
        expect(fake.killed, isFalse);
        expect(coordinator.isRunning, isTrue);

        coordinator.stop();
        expect(fake.killed, isTrue);
      });
    });
  });
}
