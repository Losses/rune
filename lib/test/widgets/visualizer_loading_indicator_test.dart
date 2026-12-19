import 'dart:async';
import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/playback_controller/fft_visualize.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';
import 'package:rune/widgets/visualizer/visualizer_loading_indicator.dart';
import 'package:rune/widgets/visualizer/visualizer_surface.dart';
import 'package:rune/widgets/visualizer/visualizer_warmup_overlay.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  @override
  Future<List<String>?> loadOrder() async => null;

  @override
  Future<List<String>?> loadDisabled() async => null;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {}
}

VisualizerFrameSignal _sampleCpuFrame(String sceneName, int frameIndex) {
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
    isCoverWall: false,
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
    surfaceWidth: 8,
    surfaceHeight: 8,
  );
}

RuneGlWarmupProgress _warmup({required bool done}) => RuneGlWarmupProgress(
  active: !done,
  completedSteps: done ? 10 : 1,
  totalSteps: 10,
  progress: done ? 1.0 : 0.1,
  etaSeconds: null,
  currentSceneId: done ? -1 : 0,
  isComplete: done,
);

/// A [VisualizerSurface] that shows a native GL scene over a texture plugin
/// that stands in for the platform's.
class _NativeSurface {
  static const _channel = MethodChannel('rune_gl_texture');

  final controller = VisualizerController();
  final frames =
      StreamController<RustSignalPack<VisualizerFrameSignal>>.broadcast();

  /// Completed when the platform has presented the frames it was asked for.
  /// Until then no frame is presented.
  final presented = Completer<void>();

  /// How many frames the platform was asked to present.
  int asked = 0;

  /// Mounts the surface and gives it the first frame of a native GL scene.
  /// The texture is made with [createError] when that is given.
  Future<void> pump(
    WidgetTester tester, {
    PlatformException? createError,
  }) async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_channel, (call) async {
          switch (call.method) {
            case 'create':
              if (createError != null) throw createError;
              return 42;
            case 'markFrameAvailable':
              asked += 1;
              await presented.future;
          }
          return null;
        });
    final scenesChanged = StreamController<VisualizerScenesChanged>.broadcast();
    final inputsChanged = StreamController<VisualizerInputsChanged>.broadcast();
    final scenes = VisualizerScenesProvider.listening(
      scenesChanged: scenesChanged.stream,
      store: _MemorySceneStore(),
      sendScenes: (_) {},
      inputsChanged: inputsChanged.stream,
    );
    final tier = VisualizerTierProvider(autoLoad: false);
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      if (!presented.isCompleted) presented.complete();
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(_channel, null);
      await frames.close();
      await scenesChanged.close();
      await inputsChanged.close();
      controller.dispose();
      scenes.dispose();
      tier.dispose();
    });

    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
          ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
        ],
        child: FluentApp(
          locale: const Locale('en'),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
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
              debugFftRegistry: FFTVisualizerRegistry.forTesting(
                onEnabledChanged: (_) {},
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pump();
    frames.add(RustSignalPack(_sampleCpuFrame('Armillary', 1), Uint8List(0)));
    // The texture is made after the frame that builds its view.
    await tester.pump();
    await tester.pump();
    expect(find.byKey(const ValueKey('visualizer_native_gl')), findsOneWidget);
  }

  /// Tells the surface how far the warm-up of the shaders is, as the texture
  /// view does.
  void warmUp(WidgetTester tester, {required bool done}) => tester
      .widget<RuneGlTextureView>(find.byType(RuneGlTextureView))
      .onWarmupProgress!(_warmup(done: done));

  /// Lets [time] pass in steps of a frame, as the texture view asks for its
  /// frames on some of them only.
  Future<void> wait(WidgetTester tester, Duration time) async {
    const step = Duration(milliseconds: 10);
    for (var passed = Duration.zero; passed < time; passed += step) {
      await tester.pump(step);
    }
  }
}

void main() {
  testWidgets(
    'VisualizerLoadingIndicator renders gear SVG and respects reduced motion',
    (tester) async {
      Future<void> pumpIndicator({required bool disableAnimations}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: MediaQuery(
              data: MediaQueryData(disableAnimations: disableAnimations),
              child: const VisualizerLoadingIndicator(),
            ),
          ),
        );
      }

      // Normal motion: rotates smoothly and shows default caption.
      await pumpIndicator(disableAnimations: false);
      // Let the post-frame callback start the repeating rotation ticker.
      await tester.pump();
      expect(find.byType(SvgPicture), findsOneWidget);
      expect(find.text('Preparing visualizer...'), findsOneWidget);

      final rotation = tester.widget<RotationTransition>(
        find.byType(RotationTransition),
      );
      final initialTurn = rotation.turns.value;
      await tester.pump(const Duration(milliseconds: 875));
      expect(rotation.turns.value, greaterThan(initialTurn));

      // Reduced motion: rotation stops and stays static at 0.0.
      await pumpIndicator(disableAnimations: true);
      final reducedRotation = tester.widget<RotationTransition>(
        find.byType(RotationTransition),
      );
      expect(reducedRotation.turns.value, 0.0);
      await tester.pump(const Duration(seconds: 2));
      expect(reducedRotation.turns.value, 0.0);
    },
  );

  testWidgets(
    'VisualizerSurface shows loading indicator before first CPU-surface frame '
    'and dismisses it once a frame renders',
    (tester) async {
      final tempDir = Directory.systemTemp.createTempSync(
        'rune_visualizer_loading_test_',
      );
      const pathProviderChannel = MethodChannel(
        'plugins.flutter.io/path_provider',
      );
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(pathProviderChannel, (call) async {
            return tempDir.path;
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
            .setMockMethodCallHandler(pathProviderChannel, null);
        await frameStream.close();
        await scenesChanged.close();
        await inputsChanged.close();
        scenes.dispose();
        tier.dispose();
        if (tempDir.existsSync()) {
          tempDir.deleteSync(recursive: true);
        }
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
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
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

      // Before the 250ms showDelay elapses, the loading overlay does not flash.
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // Once showDelay elapses, the loading indicator mounts and fades in.
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);
      expect(find.text('Preparing visualizer...'), findsOneWidget);

      // Push City Craft CPU-surface frames until frame 1 renders.
      final rgba = Uint8List(8 * 8 * 4)..fillRange(0, 8 * 8 * 4, 255);
      await tester.runAsync(() async {
        for (var i = 1; i <= 60; i++) {
          frameStream.add(
            RustSignalPack(_sampleCpuFrame('City Craft', i), rgba),
          );
          await Future<void>.delayed(const Duration(milliseconds: 25));
          await tester.pump(const Duration(milliseconds: 25));
          if (controller.frameTick.value > 0) break;
        }
      });

      expect(controller.frameTick.value, greaterThan(0));
      // Let the fade-out complete and unmount the loading overlay.
      await tester.pump(const Duration(milliseconds: 300));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      expect(find.byKey(const ValueKey('visualizer_frame')), findsOneWidget);
    },
  );

  testWidgets(
    'VisualizerSurface shows the loading indicator before the first frame of '
    'a native GL scene is presented and dismisses it once one is',
    (tester) async {
      final surface = _NativeSurface();
      await surface.pump(tester);

      // Before the 250ms showDelay elapses, the loading overlay does not flash.
      await surface.wait(tester, const Duration(milliseconds: 200));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // The texture is ready and was asked for a frame, which is not
      // presented yet.
      await surface.wait(tester, const Duration(milliseconds: 100));
      expect(surface.controller.nativeTextureId.value, 42);
      expect(surface.asked, greaterThan(0));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);
      expect(find.text('Preparing visualizer...'), findsOneWidget);
      await surface.wait(tester, const Duration(seconds: 3));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      surface.presented.complete();
      await surface.wait(tester, const Duration(milliseconds: 400));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      expect(find.byType(Texture), findsOneWidget);
    },
  );

  testWidgets(
    'VisualizerSurface shows the warm-up progress of a native GL scene in '
    'place of the loading indicator, never both',
    (tester) async {
      final surface = _NativeSurface();
      await surface.pump(tester);

      // The warm-up starts before the loading indicator is due.
      surface.warmUp(tester, done: false);
      await surface.wait(tester, const Duration(milliseconds: 600));
      expect(find.byType(ProgressBar), findsOneWidget);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // Once it is over, the first frame is still to come.
      surface.warmUp(tester, done: true);
      await surface.wait(tester, const Duration(milliseconds: 240));
      expect(find.byType(ProgressBar), findsNothing);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      await surface.wait(tester, const Duration(milliseconds: 60));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      surface.presented.complete();
      await surface.wait(tester, const Duration(milliseconds: 400));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      expect(find.byType(VisualizerWarmupOverlay), findsOneWidget);
    },
  );

  testWidgets(
    'VisualizerSurface replaces the loading indicator of a native GL scene '
    'with the warm-up progress that starts while it is shown',
    (tester) async {
      final surface = _NativeSurface();
      await surface.pump(tester);
      await surface.wait(tester, const Duration(milliseconds: 300));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      surface.warmUp(tester, done: false);
      await tester.pump();
      expect(find.byType(ProgressBar), findsOneWidget);
      expect(
        tester
            .widget<VisualizerLoadingOverlay>(
              find.byType(VisualizerLoadingOverlay),
            )
            .visible,
        isFalse,
      );
      await surface.wait(tester, const Duration(milliseconds: 300));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      expect(find.byType(ProgressBar), findsOneWidget);

      surface.warmUp(tester, done: true);
      surface.presented.complete();
      await surface.wait(tester, const Duration(milliseconds: 400));
      expect(find.byType(ProgressBar), findsNothing);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
    },
  );

  testWidgets(
    'VisualizerSurface shows no loading indicator over a native GL scene '
    'that failed to start',
    (tester) async {
      final surface = _NativeSurface();
      await surface.pump(
        tester,
        createError: PlatformException(code: 'NO_GL', message: 'No OpenGL'),
      );

      expect(surface.controller.problem.value, contains('No OpenGL'));
      await surface.wait(tester, const Duration(milliseconds: 600));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
    },
  );

  testWidgets(
    'VisualizerLoadingOverlay never flashes when visible flips false before '
    'showDelay elapses',
    (tester) async {
      Future<void> pumpOverlay({required bool visible}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: VisualizerLoadingOverlay(visible: visible),
          ),
        );
      }

      await pumpOverlay(visible: true);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // Advance 200ms (< 250ms default showDelay); still not mounted.
      await tester.pump(const Duration(milliseconds: 200));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // Flip visible to false before the 250ms timer fires.
      await pumpOverlay(visible: false);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // Pump well past showDelay + fade duration; indicator must never appear.
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
    },
  );

  testWidgets(
    'VisualizerLoadingOverlay fades in after showDelay and fades out and '
    'unmounts once visible flips false',
    (tester) async {
      Future<void> pumpOverlay({required bool visible}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: VisualizerLoadingOverlay(visible: visible),
          ),
        );
      }

      await pumpOverlay(visible: true);
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      await pumpOverlay(visible: false);
      await tester.pump(const Duration(milliseconds: 300));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
    },
  );
}
