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
import 'package:rune/widgets/visualizer/engine/windows_shader_warmup_process.dart';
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

VisualizerFrameSignal _sampleFrame(String sceneName, int frameIndex) {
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
  testWidgets(
    'VisualizerLoadingIndicator renders gear SVG, updates progress caption, '
    'and respects reduced motion',
    (tester) async {
      final progress = ValueNotifier<ShaderWarmupProgress>(
        const ShaderWarmupProgress(),
      );
      addTearDown(progress.dispose);

      Future<void> pumpIndicator({required bool disableAnimations}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: MediaQuery(
              data: MediaQueryData(disableAnimations: disableAnimations),
              child: VisualizerLoadingIndicator(progress: progress),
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

      // Live warmup progress counts update the localized caption.
      progress.value = const ShaderWarmupProgress(
        running: true,
        completed: 3,
        total: 12,
        currentAsset: 'lib/shaders/visualizer/armillary.frag',
      );
      await tester.pump();
      expect(find.text('Preparing visualizer (3/12)...'), findsOneWidget);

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
    'VisualizerSurface shows loading indicator before first frame and '
    'dismisses it once a frame renders',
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
      final progress = ValueNotifier<ShaderWarmupProgress>(
        const ShaderWarmupProgress(running: true, completed: 4, total: 10),
      );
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
        progress.dispose();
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
                debugWarmupProgress: progress,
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
      expect(find.text('Preparing visualizer (4/10)...'), findsOneWidget);

      // Push real Armillary frames until the shader graph renders frame 1.
      await tester.runAsync(() async {
        for (var i = 1; i <= 60; i++) {
          frameStream.add(
            RustSignalPack(
              _sampleFrame('Armillary', i),
              Uint8List(0),
            ),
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
      final progress = ValueNotifier<ShaderWarmupProgress>(
        const ShaderWarmupProgress(),
      );
      addTearDown(progress.dispose);

      Future<void> pumpOverlay({required bool visible}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: VisualizerLoadingOverlay(
              visible: visible,
              progress: progress,
            ),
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
      final progress = ValueNotifier<ShaderWarmupProgress>(
        const ShaderWarmupProgress(),
      );
      addTearDown(progress.dispose);

      Future<void> pumpOverlay({required bool visible}) async {
        await tester.pumpWidget(
          FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: VisualizerLoadingOverlay(
              visible: visible,
              progress: progress,
            ),
          ),
        );
      }

      await pumpOverlay(visible: true);
      await tester.pump(const Duration(milliseconds: 249));
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);

      // At 250ms, the overlay mounts at opacity 0.0 and schedules fade-in.
      await tester.pump(const Duration(milliseconds: 1));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);
      expect(
        tester.widget<AnimatedOpacity>(find.byType(AnimatedOpacity)).opacity,
        0.0,
      );

      // Next frame starts fading in toward opacity 1.0.
      await tester.pump();
      expect(
        tester.widget<AnimatedOpacity>(find.byType(AnimatedOpacity)).opacity,
        1.0,
      );
      // First tick starts the fade-in ticker; second advances past 220ms to 1.0.
      await tester.pump(const Duration(milliseconds: 16));
      await tester.pump(const Duration(milliseconds: 250));
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);

      // Flipping visible to false fades out over 220ms and then unmounts.
      await pumpOverlay(visible: false);
      expect(find.byType(VisualizerLoadingIndicator), findsOneWidget);
      expect(
        tester.widget<AnimatedOpacity>(find.byType(AnimatedOpacity)).opacity,
        0.0,
      );

      // Let the fade-out animation complete and unmount (also verifies no
      // repeating tickers remain active after visible flips false).
      await tester.pumpAndSettle();
      expect(find.byType(VisualizerLoadingIndicator), findsNothing);
    },
  );
}
