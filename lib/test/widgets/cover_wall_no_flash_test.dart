import 'dart:async';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/main.dart' show cafeMode;
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/providers/router_path.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/providers/visualizer_lab.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/screens/cover_wall/widgets/cover_wall_layout.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/cover_wall_background/unified_cover_wall_gl_surface.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';
import 'package:rune/widgets/visualizer/visualizer_surface.dart';

class _MemorySceneStore implements VisualizerSceneStore {
  _MemorySceneStore({List<String>? order, List<String>? disabled})
    : _order = order,
      _disabled = disabled;

  List<String>? _order;
  List<String>? _disabled;

  @override
  Future<List<String>?> loadOrder() async => _order;

  @override
  Future<List<String>?> loadDisabled() async => _disabled;

  @override
  Future<void> save(List<String> order, List<String> disabled) async {
    _order = order;
    _disabled = disabled;
  }
}

VisualizerScene _scene(
  String path, {
  bool enabled = true,
  VisualizerSceneInputs inputs = VisualizerSceneInputs.spectrum,
}) => VisualizerScene(
  path: path,
  name: path,
  group: '',
  builtin: path.startsWith('builtin:'),
  enabled: enabled,
  inputs: inputs,
);

VisualizerPresetEntry _entry(
  String path, {
  VisualizerSceneInputs inputs = VisualizerSceneInputs.spectrum,
}) => VisualizerPresetEntry(
  path: path,
  name: path,
  group: '',
  builtin: path.startsWith('builtin:'),
  inputs: inputs,
);

VisualizerFrameSignal _sampleFrame(
  String sceneName, {
  bool isCoverWall = false,
}) => VisualizerFrameSignal(
  sceneName: sceneName,
  time: 1.0,
  dt: 0.016,
  songTime: 1.0,
  seed: 1,
  songSeed: 1,
  frameIndex: 1,
  firstFrame: true,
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

void main() {
  setUpAll(() {
    cafeMode = false;
  });

  const wall = kCoverWallScenePath;
  const armillary = 'builtin:Armillary';
  const meadow = 'builtin:Meadow';

  group('resolveExpectedResumeScene', () {
    test('returns first enabled non-wall scene when wall is disabled', () {
      final result = resolveExpectedResumeScene(
        scenes: [_scene(wall, enabled: false), _scene(armillary)],
        order: [wall, armillary],
        lastScene: null,
      );
      expect(result, armillary);
    });

    test('wraps past disabled cover wall when lastScene was cover wall', () {
      final result = resolveExpectedResumeScene(
        scenes: [_scene(wall, enabled: false), _scene(armillary), _scene(meadow)],
        order: [wall, armillary, meadow],
        lastScene: wall,
      );
      expect(result, armillary);
    });

    test('returns first enabled scene when reordered before cover wall', () {
      final result = resolveExpectedResumeScene(
        scenes: [_scene(armillary), _scene(wall)],
        order: [armillary, wall],
        lastScene: null,
      );
      expect(result, armillary);
    });

    test('returns cover wall when cover wall IS enabled and destination', () {
      expect(
        resolveExpectedResumeScene(
          scenes: [_scene(wall), _scene(armillary)],
          order: [wall, armillary],
          lastScene: null,
        ),
        wall,
      );
      expect(
        resolveExpectedResumeScene(
          scenes: [_scene(wall), _scene(armillary)],
          order: [wall, armillary],
          lastScene: wall,
        ),
        wall,
      );
    });

    test('falls back to lastScene when scenes list is empty', () {
      expect(
        resolveExpectedResumeScene(
          scenes: const [],
          order: const [],
          lastScene: armillary,
        ),
        armillary,
      );
      expect(
        resolveExpectedResumeScene(
          scenes: const [],
          order: const [],
          lastScene: wall,
        ),
        wall,
      );
    });

    test('spectrumOnly with enabled cover wall resumes cover wall', () {
      expect(
        resolveExpectedResumeScene(
          scenes: [_scene(wall), _scene(armillary)],
          order: [wall, armillary],
          lastScene: wall,
          inputs: VisualizerInputs.spectrumOnly,
        ),
        wall,
      );
      expect(
        resolveExpectedResumeScene(
          scenes: [_scene(wall), _scene(armillary)],
          order: [wall, armillary],
          lastScene: null,
          inputs: VisualizerInputs.spectrumOnly,
        ),
        wall,
      );
    });

    test('spectrumOnly with disabled cover wall resumes next spectrum scene', () {
      expect(
        resolveExpectedResumeScene(
          scenes: [
            _scene(wall, enabled: false),
            _scene(
              armillary,
              inputs: VisualizerSceneInputs.spectrumAndChart,
            ),
            _scene(meadow, inputs: VisualizerSceneInputs.spectrum),
          ],
          order: [wall, armillary, meadow],
          lastScene: wall,
          inputs: VisualizerInputs.spectrumOnly,
        ),
        meadow,
      );
    });

    test('deleted lastScene absent from scenes starts at index 0 like Rust after()', () {
      // `builtin:Deleted` sits between `armillary` and `meadow` in `order`,
      // but is absent from `scenes`, so Rust's `ordered().position()` returns
      // None and `after()` starts from index 0 (`armillary`), NOT `meadow`.
      final result = resolveExpectedResumeScene(
        scenes: [_scene(armillary), _scene(meadow)],
        order: [armillary, 'builtin:Deleted', meadow],
        lastScene: 'builtin:Deleted',
        inputs: VisualizerInputs.full,
      );
      expect(result, armillary);
    });

    test('matches Rust PresetList::resume when every scene is disabled', () {
      final allDisabled = [
        _scene(wall, enabled: false),
        _scene(armillary, enabled: false),
        _scene(meadow, enabled: false),
      ];
      // Rust's `PresetList::is_enabled()` returns true for every scene when
      // all scenes are disabled (`enabled().next().is_none()`), so `lastScene`
      // is kept if it is present and supported.
      expect(
        resolveExpectedResumeScene(
          scenes: allDisabled,
          order: [meadow, wall, armillary],
          lastScene: armillary,
        ),
        armillary,
      );
      // With lastScene == null, the first ordered scene is returned because
      // `is_enabled()` treats every scene as enabled when all are disabled.
      expect(
        resolveExpectedResumeScene(
          scenes: allDisabled,
          order: [meadow, wall, armillary],
          lastScene: null,
        ),
        meadow,
      );
      // Missing lastScene starts at index 0 (meadow).
      expect(
        resolveExpectedResumeScene(
          scenes: allDisabled,
          order: [meadow, wall, armillary],
          lastScene: 'builtin:Missing',
        ),
        meadow,
      );
    });
  });

  group('VisualizerScenesProvider loading and resume state', () {
    test('isLoading stays true until both scene list and GPU probe finish', () async {
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final provider = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      addTearDown(() async {
        await scenesChanged.close();
        await inputsChanged.close();
        provider.dispose();
      });

      expect(provider.isLoading, isTrue);

      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);
      // Scenes loaded, GPU probe still pending.
      expect(provider.isLoading, isTrue);

      provider.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
      );
      expect(provider.isLoading, isFalse);
      expect(provider.showVisualizer, isTrue);
      // Cover wall is disabled, so destination is Armillary.
      expect(provider.resumesScene, isTrue);
    });

    test('isLoading is false immediately once Cover Wall is known destination', () async {
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final provider = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: []),
        sendScenes: (_) {},
      );
      addTearDown(() async {
        await scenesChanged.close();
        await inputsChanged.close();
        provider.dispose();
      });

      // With full inputs and Cover Wall enabled as first entry, expected
      // destination is Cover Wall — do not wait on GPU probe.
      inputsChanged.add(
        const VisualizerInputsChanged(inputs: VisualizerInputs.full),
      );
      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);

      expect(provider.expectedResumeScene, wall);
      expect(provider.isLoading, isFalse);
    });

    test('isLoading is false when only Cover Wall is enabled or GPU unsupported', () async {
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final provider = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [armillary]),
        sendScenes: (_) {},
      );
      addTearDown(() async {
        await scenesChanged.close();
        await inputsChanged.close();
        provider.dispose();
      });

      inputsChanged.add(
        const VisualizerInputsChanged(inputs: VisualizerInputs.full),
      );
      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);

      expect(provider.showVisualizer, isFalse);
      expect(provider.isLoading, isFalse);

      // Even if a non-wall scene were enabled, unsupported GPU ends loading.
      provider.setEnabled(armillary, true);
      provider.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportUnsupported(problem: 'no gpu'),
          inputs: VisualizerInputs.full,
        ),
      );
      expect(provider.isLoading, isFalse);
      expect(provider.showVisualizer, isFalse);
    });

    test('isLoading respects prefsLoaded, disabled Cover Wall, and initialRefreshTimedOut', () async {
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final provider = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      addTearDown(() async {
        await scenesChanged.close();
        await inputsChanged.close();
        provider.dispose();
      });

      // Before prefs load, stay loading.
      expect(provider.isLoading, isTrue);

      // With prefs loaded, lastScene null, and Cover Wall NOT disabled, stop loading.
      provider.setLoadingStateForTest(
        prefsLoaded: true,
        clearLastScene: true,
        disabled: const {},
      );
      expect(provider.isLoading, isFalse);

      // If Cover Wall IS disabled, stay loading until list arrives or refresh times out.
      provider.setLoadingStateForTest(
        prefsLoaded: true,
        lastScene: wall,
        disabled: const {wall},
      );
      expect(provider.isLoading, isTrue);

      // If lastScene is non-wall, stay loading during initial refresh.
      provider.setLoadingStateForTest(
        prefsLoaded: true,
        lastScene: armillary,
        disabled: const {},
      );
      expect(provider.isLoading, isTrue);

      // Clearing lastScene back to null with Cover Wall enabled stops loading.
      provider.setLoadingStateForTest(
        clearLastScene: true,
        disabled: const {},
      );
      expect(provider.isLoading, isFalse);

      // Restore non-wall lastScene to verify initialRefreshTimedOut releases loading.
      provider.setLoadingStateForTest(
        lastScene: armillary,
        disabled: const {},
      );
      expect(provider.isLoading, isTrue);

      // Once initial refresh times out (no library open yet), release loading
      // so the page never stays blank indefinitely.
      provider.setLoadingStateForTest(initialRefreshTimedOut: true);
      expect(provider.isLoading, isFalse);

      // When the scene list finally arrives, _initialRefreshTimedOut is cleared
      // and normal loaded+gpu gating takes over.
      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);
      expect(provider.loaded, isTrue);
    });
  });

  group('CoverWallLayout wall-vs-visualizer decision path', () {
    Widget buildRealCoverWallLayout(
      VisualizerScenesProvider scenes,
      VisualizerTierProvider tier,
      ResponsiveProvider responsive,
      VisualizerLabProvider lab,
      PlaybackStatusProvider status,
      RouterPathProvider router,
    ) => MultiProvider(
      providers: [
        ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
        ChangeNotifierProvider<RouterPathProvider>.value(value: router),
        ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
        ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
        ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
        ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
      ],
      child: FluentApp(
        locale: const Locale('en'),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: RevealEffectContext(
          child: SizedBox(
            width: 800,
            height: 600,
            child: CoverWallLayout(
              visualizerBuilder: (controller) => VisualizerSurface(
                controller: controller,
                debugFrameStream:
                    const Stream<RustSignalPack<VisualizerFrameSignal>>.empty(),
                debugSendSignal: (_) {},
                debugRefreshScenes: () async {},
              ),
            ),
          ),
        ),
      ),
    );

    testWidgets('hides Cover Wall while resuming non-wall scene then shows visualizer', (tester) async {
      VisualizerVisibilityCoordinator.debugSendVisible = (_, _) {};
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final scenes = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final screenSize = ScreenSizeProvider(null, false);
      final responsive = ResponsiveProvider(screenSize);
      final lab = VisualizerLabProvider();
      final status = PlaybackStatusProvider();
      final router = RouterPathProvider();
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        VisualizerVisibilityCoordinator.debugSendVisible = null;
        await scenesChanged.close();
        await inputsChanged.close();
        scenes.dispose();
        tier.dispose();
        responsive.dispose();
        screenSize.dispose();
        lab.dispose();
        status.dispose();
        router.dispose();
      });

      await tester.pumpWidget(
        buildRealCoverWallLayout(scenes, tier, responsive, lab, status, router),
      );
      // While isLoading is true and showVisualizer is false, neither the Cover
      // Wall surface nor the VisualizerSurface is mounted (no flash).
      expect(find.byType(UnifiedCoverWallGlSurface), findsNothing);
      expect(find.byType(VisualizerSurface), findsNothing);

      inputsChanged.add(
        const VisualizerInputsChanged(inputs: VisualizerInputs.full),
      );
      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      // Still awaiting GPU probe while non-wall scene is destination.
      expect(find.byType(UnifiedCoverWallGlSurface), findsNothing);
      expect(find.byType(VisualizerSurface), findsNothing);

      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
      );
      await tester.pump();
      expect(find.byType(VisualizerSurface), findsOneWidget);
      expect(find.byType(UnifiedCoverWallGlSurface), findsNothing);
    });

    testWidgets('shows Cover Wall when it is the destination or GPU unsupported', (tester) async {
      VisualizerVisibilityCoordinator.debugSendVisible = (_, _) {};
      final scenesChanged =
          StreamController<VisualizerScenesChanged>.broadcast();
      final inputsChanged =
          StreamController<VisualizerInputsChanged>.broadcast();
      final scenes = VisualizerScenesProvider.listening(
        scenesChanged: scenesChanged.stream,
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: []),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final screenSize = ScreenSizeProvider(null, false);
      final responsive = ResponsiveProvider(screenSize);
      final lab = VisualizerLabProvider();
      final status = PlaybackStatusProvider();
      final router = RouterPathProvider();
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pump();
        VisualizerVisibilityCoordinator.debugSendVisible = null;
        await scenesChanged.close();
        await inputsChanged.close();
        scenes.dispose();
        tier.dispose();
        responsive.dispose();
        screenSize.dispose();
        lab.dispose();
        status.dispose();
        router.dispose();
      });

      await tester.pumpWidget(
        buildRealCoverWallLayout(scenes, tier, responsive, lab, status, router),
      );
      inputsChanged.add(
        const VisualizerInputsChanged(inputs: VisualizerInputs.full),
      );
      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      expect(find.byType(UnifiedCoverWallGlSurface), findsOneWidget);
      expect(find.byType(VisualizerSurface), findsNothing);

      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportUnsupported(problem: 'no gpu'),
          inputs: VisualizerInputs.full,
        ),
      );
      await tester.pump();
      expect(find.byType(UnifiedCoverWallGlSurface), findsOneWidget);
      expect(find.byType(VisualizerSurface), findsNothing);
    });
  });

  testWidgets(
    'non-cover-wall frame updates scenePath and stops wait timer before timeout',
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
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final visibility = VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (_, _) {},
      );

      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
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

      // Cover wall is disabled, so the surface starts in waiting state.
      expect(controller.waiting.value, isTrue);
      expect(controller.scenePath.value, isNull);

      // Push a non-cover-wall frame before any status poll answers.
      frameStream.add(
        RustSignalPack(_sampleFrame('City Craft'), Uint8List(0)),
      );
      await tester.pump();

      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(controller.waiting.value, isFalse);

      // Advancing past waitLimit must NOT revert to Cover Wall fallback.
      await tester.pump(VisualizerController.waitLimit + const Duration(seconds: 1));
      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(controller.waiting.value, isFalse);
    },
  );

  testWidgets(
    'stale in-flight status poll returning empty path does not clobber frame-confirmed scene',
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
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final visibility = VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (_, _) {},
      );
      final stalePoll = Completer<VisualizerStatusResponse>();
      var pollCount = 0;

      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
      );

      addTearDown(() async {
        if (!stalePoll.isCompleted) {
          stalePoll.complete(
            const VisualizerStatusResponse(
              runtime: VisualizerRuntimeStatusNotRunningYet(),
              presetPath: '',
              presetName: '',
              presetCount: 0,
              targetFps: 60,
              measuredFps: 0,
              inputs: VisualizerInputs.full,
            ),
          );
        }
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
                debugFetchStatus: () {
                  pollCount += 1;
                  if (pollCount == 1) return stalePoll.future;
                  return Future.value(
                    const VisualizerStatusResponse(
                      runtime: VisualizerRuntimeStatusRunning(
                        adapter: 'test',
                        transport: VisualizerTransport.flutterShader,
                      ),
                      presetPath: 'builtin:City Craft',
                      presetName: 'City Craft',
                      presetCount: 2,
                      targetFps: 60,
                      measuredFps: 60,
                      inputs: VisualizerInputs.full,
                    ),
                  );
                },
              ),
            ),
          ),
        ),
      );

      // Kick off the first status poll so it is in flight before the frame arrives.
      await tester.pump(const Duration(milliseconds: 300));
      expect(pollCount, greaterThanOrEqualTo(1));

      // Frame confirms City Craft while poll #1 is still in flight.
      frameStream.add(
        RustSignalPack(_sampleFrame('City Craft'), Uint8List(0)),
      );
      await tester.pump();
      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(controller.waiting.value, isFalse);

      // Now stale poll #1 completes with empty path (NotRunningYet).
      stalePoll.complete(
        const VisualizerStatusResponse(
          runtime: VisualizerRuntimeStatusNotRunningYet(),
          presetPath: '',
          presetName: '',
          presetCount: 0,
          targetFps: 60,
          measuredFps: 0,
          inputs: VisualizerInputs.full,
        ),
      );
      await tester.pump();
      await tester.pump();

      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(controller.waiting.value, isFalse);
    },
  );

  testWidgets(
    'stale non-cover-wall frame does not overwrite kCoverWallScenePath',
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
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final visibility = VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (_, _) {},
      );

      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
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
                debugFetchStatus: () async => const VisualizerStatusResponse(
                  runtime: VisualizerRuntimeStatusRunning(
                    adapter: 'test',
                    transport: VisualizerTransport.flutterShader,
                  ),
                  presetPath: kCoverWallScenePath,
                  presetName: 'Cover Wall',
                  presetCount: 2,
                  targetFps: 60,
                  measuredFps: 60,
                  inputs: VisualizerInputs.full,
                ),
              ),
            ),
          ),
        ),
      );

      // Start on a non-wall scene, then status poll switches to Cover Wall.
      frameStream.add(
        RustSignalPack(_sampleFrame('City Craft'), Uint8List(0)),
      );
      await tester.pump();
      expect(controller.scenePath.value, 'builtin:City Craft');

      await tester.pump(const Duration(milliseconds: 300));
      expect(controller.scenePath.value, kCoverWallScenePath);

      // Stale in-flight frame from the previous scene arrives.
      frameStream.add(
        RustSignalPack(_sampleFrame('City Craft'), Uint8List(0)),
      );
      await tester.pump();

      expect(controller.scenePath.value, kCoverWallScenePath);
    },
  );

  testWidgets(
    '_pollStatus replays matching _missedFrame and discards mismatched stale _missedFrame',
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
        inputsChanged: inputsChanged.stream,
        store: _MemorySceneStore(order: [wall, armillary], disabled: [wall]),
        sendScenes: (_) {},
      );
      final tier = VisualizerTierProvider(autoLoad: false);
      final visibility = VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (_, _) {},
      );
      var polledPath = kCoverWallScenePath;
      var polledName = 'Cover Wall';

      scenesChanged.add(
        VisualizerScenesChanged(presets: [_entry(wall), _entry(armillary)]),
      );
      await tester.pump();
      scenes.applySupport(
        const VisualizerSupportResponse(
          support: VisualizerSupportSupported(adapter: 'test'),
          inputs: VisualizerInputs.full,
        ),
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
                debugFetchStatus: () async => VisualizerStatusResponse(
                  runtime: const VisualizerRuntimeStatusRunning(
                    adapter: 'test',
                    transport: VisualizerTransport.flutterShader,
                  ),
                  presetPath: polledPath,
                  presetName: polledName,
                  presetCount: 2,
                  targetFps: 60,
                  measuredFps: 60,
                  inputs: VisualizerInputs.full,
                ),
              ),
            ),
          ),
        ),
      );

      // Move to Cover Wall idle state.
      controller.scenePath.value = kCoverWallScenePath;
      controller.stopWaiting();
      await tester.pump();

      // 1) Mismatched stale frame: Armillary frame arrives while on Cover Wall,
      // then status poll reports City Craft. Stale Armillary frame must be discarded.
      frameStream.add(
        RustSignalPack(_sampleFrame('Armillary'), Uint8List(0)),
      );
      await tester.pump();
      expect(controller.scenePath.value, kCoverWallScenePath);

      polledPath = 'builtin:City Craft';
      polledName = 'City Craft';
      await tester.pump(const Duration(milliseconds: 300));
      expect(controller.scenePath.value, 'builtin:City Craft');
      expect(find.byKey(const ValueKey('visualizer_native_gl')), findsNothing);

      // 2) Return to Cover Wall, then send a matching Armillary frame and have
      // status poll confirm builtin:Armillary. Missed frame must be replayed.
      polledPath = kCoverWallScenePath;
      polledName = 'Cover Wall';
      await tester.pump(const Duration(milliseconds: 300));
      expect(controller.scenePath.value, kCoverWallScenePath);

      frameStream.add(
        RustSignalPack(_sampleFrame('Armillary'), Uint8List(0)),
      );
      await tester.pump();
      expect(controller.scenePath.value, kCoverWallScenePath);

      polledPath = 'builtin:Armillary';
      polledName = 'Armillary';
      await tester.pump(const Duration(milliseconds: 300));
      expect(controller.scenePath.value, 'builtin:Armillary');
      expect(find.byKey(const ValueKey('visualizer_native_gl')), findsOneWidget);
    },
  );
}
