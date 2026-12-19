import 'dart:async';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../widgets/playback_controller/fft_visualize.dart';
import '../../widgets/visualizer/engine/pixel_surface_renderer.dart';
import '../../widgets/visualizer/engine/scene_spec.dart';
import '../../widgets/visualizer/engine/scenes/scene_registry.dart';
import '../../widgets/visualizer/engine/tier_frame_pace.dart';
import '../../widgets/visualizer/lab/lab_overlay.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_surface.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  @override
  Future<List<String>?> loadOrder() async => null;

  @override
  Future<List<String>?> loadDisabled() async => null;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {}
}

VisualizerFrameSignal _frame(
  String sceneName,
  int frameIndex, {
  bool isCoverWall = false,
  int surfaceWidth = 0,
  int surfaceHeight = 0,
}) {
  return VisualizerFrameSignal(
    sceneName: sceneName,
    time: 1.0 + frameIndex * 0.016,
    dt: 0.016,
    songTime: 1.0,
    seed: 1,
    songSeed: 1,
    frameIndex: frameIndex,
    firstFrame: frameIndex == 1,
    coversCount: 0,
    quality: 1.0,
    accentR: 0.3,
    accentG: 0.5,
    accentB: 0.9,
    hasAccent: true,
    energy: 0.5,
    bass: 0.4,
    mid: 0.3,
    treble: 0.2,
    beat: 0.0,
    phase: 0.0,
    bpm: 120.0,
    onset: 0.0,
    isCoverWall: isCoverWall,
    wantsCovers: false,
    musicFloats: List.filled(58, 0.0),
    inputs: List.filled(32, 0.0),
    params: List.filled(128, 0.0),
    shot: List.filled(16, 0.0),
    look: List.filled(8, 0.0),
    post: List.filled(24, 0.0),
    spectrum: List.filled(64, 0.0),
    waveform: List.filled(64, 0.0),
    state: const [8.0, 8.0, 0.0, 0.0, 2.0, 320.0, 180.0],
    transitionKind: -1,
    transitionProgress: 0.0,
    transitionSeed: 1,
    transitionColor: const [0.0, 0.0, 0.0, 1.0],
    transitionCutin: const [0.0, 0.0, 0.0, 0.0],
    transitionExtra: const [0.0, 0.0, 0.0, 0.0],
    surfaceWidth: surfaceWidth,
    surfaceHeight: surfaceHeight,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('SceneRegistry backend routing', () {
    test('routes all 9 GPU scenes to nativeGl by default', () {
      const gpuScenes = [
        SceneRegistry.armillary,
        SceneRegistry.bellamy,
        SceneRegistry.crtWall,
        SceneRegistry.emojiTunnel,
        SceneRegistry.growth,
        SceneRegistry.meadow,
        SceneRegistry.neonStreet,
        SceneRegistry.paperclip,
        SceneRegistry.toriiSea,
      ];
      for (final spec in gpuScenes) {
        expect(spec.backend, SceneBackend.nativeGl, reason: spec.id);
        expect(spec.isNativeGl, isTrue, reason: spec.id);
        expect(spec.isCpuSurface, isFalse, reason: spec.id);
        expect(resolveNativeGlSceneId(spec.id), spec.id, reason: spec.id);
      }
      expect(resolveNativeGlSceneId('validation'), 'validation');
    });

    test('routes all 3 CPU pixel-art scenes to cpuSurface at physical size', () {
      const cpuScenes = [
        SceneRegistry.aquarium,
        SceneRegistry.cityCraft,
        SceneRegistry.endlessSubway,
      ];
      for (final spec in cpuScenes) {
        expect(spec.backend, SceneBackend.cpuSurface, reason: spec.id);
        expect(spec.isCpuSurface, isTrue, reason: spec.id);
        expect(spec.isNativeGl, isFalse, reason: spec.id);
        expect(spec.pixelArt, isTrue, reason: spec.id);
        expect(spec.rendersAtPhysicalSize, isTrue, reason: spec.id);
        expect(resolveNativeGlSceneId(spec.id), isNull, reason: spec.id);
      }
      expect(SceneRegistry.all.length, 12);
    });
  });

  group('PixelSurfaceRenderer shader error handling', () {
    test('records shader load failures once and reports sceneError', () async {
      var loadCalls = 0;
      String? reportedAsset;
      final renderer = PixelSurfaceRenderer(
        onFrameReady: (_) {},
        onPerfStats: (_) {},
        onShaderError: (asset, _) => reportedAsset = asset,
        loadProgram: (assetPath) async {
          loadCalls++;
          throw StateError('simulated shader compile error');
        },
        pace: TierFramePace(),
      );
      addTearDown(renderer.dispose);

      await renderer.prepareScene(SceneRegistry.cityCraft);
      expect(loadCalls, 1);
      expect(reportedAsset, kPixelSurfaceShaderAsset);
      expect(
        renderer.sceneError(SceneRegistry.cityCraft),
        contains('simulated shader compile error'),
      );
      expect(renderer.sceneError(SceneRegistry.armillary), isNull);

      // Re-preparing does not retry a permanently failed shader load.
      await renderer.prepareScene(SceneRegistry.aquarium);
      expect(loadCalls, 1);
    });
  });

  group('VisualizerSurface routing and degradation', () {
    const glChannel = MethodChannel('rune_gl_texture');

    testWidgets(
      'renders RuneGlTextureView by default for GPU scenes and degrades '
      'gracefully when native GL creation fails',
      (tester) async {
        final createCalls = <String>[];
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') {
                final args = call.arguments as Map<Object?, Object?>;
                createCalls.add(args['sceneId']! as String);
                throw PlatformException(
                  code: 'NO_GL',
                  message: 'Headless test environment has no OpenGL context',
                );
              }
              return null;
            });

        final controller = VisualizerController();
        final frameStream =
            StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();
        final scenesChanged =
            StreamController<VisualizerScenesChanged>.broadcast();
        final inputsChanged =
            StreamController<VisualizerInputsChanged>.broadcast();
        final store = _MemorySceneStore();
        final scenes = VisualizerScenesProvider.listening(
          scenesChanged: scenesChanged.stream,
          store: store,
          sendScenes: (_) {},
          inputsChanged: inputsChanged.stream,
        );
        final tier = VisualizerTierProvider(autoLoad: false);
        final visibility = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (_) {},
        );
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
          await frameStream.close();
          await scenesChanged.close();
          await inputsChanged.close();
          scenes.dispose();
          tier.dispose();
        });

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<VisualizerScenesProvider>.value(
                value: scenes,
              ),
              ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ],
            child: FluentApp(
              home: SizedBox(
                width: 320,
                height: 180,
                child: VisualizerSurface(
                  controller: controller,
                  debugFrameStream: frameStream.stream,
                  debugVisibilityCoordinator: visibility,
                  debugSendSignal: (_) {},
                  debugFftRegistry: FFTVisualizerRegistry.forTesting(
                    onEnabledChanged: (_) {},
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pump();

        // Emit a GPU scene frame (Armillary) without any RUNE_NATIVE_GL env var.
        frameStream.add(RustSignalPack(_frame('Armillary', 1), Uint8List(0)));
        await tester.pump();
        await tester.pump();

        expect(find.byKey(const ValueKey('visualizer_native_gl')), findsOneWidget);
        expect(find.byType(RuneGlTextureView), findsOneWidget);
        expect(createCalls, ['armillary']);
        // Graceful degradation: no uncaught exception, surfaces error on controller.problem.
        expect(tester.takeException(), isNull);
        expect(
          controller.problem.value,
          contains('Headless test environment has no OpenGL context'),
        );
        expect(controller.nativeTextureId.value, isNull);

        // Switching to Cover Wall clears the native GL view and error cleanly.
        frameStream.add(
          RustSignalPack(
            _frame('Cover Wall', 2, isCoverWall: true),
            Uint8List(0),
          ),
        );
        await tester.pump();
        await tester.pump();
        expect(find.byType(RuneGlTextureView), findsNothing);
        expect(controller.problem.value, isNull);
      },
    );

    testWidgets(
      'reports CPU-surface shader load failures and clears them when switching '
      'to a native GL scene or Cover Wall',
      (tester) async {
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 42;
              return null;
            });

        final controller = VisualizerController();
        final frameStream =
            StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();
        final scenesChanged =
            StreamController<VisualizerScenesChanged>.broadcast();
        final inputsChanged =
            StreamController<VisualizerInputsChanged>.broadcast();
        final store = _MemorySceneStore();
        final scenes = VisualizerScenesProvider.listening(
          scenesChanged: scenesChanged.stream,
          store: store,
          sendScenes: (_) {},
          inputsChanged: inputsChanged.stream,
        );
        final tier = VisualizerTierProvider(autoLoad: false);
        final visibility = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (_) {},
        );
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
          await frameStream.close();
          await scenesChanged.close();
          await inputsChanged.close();
          scenes.dispose();
          tier.dispose();
        });

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<VisualizerScenesProvider>.value(
                value: scenes,
              ),
              ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ],
            child: FluentApp(
              home: SizedBox(
                width: 320,
                height: 180,
                child: VisualizerSurface(
                  controller: controller,
                  debugFrameStream: frameStream.stream,
                  debugVisibilityCoordinator: visibility,
                  debugSendSignal: (_) {},
                  debugFftRegistry: FFTVisualizerRegistry.forTesting(
                    onEnabledChanged: (_) {},
                  ),
                  debugLoadProgram: (assetPath) async {
                    if (assetPath == kPixelSurfaceShaderAsset) {
                      throw StateError('pixel_surface_post load failed');
                    }
                    return ui.FragmentProgram.fromAsset(assetPath);
                  },
                ),
              ),
            ),
          ),
        );
        await tester.pump();

        // Emit a CPU scene (City Craft) -> triggers shader load failure.
        final rgba = Uint8List(8 * 8 * 4)..fillRange(0, 8 * 8 * 4, 255);
        frameStream.add(
          RustSignalPack(
            _frame('City Craft', 1, surfaceWidth: 8, surfaceHeight: 8),
            rgba,
          ),
        );
        await tester.pump();
        await tester.pump();

        expect(
          controller.problem.value,
          contains('pixel_surface_post load failed'),
        );

        // Switching to a native GL scene clears the CPU shader error and mounts
        // RuneGlTextureView, marking the scene rendered once the texture is ready.
        frameStream.add(RustSignalPack(_frame('Torii Sea', 2), Uint8List(0)));
        await tester.pump();
        await tester.pump();

        expect(controller.problem.value, isNull);
        expect(find.byType(RuneGlTextureView), findsOneWidget);
      },
    );
  });

  group('RuneGlTextureView lifecycle', () {
    const glChannel = MethodChannel('rune_gl_texture');

    testWidgets(
      'invokes onTextureReady after setScene and suppresses stale completions',
      (tester) async {
        final setSceneCalls = <String>[];
        final setSceneCompleters = <String, Completer<void>>{};
        var readyCount = 0;
        Object? lastError;

        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 7;
              if (call.method == 'setScene') {
                final args = call.arguments as Map<Object?, Object?>;
                final scene = args['sceneId']! as String;
                setSceneCalls.add(scene);
                final completer = Completer<void>();
                setSceneCompleters[scene] = completer;
                await completer.future;
                return null;
              }
              return null;
            });
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
        });

        Widget buildView(String sceneId) {
          return Directionality(
            textDirection: TextDirection.ltr,
            child: SizedBox(
              width: 320,
              height: 180,
              child: RuneGlTextureView(
                sceneId: sceneId,
                active: false,
                onTextureReady: () => readyCount++,
                onError: (err) => lastError = err,
              ),
            ),
          );
        }

        await tester.pumpWidget(buildView('armillary'));
        await tester.pump();
        await tester.pump();
        expect(readyCount, 1);

        // Rapid consecutive switches: only the latest scene completion should
        // trigger onTextureReady.
        await tester.pumpWidget(buildView('growth'));
        await tester.pump();
        await tester.pumpWidget(buildView('torii_sea'));
        await tester.pump();

        expect(setSceneCalls, ['growth', 'torii_sea']);
        expect(readyCount, 1);

        // Stale completion for 'growth' is ignored.
        setSceneCompleters['growth']!.complete();
        await tester.pump();
        expect(readyCount, 1);

        // Latest completion for 'torii_sea' fires onTextureReady.
        setSceneCompleters['torii_sea']!.complete();
        await tester.pump();
        expect(readyCount, 2);
        expect(lastError, isNull);
      },
    );

    testWidgets(
      'applies latest sceneId via setScene when switched during in-flight create',
      (tester) async {
        final createCompleter = Completer<int>();
        final createCalls = <String>[];
        final setSceneCalls = <String>[];
        var readyCount = 0;

        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') {
                final args = call.arguments as Map<Object?, Object?>;
                createCalls.add(args['sceneId']! as String);
                return createCompleter.future;
              }
              if (call.method == 'setScene') {
                final args = call.arguments as Map<Object?, Object?>;
                setSceneCalls.add(args['sceneId']! as String);
                return null;
              }
              return null;
            });
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
        });

        Widget buildView(String sceneId) {
          return Directionality(
            textDirection: TextDirection.ltr,
            child: SizedBox(
              width: 320,
              height: 180,
              child: RuneGlTextureView(
                sceneId: sceneId,
                active: false,
                onTextureReady: () => readyCount++,
              ),
            ),
          );
        }

        await tester.pumpWidget(buildView('armillary'));
        await tester.pump();
        expect(createCalls, ['armillary']);
        expect(readyCount, 0);

        // Switch scene while create is still pending.
        await tester.pumpWidget(buildView('bellamy'));
        await tester.pump();
        expect(setSceneCalls, isEmpty);

        // Resolve create: must immediately apply 'bellamy' via setScene and
        // invoke onTextureReady once setScene completes.
        createCompleter.complete(11);
        await tester.pump();
        await tester.pump();

        expect(setSceneCalls, ['bellamy']);
        expect(readyCount, 1);
      },
    );

    testWidgets(
      'suppresses onError and disposes late textureId when unmounted during create',
      (tester) async {
        final createCompleter = Completer<int>();
        final disposedIds = <int>[];
        var errorCount = 0;
        var readyCount = 0;

        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') {
                return createCompleter.future;
              }
              if (call.method == 'dispose') {
                final args = call.arguments as Map<Object?, Object?>;
                disposedIds.add(args['textureId']! as int);
                throw PlatformException(
                  code: 'TEARDOWN',
                  message: 'simulated late dispose error',
                );
              }
              return null;
            });
        addTearDown(() async {
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
        });

        await tester.pumpWidget(
          Directionality(
            textDirection: TextDirection.ltr,
            child: SizedBox(
              width: 320,
              height: 180,
              child: RuneGlTextureView(
                sceneId: 'armillary',
                active: false,
                onTextureReady: () => readyCount++,
                onError: (_) => errorCount++,
              ),
            ),
          ),
        );
        await tester.pump();

        // Dispose the widget while create is still in flight.
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();

        // Late create completion must dispose the texture ID cleanly without
        // invoking onError or throwing an unhandled async exception.
        createCompleter.complete(99);
        await tester.pump();
        await tester.pump();

        expect(disposedIds, [99]);
        expect(errorCount, 0);
        expect(readyCount, 0);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'suppresses stale setScene errors and propagates latest error until subsequent success',
      (tester) async {
        final setSceneCompleters = <String, Completer<void>>{};
        var readyCount = 0;
        final errors = <Object>[];

        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 17;
              if (call.method == 'setScene') {
                final args = call.arguments as Map<Object?, Object?>;
                final scene = args['sceneId']! as String;
                final completer = Completer<void>();
                setSceneCompleters[scene] = completer;
                await completer.future;
                return null;
              }
              return null;
            });
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
        });

        Widget buildView(String sceneId) {
          return Directionality(
            textDirection: TextDirection.ltr,
            child: SizedBox(
              width: 320,
              height: 180,
              child: RuneGlTextureView(
                sceneId: sceneId,
                active: false,
                onTextureReady: () => readyCount++,
                onError: errors.add,
              ),
            ),
          );
        }

        await tester.pumpWidget(buildView('armillary'));
        await tester.pump();
        await tester.pump();
        expect(readyCount, 1);

        // Rapid switch: 'growth' fails late after 'torii_sea' becomes active.
        await tester.pumpWidget(buildView('growth'));
        await tester.pump();
        await tester.pumpWidget(buildView('torii_sea'));
        await tester.pump();

        setSceneCompleters['growth']!.completeError(
          PlatformException(code: 'STALE', message: 'stale growth error'),
        );
        await tester.pump();
        expect(errors, isEmpty);

        // Latest scene failure IS reported.
        setSceneCompleters['torii_sea']!.completeError(
          PlatformException(code: 'GL_FAIL', message: 'torii_sea compile fail'),
        );
        await tester.pump();
        expect(errors, hasLength(1));
        expect(errors.single.toString(), contains('torii_sea compile fail'));

        // Subsequent scene switch succeeds and fires onTextureReady.
        await tester.pumpWidget(buildView('paperclip'));
        await tester.pump();
        setSceneCompleters['paperclip']!.complete();
        await tester.pump();
        expect(readyCount, 2);
      },
    );
  });

  group('VisualizerSurface idle wakeups, nativeTextureId, and GL errors', () {
    const glChannel = MethodChannel('rune_gl_texture');

    testWidgets(
      'AppLifecycleState hidden/paused pauses RuneGlTextureView.active and stops CPU ticker',
      (tester) async {
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 55;
              return null;
            });

        final controller = VisualizerController();
        final frameStream =
            StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();
        final scenesChanged =
            StreamController<VisualizerScenesChanged>.broadcast();
        final inputsChanged =
            StreamController<VisualizerInputsChanged>.broadcast();
        final scenes = VisualizerScenesProvider.listening(
          scenesChanged: scenesChanged.stream,
          store: _MemorySceneStore(),
          sendScenes: (_) {},
          inputsChanged: inputsChanged.stream,
        );
        final tier = VisualizerTierProvider(autoLoad: false);
        final visibility = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (_) {},
        );
        addTearDown(() async {
          tester.binding.handleAppLifecycleStateChanged(
            AppLifecycleState.resumed,
          );
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
          await frameStream.close();
          await scenesChanged.close();
          await inputsChanged.close();
          scenes.dispose();
          tier.dispose();
          controller.dispose();
        });

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<VisualizerScenesProvider>.value(
                value: scenes,
              ),
              ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ],
            child: FluentApp(
              home: SizedBox(
                width: 320,
                height: 180,
                child: VisualizerSurface(
                  controller: controller,
                  debugFrameStream: frameStream.stream,
                  debugVisibilityCoordinator: visibility,
                  debugSendSignal: (_) {},
                  debugFftRegistry: FFTVisualizerRegistry.forTesting(
                    onEnabledChanged: (_) {},
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pump();

        // GPU scene: RuneGlTextureView is active while visible.
        frameStream.add(RustSignalPack(_frame('Armillary', 1), Uint8List(0)));
        await tester.pump();
        await tester.pump();

        expect(
          tester.widget<RuneGlTextureView>(find.byType(RuneGlTextureView)).active,
          isTrue,
        );

        // Hidden stops RuneGlTextureView.active and its ticker.
        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
        await tester.pump();
        expect(
          tester.widget<RuneGlTextureView>(find.byType(RuneGlTextureView)).active,
          isFalse,
        );
        expect(tester.binding.hasScheduledFrame, isFalse);

        // Resumed re-activates RuneGlTextureView.
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pump();
        expect(
          tester.widget<RuneGlTextureView>(find.byType(RuneGlTextureView)).active,
          isTrue,
        );

        // Paused also sets active: false.
        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        await tester.pump();
        expect(
          tester.widget<RuneGlTextureView>(find.byType(RuneGlTextureView)).active,
          isFalse,
        );
        expect(tester.binding.hasScheduledFrame, isFalse);

        // Resume and switch to CPU scene: ticker runs while visible, stops when hidden.
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pump();
        final rgba = Uint8List(8 * 8 * 4)..fillRange(0, 8 * 8 * 4, 255);
        frameStream.add(
          RustSignalPack(
            _frame('City Craft', 2, surfaceWidth: 8, surfaceHeight: 8),
            rgba,
          ),
        );
        await tester.pump();
        expect(tester.binding.hasScheduledFrame, isTrue);

        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
        await tester.pump();
        expect(tester.binding.hasScheduledFrame, isFalse);

        // Cover Wall stops CPU ticker even after resuming visibility.
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pump();
        expect(tester.binding.hasScheduledFrame, isTrue);

        frameStream.add(
          RustSignalPack(
            _frame('Cover Wall', 3, isCoverWall: true),
            Uint8List(0),
          ),
        );
        await tester.pump();
        await tester.pump();
        expect(tester.binding.hasScheduledFrame, isFalse);
      },
    );

    testWidgets(
      'populates VisualizerController.nativeTextureId for GPU scenes, renders '
      'Texture in LabScenePreview, and clears on switch/dispose',
      (tester) async {
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 88;
              return null;
            });

        final controller = VisualizerController();
        final frameStream =
            StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();
        final scenesChanged =
            StreamController<VisualizerScenesChanged>.broadcast();
        final inputsChanged =
            StreamController<VisualizerInputsChanged>.broadcast();
        final scenes = VisualizerScenesProvider.listening(
          scenesChanged: scenesChanged.stream,
          store: _MemorySceneStore(),
          sendScenes: (_) {},
          inputsChanged: inputsChanged.stream,
        );
        final tier = VisualizerTierProvider(autoLoad: false);
        final visibility = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (_) {},
        );
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
          await frameStream.close();
          await scenesChanged.close();
          await inputsChanged.close();
          scenes.dispose();
          tier.dispose();
          controller.dispose();
        });

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<VisualizerScenesProvider>.value(
                value: scenes,
              ),
              ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ],
            child: FluentApp(
              home: Column(
                children: [
                  SizedBox(
                    width: 320,
                    height: 180,
                    child: VisualizerSurface(
                      controller: controller,
                      debugFrameStream: frameStream.stream,
                      debugVisibilityCoordinator: visibility,
                      debugSendSignal: (_) {},
                      debugFftRegistry: FFTVisualizerRegistry.forTesting(
                        onEnabledChanged: (_) {},
                      ),
                    ),
                  ),
                  SizedBox(
                    width: 160,
                    height: 90,
                    child: LabScenePreview(
                      controller: controller,
                      peeking: false,
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
        await tester.pump();
        expect(controller.nativeTextureId.value, isNull);

        // GPU scene populates nativeTextureId and LabScenePreview renders Texture(88).
        frameStream.add(RustSignalPack(_frame('Growth', 1), Uint8List(0)));
        await tester.pump();
        await tester.pump();
        await tester.pump();

        expect(controller.nativeTextureId.value, 88);
        final previewTextures = tester
            .widgetList<Texture>(
              find.descendant(
                of: find.byType(LabScenePreview),
                matching: find.byType(Texture),
              ),
            )
            .toList();
        expect(previewTextures, hasLength(1));
        expect(previewTextures.single.textureId, 88);

        // Switching to a CPU scene clears nativeTextureId.
        final rgba = Uint8List(8 * 8 * 4)..fillRange(0, 8 * 8 * 4, 255);
        frameStream.add(
          RustSignalPack(
            _frame('City Craft', 2, surfaceWidth: 8, surfaceHeight: 8),
            rgba,
          ),
        );
        await tester.pump();
        await tester.pump();
        expect(controller.nativeTextureId.value, isNull);

        // Switching back to GPU repopulates nativeTextureId; disposing clears it.
        frameStream.add(RustSignalPack(_frame('Armillary', 3), Uint8List(0)));
        await tester.pump();
        await tester.pump();
        expect(controller.nativeTextureId.value, 88);

        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        expect(controller.nativeTextureId.value, isNull);
      },
    );

    testWidgets(
      'propagates native GL setScene errors to controller.problem and clears on subsequent success',
      (tester) async {
        var failGrowth = true;
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(glChannel, (call) async {
              if (call.method == 'create') return 64;
              if (call.method == 'setScene') {
                final args = call.arguments as Map<Object?, Object?>;
                if (args['sceneId'] == 'growth' && failGrowth) {
                  throw PlatformException(
                    code: 'SHADER_ERROR',
                    message: 'growth fragment compile failed',
                  );
                }
              }
              return null;
            });

        final controller = VisualizerController();
        final frameStream =
            StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();
        final scenesChanged =
            StreamController<VisualizerScenesChanged>.broadcast();
        final inputsChanged =
            StreamController<VisualizerInputsChanged>.broadcast();
        final scenes = VisualizerScenesProvider.listening(
          scenesChanged: scenesChanged.stream,
          store: _MemorySceneStore(),
          sendScenes: (_) {},
          inputsChanged: inputsChanged.stream,
        );
        final tier = VisualizerTierProvider(autoLoad: false);
        final visibility = VisualizerVisibilityCoordinator.forTesting(
          onVisibleChanged: (_) {},
        );
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
          await tester.pump();
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
              .setMockMethodCallHandler(glChannel, null);
          await frameStream.close();
          await scenesChanged.close();
          await inputsChanged.close();
          scenes.dispose();
          tier.dispose();
          controller.dispose();
        });

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<VisualizerScenesProvider>.value(
                value: scenes,
              ),
              ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ],
            child: FluentApp(
              home: SizedBox(
                width: 320,
                height: 180,
                child: VisualizerSurface(
                  controller: controller,
                  debugFrameStream: frameStream.stream,
                  debugVisibilityCoordinator: visibility,
                  debugSendSignal: (_) {},
                  debugFftRegistry: FFTVisualizerRegistry.forTesting(
                    onEnabledChanged: (_) {},
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pump();

        frameStream.add(RustSignalPack(_frame('Armillary', 1), Uint8List(0)));
        await tester.pump();
        await tester.pump();
        expect(controller.problem.value, isNull);

        // Switching to 'growth' fails and surfaces on controller.problem.
        frameStream.add(RustSignalPack(_frame('Growth', 2), Uint8List(0)));
        await tester.pump();
        await tester.pump();
        expect(
          controller.problem.value,
          contains('growth fragment compile failed'),
        );

        // Switching to 'torii_sea' succeeds and clears controller.problem.
        failGrowth = false;
        frameStream.add(RustSignalPack(_frame('Torii Sea', 3), Uint8List(0)));
        await tester.pump();
        await tester.pump();
        expect(controller.problem.value, isNull);
      },
    );
  });
}
