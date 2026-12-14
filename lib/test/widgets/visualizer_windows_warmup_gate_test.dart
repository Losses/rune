import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../widgets/visualizer/engine/scenes/scene_registry.dart';
import '../../widgets/visualizer/engine/shader_warmup.dart';
import '../../widgets/visualizer/engine/windows_shader_warmup_process.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_loading_indicator.dart';
import '../../widgets/visualizer/visualizer_surface.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  @override
  Future<List<String>?> loadOrder() async => null;

  @override
  Future<List<String>?> loadDisabled() async => null;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {}
}

class _FakeWarmupProcess implements Process {
  final StreamController<List<int>> stdoutController =
      StreamController<List<int>>();
  final StreamController<List<int>> stderrController =
      StreamController<List<int>>();
  final Completer<int> exitCompleter = Completer<int>();
  bool killed = false;

  void completeAsset(String asset) {
    stdoutController.add(
      utf8.encode(
        '${jsonEncode({'event': 'progress', 'completed': 1, 'total': 1, 'asset': asset})}\n',
      ),
    );
    stdoutController.add(
      utf8.encode('${jsonEncode(const {'event': 'done'})}\n'),
    );
    finish(0);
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
  int get pid => 9001;

  @override
  IOSink get stdin => throw UnimplementedError();
}

VisualizerFrameSignal _frame(String sceneName, int frameIndex) {
  return VisualizerFrameSignal(
    sceneName: sceneName,
    time: 1.0 + frameIndex * (1 / 60),
    dt: 1 / 60,
    songTime: 1.0,
    seed: 1,
    songSeed: 1,
    frameIndex: frameIndex,
    firstFrame: frameIndex == 1,
    coversCount: 1,
    quality: 1.0,
    accentR: 0.0,
    accentG: 0.0,
    accentB: 0.0,
    hasAccent: false,
    energy: 0.5,
    bass: 0.5,
    mid: 0.5,
    treble: 0.5,
    beat: 0.0,
    phase: 0.0,
    bpm: 120.0,
    onset: 0.0,
    isCoverWall: false,
    wantsCovers: false,
    musicFloats: List.filled(64, 0.0),
    inputs: List.filled(32, 0.0),
    params: List.filled(128, 0.0),
    shot: List.filled(16, 0.0),
    look: List.filled(8, 0.0),
    post: List.filled(24, 0.0),
    spectrum: List.filled(64, 0.0),
    waveform: List.filled(64, 0.0),
    state: List.filled(512, 1.0),
    transitionKind: -1,
    transitionProgress: 0.0,
    transitionSeed: 1,
    transitionColor: const [0.0, 0.0, 0.0, 1.0],
    transitionCutin: const [0.0, 0.0, 0.0, 0.0],
    transitionExtra: const [0.0, 0.0, 0.0, 0.0],
    surfaceWidth: 0,
    surfaceHeight: 0,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets(
    'Windows scene-ready gate holds spinner until active scene assets finish without waiting for unrelated scenes',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = VisualizerScenesProvider.listening(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);
      final tier = tierProvider.effectiveTier;

      final armillaryAssets = VisualizerShaderWarmup.requiredAssetsForScene(
        SceneRegistry.armillary,
        tier: tier,
      );
      final unrelatedAsset = 'lib/shaders/visualizer/crt_wall_view.frag';
      final workers = <String, _FakeWarmupProcess>{};
      final launchOrder = <String>[];

      final warmup = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          final asset = args
              .firstWhere((a) => a.startsWith('--warmup-assets='))
              .substring('--warmup-assets='.length);
          final fake = _FakeWarmupProcess();
          workers[asset] = fake;
          launchOrder.add(asset);
          return fake;
        },
        availableMemoryMbProvider: () => 2500, // 1 worker at a time
        processorCountProvider: () => 8,
        assetsProvider: (_, _) => [...armillaryAssets, unrelatedAsset],
      );

      final loadedPrograms = <String>[];

      addTearDown(() async {
        warmup.stop();
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
                debugUseWindowsWarmupGate: true,
                debugWarmupProcess: warmup,
                debugAreSceneAssetsWarmed: (_, _) async => false,
                debugBuildSignature: 'win-test-build',
                debugLoadProgram: (assetPath) async {
                  loadedPrograms.add(assetPath);
                  return ui.FragmentProgram.fromAsset(assetPath);
                },
              ),
            ),
          ),
        ),
      );

      // Post-frame _start() starts background warmup for default scene (Armillary).
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));

      // Frame ticks while gated MUST NOT trigger prepareScene / FragmentProgram loading.
      frames.add(RustSignalPack(_frame('Armillary', 1), Uint8List(0)));
      await tester.pump(const Duration(milliseconds: 20));
      await tester.pump(const Duration(milliseconds: 20));

      expect(loadedPrograms, isEmpty);
      expect(warmup.isRunning, isTrue);
      // Loading overlay waits for its 250ms showDelay before mounting.
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      // Complete all required assets for Armillary while leaving unrelatedAsset pending.
      for (final asset in armillaryAssets) {
        final proc = workers[asset];
        expect(proc, isNotNull, reason: 'Expected worker spawned for $asset');
        proc!.completeAsset(asset);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 20));
      }

      // Unrelated heavy shader is still compiling, yet Armillary proceeds immediately!
      expect(warmup.isRunning, isTrue);
      expect(warmup.areAssetsReady([unrelatedAsset]), isFalse);
      expect(loadedPrograms, containsAll(armillaryAssets));
    },
  );

  testWidgets(
    'switching scenes while gated prioritizes the new scene and cancels waiting for the old one',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = VisualizerScenesProvider.listening(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);
      final tier = tierProvider.effectiveTier;

      final armillaryAssets = VisualizerShaderWarmup.requiredAssetsForScene(
        SceneRegistry.armillary,
        tier: tier,
      );
      final toriiAssets = VisualizerShaderWarmup.requiredAssetsForScene(
        SceneRegistry.toriiSea,
        tier: tier,
      );
      final armillaryOnly = armillaryAssets
          .where((a) => !toriiAssets.contains(a))
          .toList();
      final toriiOnly = toriiAssets
          .where((a) => !armillaryAssets.contains(a))
          .toList();

      final workers = <String, _FakeWarmupProcess>{};
      final warmup = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          final asset = args
              .firstWhere((a) => a.startsWith('--warmup-assets='))
              .substring('--warmup-assets='.length);
          final fake = _FakeWarmupProcess();
          workers[asset] = fake;
          return fake;
        },
        availableMemoryMbProvider: () => 2500,
        processorCountProvider: () => 8,
        assetsProvider: (_, _) => [
          ...armillaryAssets,
          ...toriiOnly,
        ],
      );

      final loadedPrograms = <String>[];

      addTearDown(() async {
        warmup.stop();
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
                debugUseWindowsWarmupGate: true,
                debugWarmupProcess: warmup,
                debugAreSceneAssetsWarmed: (_, _) async => false,
                debugBuildSignature: 'win-switch-build',
                debugLoadProgram: (assetPath) async {
                  loadedPrograms.add(assetPath);
                  return ui.FragmentProgram.fromAsset(assetPath);
                },
              ),
            ),
          ),
        ),
      );

      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      expect(loadedPrograms, isEmpty);

      // Switch to Torii Sea before Armillary finishes.
      frames.add(RustSignalPack(_frame('Torii Sea', 1), Uint8List(0)));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));

      // Complete all shared + Torii Sea assets (armillaryOnly stays uncompiled).
      for (final asset in toriiAssets) {
        // Complete whichever worker is currently running if it isn't the target yet.
        while (!workers.containsKey(asset) && workers.isNotEmpty) {
          final activeKey = workers.keys.firstWhere(
            (k) => !warmup.completedAssets.contains(k),
          );
          workers[activeKey]!.completeAsset(activeKey);
          await tester.pump();
          await tester.pump(const Duration(milliseconds: 20));
        }
        if (!warmup.completedAssets.contains(asset)) {
          workers[asset]!.completeAsset(asset);
          await tester.pump();
          await tester.pump(const Duration(milliseconds: 20));
        }
      }

      // Torii Sea prepares immediately; Armillary's unique shader was never loaded.
      expect(loadedPrograms, containsAll(toriiAssets));
      for (final a in armillaryOnly) {
        expect(loadedPrograms, isNot(contains(a)));
      }
    },
  );

  testWidgets(
    'non-Windows bypasses the warmup gate completely and prepares immediately',
    (tester) async {
      final controller = VisualizerController();
      final frames = StreamController<RustSignalPack<VisualizerFrameSignal>>();
      final scenesStream = StreamController<VisualizerScenesChanged>();
      final inputsStream = StreamController<VisualizerInputsChanged>();
      final scenesProvider = VisualizerScenesProvider.listening(
        scenesChanged: scenesStream.stream,
        store: _MemorySceneStore(),
        sendScenes: (_) {},
        inputsChanged: inputsStream.stream,
      );
      final tierProvider = VisualizerTierProvider(autoLoad: false);
      final tier = tierProvider.effectiveTier;

      var warmupStarted = false;
      final warmup = WindowsShaderWarmupProcess.forTesting(
        startProcess: (exe, args) async {
          warmupStarted = true;
          return _FakeWarmupProcess();
        },
      );
      final loadedPrograms = <String>[];

      addTearDown(() async {
        warmup.stop();
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        scenesProvider.dispose();
        tierProvider.dispose();
        unawaited(frames.close());
        unawaited(scenesStream.close());
        unawaited(inputsStream.close());
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenesProvider,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(
              value: tierProvider,
            ),
          ],
          child: FluentApp(
            home: SizedBox(
              width: 320,
              height: 180,
              child: VisualizerSurface(
                controller: controller,
                debugFrameStream: frames.stream,
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: (_) {},
                debugUseWindowsWarmupGate: false,
                debugWarmupProcess: warmup,
                debugLoadProgram: (assetPath) async {
                  loadedPrograms.add(assetPath);
                  return ui.FragmentProgram.fromAsset(assetPath);
                },
              ),
            ),
          ),
        ),
      );

      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));

      expect(warmupStarted, isFalse);
      expect(
        loadedPrograms,
        containsAll(
          VisualizerShaderWarmup.requiredAssetsForScene(
            SceneRegistry.defaultScene,
            tier: tier,
          ),
        ),
      );
    },
  );
}
