import 'dart:async';
import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';
import 'package:rune/widgets/visualizer/visualizer_loading_indicator.dart';
import 'package:rune/widgets/visualizer/visualizer_surface.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  @override
  Future<List<String>?> loadOrder() async => null;

  @override
  Future<List<String>?> loadDisabled() async => null;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {}
}

VisualizerFrameSignal _sampleCpuFrame(
  String sceneName,
  int frameIndex, {
  bool isCoverWall = false,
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
    surfaceWidth: 8,
    surfaceHeight: 8,
  );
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
        onVisibleChanged: (_, _) {},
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
              ),
            ),
          ),
        ),
      );

      // Begin loading/resuming a scene so the loading overlay is eligible.
      controller.waiting.value = true;
      await tester.pump();

      // Before the 250ms showDelay elapses, the loading overlay does not flash.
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

  testWidgets(
    'VisualizerSurface hides loading indicator and does not schedule animation '
    'frames when idle on Cover Wall (scenePath == null, waiting == false)',
    (tester) async {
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
        onVisibleChanged: (_, _) {},
      );
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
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
              ),
            ),
          ),
        ),
      );

      // Well past showDelay + fade duration, Cover Wall idle must not mount
      // the loading indicator or schedule rotating ticker frames.
      await tester.pump(const Duration(milliseconds: 600));
      await tester.pump();
      expect(controller.scenePath.value, isNull);
      expect(controller.waiting.value, isFalse);
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
      expect(find.text('Preparing visualizer...'), findsNothing);
      expect(tester.binding.hasScheduledFrame, isFalse);

      // Setting a non-CoverWall scenePath while no frame has arrived shows the
      // loading indicator cleanly.
      controller.scenePath.value = 'builtin:City Craft';
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);
    },
  );

  testWidgets(
    'VisualizerSurface stops status polling once idle on Cover Wall and '
    'restarts when a scene load begins',
    (tester) async {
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
        onVisibleChanged: (_, _) {},
      );

      var pollCalls = 0;
      var nextStatus = VisualizerStatusResponse(
        runtime: VisualizerRuntimeStatusNotRunningYet(),
        targetFps: 60,
        measuredFps: 0.0,
        presetPath: '',
        presetName: '',
        presetCount: 0,
        lastError: null,
        inputs: VisualizerInputs.none,
      );

      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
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
                debugFetchStatus: () async {
                  pollCalls += 1;
                  return nextStatus;
                },
              ),
            ),
          ),
        ),
      );

      // Wait for post-frame _start() and the first 250ms status poll.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(pollCalls, 1);

      // Subsequent ticks must NOT keep polling while idle on Cover Wall.
      await tester.pump(const Duration(seconds: 2));
      expect(pollCalls, 1);

      // Beginning a scene load (waiting = true) restarts status polling.
      nextStatus = VisualizerStatusResponse(
        runtime: const VisualizerRuntimeStatusRunning(
          adapter: 'test',
          transport: VisualizerTransport.flutterShader,
        ),
        targetFps: 60,
        measuredFps: 60.0,
        presetPath: 'builtin:City Craft',
        presetName: 'City Craft',
        presetCount: 1,
        lastError: null,
        inputs: VisualizerInputs.full,
      );
      controller.waiting.value = true;
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(pollCalls, 2);
      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(controller.waiting.value, isFalse);

      // Returning to NotRunningYet while no scene is waiting stops polling again.
      nextStatus = VisualizerStatusResponse(
        runtime: VisualizerRuntimeStatusNotRunningYet(),
        targetFps: 60,
        measuredFps: 0.0,
        presetPath: '',
        presetName: '',
        presetCount: 0,
        lastError: null,
        inputs: VisualizerInputs.none,
      );
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(pollCalls, 3);
      expect(controller.scenePath.value, isNull);

      await tester.pump(const Duration(seconds: 1));
      expect(pollCalls, 3);

      // A Cover Wall frame reaches the page before the status says so. The
      // scene stays the one the page knows until the next poll, not for good.
      VisualizerStatusResponse running(String path) => VisualizerStatusResponse(
        runtime: const VisualizerRuntimeStatusRunning(
          adapter: 'test',
          transport: VisualizerTransport.flutterShader,
        ),
        targetFps: 60,
        measuredFps: 60.0,
        presetPath: path,
        presetName: path,
        presetCount: 1,
        lastError: null,
        inputs: VisualizerInputs.full,
      );
      nextStatus = running('builtin:City Craft');
      controller.waiting.value = true;
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(scenes.sceneShowing, isTrue);
      expect(scenes.resumesScene, isTrue);

      nextStatus = running(kCoverWallScenePath);
      frameStream.add(
        RustSignalPack(
          _sampleCpuFrame('Cover Wall', 1, isCoverWall: true),
          Uint8List(0),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(controller.scenePath.value, kCoverWallScenePath);
      expect(scenes.sceneShowing, isFalse);
      expect(scenes.resumesScene, isFalse);
      final calls = pollCalls;
      await tester.pump(const Duration(seconds: 1));
      expect(pollCalls, calls);

      // The same when the page knows of no scene and waits for none.
      scenes.setLastScene('builtin:City Craft');
      controller.scenePath.value = null;
      frameStream.add(
        RustSignalPack(
          _sampleCpuFrame('Cover Wall', 2, isCoverWall: true),
          Uint8List(0),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pump();
      expect(controller.scenePath.value, kCoverWallScenePath);
      expect(scenes.resumesScene, isFalse);
    },
  );
}
