import 'dart:async';
import 'dart:convert';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../constants/configurations.dart';
import '../../providers/visualizer_tier.dart';
import '../../utils/settings_manager.dart';
import '../../utils/warmup_shaders_mode.dart';

class _FakeSettings implements SettingsManager {
  _FakeSettings(this.tierOverride);

  final String? tierOverride;

  @override
  Future<T?> getValue<T>(String key) async =>
      key == kVisualizerTierOverrideKey ? tierOverride as T? : null;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  group('executableBuildSignature', () {
    test('identifies the running executable by mtime and size', () {
      final signature = executableBuildSignature();
      expect(signature, matches(RegExp(r'^\d+:\d+$')));
      expect(executableBuildSignature(), signature);
    });
  });

  group('resolveWarmupTier', () {
    test(
      'explicit --warmup-tier launch argument wins over persisted override',
      () async {
        expect(
          await resolveWarmupTier(
            _FakeSettings(VisualizerTier.t3.storageValue),
            arguments: const ['--warmup-shaders', '--warmup-tier', 't1'],
          ),
          VisualizerTier.t1,
        );
        expect(
          await resolveWarmupTier(
            _FakeSettings(VisualizerTier.t3.storageValue),
            arguments: const ['--warmup-shaders', '--warmup-tier=t0'],
          ),
          VisualizerTier.t0,
        );
      },
    );

    test('the persisted override wins when no argument is given', () async {
      for (final tier in VisualizerTier.values) {
        expect(await resolveWarmupTier(_FakeSettings(tier.storageValue)), tier);
      }
    });

    test('without a usable override the platform default applies', () async {
      final fallback = VisualizerTierProvider.defaultPlatformTier();
      expect(await resolveWarmupTier(_FakeSettings(null)), fallback);
      expect(await resolveWarmupTier(_FakeSettings('not-a-tier')), fallback);
    });
  });

  group('runShaderWarmupMode', () {
    test(
      'does not impose an artificial timeout on long-running compiles',
      () {
        fakeAsync((async) {
          final exits = <int>[];
          final lines = <String>[];
          final compile = Completer<void>();
          runShaderWarmupMode(
            start:
                ({
                  required tier,
                  required disabledScenePaths,
                  required buildSignature,
                  assets,
                  onProgress,
                }) => compile.future,
            resolveTier: () async => VisualizerTier.t2,
            buildSignature: 'build-a',
            exitProcess: exits.add,
            writeLine: lines.add,
          );
          // Even after 60 minutes, warmup must not be killed by an artificial timeout.
          async.elapse(const Duration(minutes: 60));
          expect(exits, isEmpty);
          expect(lines, isEmpty);

          compile.complete();
          async.flushMicrotasks();
          expect(lines, [jsonEncode(const {'event': 'done'})]);
          expect(exits, isEmpty);

          async.elapse(const Duration(seconds: 1));
          expect(exits, [0]);
        });
      },
    );

    test(
      'a finished warmup emits structured JSON progress and settles before exiting 0',
      () {
        fakeAsync((async) {
          final exits = <int>[];
          final lines = <String>[];
          VisualizerTier? startedTier;
          Set<String>? startedDisabled;
          List<String>? startedAssets;
          String? startedSignature;
          runShaderWarmupMode(
            start:
                ({
                  required tier,
                  required disabledScenePaths,
                  required buildSignature,
                  assets,
                  onProgress,
                }) async {
                  startedTier = tier;
                  startedDisabled = disabledScenePaths;
                  startedAssets = assets;
                  startedSignature = buildSignature;
                  onProgress?.call(
                    1,
                    3,
                    'lib/shaders/visualizer/armillary.frag',
                  );
                  onProgress?.call(
                    3,
                    3,
                    'lib/shaders/visualizer/torii_sea.frag',
                  );
                },
            resolveTier: () async => VisualizerTier.t1,
            buildSignature: 'build-a',
            exitProcess: exits.add,
            writeLine: lines.add,
            settleDelay: const Duration(seconds: 3),
          );
          async.flushMicrotasks();
          expect(startedTier, VisualizerTier.t1);
          expect(startedDisabled, isEmpty);
          expect(startedAssets, isNull);
          expect(startedSignature, 'build-a');
          expect(lines, [
            jsonEncode({
              'event': 'progress',
              'completed': 1,
              'total': 3,
              'asset': 'lib/shaders/visualizer/armillary.frag',
            }),
            jsonEncode({
              'event': 'progress',
              'completed': 3,
              'total': 3,
              'asset': 'lib/shaders/visualizer/torii_sea.frag',
            }),
            jsonEncode(const {'event': 'done'}),
          ]);
          // The GPU cache writes get their settle delay before the exit.
          expect(exits, isEmpty);
          async.elapse(const Duration(seconds: 3));
          expect(exits, [0]);
        });
      },
    );

    test('a failing warmup still exits 0', () {
      fakeAsync((async) {
        final exits = <int>[];
        final lines = <String>[];
        runShaderWarmupMode(
          start:
              ({
                required tier,
                required disabledScenePaths,
                required buildSignature,
                assets,
                onProgress,
              }) async => throw StateError('warmup failed'),
          resolveTier: () async => VisualizerTier.t2,
          buildSignature: 'build-a',
          exitProcess: exits.add,
          writeLine: lines.add,
        );
        async.elapse(const Duration(seconds: 1));
        expect(exits, [0]);
        expect(lines, [jsonEncode(const {'event': 'done'})]);
      });
    });

    test('a failing tier resolution still exits 0', () {
      fakeAsync((async) {
        final exits = <int>[];
        final lines = <String>[];
        var started = false;
        runShaderWarmupMode(
          start:
              ({
                required tier,
                required disabledScenePaths,
                required buildSignature,
                assets,
                onProgress,
              }) async {
                started = true;
              },
          resolveTier: () async => throw StateError('no tier'),
          buildSignature: 'build-a',
          exitProcess: exits.add,
          writeLine: lines.add,
        );
        async.elapse(const Duration(seconds: 1));
        expect(started, isFalse);
        expect(exits, [0]);
      });
    });

    test(
      'forwards --warmup-disabled-scenes and --warmup-assets parsed from arguments',
      () {
        fakeAsync((async) {
          final exits = <int>[];
          Set<String>? receivedDisabled;
          List<String>? receivedAssets;
          runShaderWarmupMode(
            start:
                ({
                  required tier,
                  required disabledScenePaths,
                  required buildSignature,
                  assets,
                  onProgress,
                }) async {
                  receivedDisabled = disabledScenePaths;
                  receivedAssets = assets;
                },
            resolveTier: () async => VisualizerTier.t2,
            arguments: const [
              '--warmup-shaders',
              '--warmup-disabled-scenes=builtin:CRT Wall,builtin:Paperclip',
              '--warmup-assets=lib/shaders/visualizer/armillary.frag,lib/shaders/visualizer/torii_sea.frag',
            ],
            buildSignature: 'build-a',
            exitProcess: exits.add,
            writeLine: (_) {},
          );
          async.elapse(const Duration(seconds: 1));
          expect(receivedDisabled, {'builtin:CRT Wall', 'builtin:Paperclip'});
          expect(receivedAssets, [
            'lib/shaders/visualizer/armillary.frag',
            'lib/shaders/visualizer/torii_sea.frag',
          ]);
          expect(exits, [0]);
        });
      },
    );
  });
}
