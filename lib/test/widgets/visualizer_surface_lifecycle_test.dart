import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../l10n/app_localizations.dart';
import '../../main.dart';
import '../../providers/crash.dart';
import '../../providers/library_open_state.dart';
import '../../providers/linux_custom_window_controls.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_lab.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/playback_controller/fft_visualize.dart';
import '../../widgets/router/rune_router_frame_implementation.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_surface.dart';

class _OpenLibrary extends ChangeNotifier implements LibraryOpenStateProvider {
  _OpenLibrary({bool remoteControl = false}) : _remoteControl = remoteControl;

  bool _open = true;
  bool _remoteControl;

  @override
  bool get hasOpenLibrary => _open;

  @override
  bool get isRemoteControl => _open && _remoteControl;

  /// A library of another kind takes the place of the open one: one that
  /// controls another device, or one that plays on this device.
  void switchTo({required bool remoteControl}) {
    _remoteControl = remoteControl;
    notifyListeners();
  }

  @override
  bool get isOpeningAtStartup => false;

  /// The library closes, as when the device it controls is lost.
  void close() {
    _open = false;
    notifyListeners();
  }

  /// A library is open again, or another one took the place of the open one
  /// without it being closed first.
  void open() {
    _open = true;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Status extends ChangeNotifier implements PlaybackStatusProvider {
  @override
  final playbackStatus = PlaybackStatusState()..state = PlaybackState.paused;

  @override
  bool get notReady => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool get overlayOpen => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _WindowControls extends ChangeNotifier
    implements LinuxCustomWindowControlsProvider {
  @override
  bool get enabled => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

VisualizerScene _scene(String name, VisualizerSceneInputs inputs) =>
    VisualizerScene(
      path: name == 'Cover Wall' ? kCoverWallScenePath : 'builtin:$name',
      name: name,
      group: '',
      builtin: true,
      enabled: true,
      inputs: inputs,
    );

/// The scenes as a library that plays on this device has them: the wall, a
/// scene the spectrum alone feeds and one that needs the chart as well.
VisualizerScenesProvider _scenes() =>
    VisualizerScenesProvider.forTest(
        scenes: [
          _scene('Cover Wall', VisualizerSceneInputs.spectrum),
          _scene('Validation', VisualizerSceneInputs.spectrum),
          _scene('Meadow', VisualizerSceneInputs.spectrumAndChart),
        ],
      )
      ..setInputs(VisualizerInputs.full);

/// Stands in for the cover wall page, which mounts its [VisualizerSurface]
/// while `VisualizerScenesProvider.showVisualizer` holds and for no other
/// reason (see `CoverWallLayout.build`).
class _Page extends StatelessWidget {
  const _Page({
    required this.controller,
    required this.sent,
    required this.fft,
  });

  final VisualizerController controller;
  final List<Object> sent;
  final FFTVisualizerRegistry fft;

  @override
  Widget build(BuildContext context) {
    final showVisualizer = context.select<VisualizerScenesProvider, bool>(
      (p) => p.showVisualizer,
    );
    if (!showVisualizer) return const SizedBox.expand();
    return VisualizerSurface(
      controller: controller,
      debugFrameStream:
          const Stream<RustSignalPack<VisualizerFrameSignal>>.empty(),
      debugVisibilityCoordinator: VisualizerVisibilityCoordinator.forTesting(
        onVisibleChanged: (_) {},
      ),
      debugSendSignal: sent.add,
      debugFftRegistry: fft,
    );
  }
}

int _starts(List<Object> sent) =>
    sent.whereType<StartVisualizerRequest>().length;

int _stops(List<Object> sent) => sent.whereType<StopVisualizerRequest>().length;

void main() {
  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    await SettingsManager().setValue<String>(kBandingSfxKey, 'mute');
  });

  group('the visualizer surface of the cover wall page across a change of '
      'the library or the player', () {
    late _OpenLibrary library;
    late VisualizerScenesProvider scenes;
    late List<Object> sent;

    /// The page inside the frame of the open library, as the app shows it.
    Future<void> pumpPage(WidgetTester tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.windows;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      disableBrandingAnimation = true;
      cafeMode = false;
      $router.update('/cover_wall', null);
      addTearDown(() => $router.update('/library', null));
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(800, 320);
      addTearDown(tester.view.reset);

      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      final crash = CrashProvider();
      final status = _Status();
      final lab = _Lab();
      final windowControls = _WindowControls();
      final tier = VisualizerTierProvider(autoLoad: false);
      final controller = VisualizerController();
      library = _OpenLibrary();
      scenes = _scenes();
      sent = [];
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox());
        await tester.pump(const Duration(seconds: 2));
        controller.dispose();
        sizes.dispose();
        responsive.dispose();
        crash.dispose();
        status.dispose();
        lab.dispose();
        windowControls.dispose();
        tier.dispose();
        library.dispose();
        scenes.dispose();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: sizes),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: crash),
            ChangeNotifierProvider.value(value: $router),
            ChangeNotifierProvider<LibraryOpenStateProvider>.value(
              value: library,
            ),
            ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenes,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
            ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
            ChangeNotifierProvider<LinuxCustomWindowControlsProvider>.value(
              value: windowControls,
            ),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: RevealEffectContext(
              child: RuneRouterFrameImplementation(
                child: _Page(
                  controller: controller,
                  sent: sent,
                  fft: FFTVisualizerRegistry.forTesting(
                    onEnabledChanged: (_) {},
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }

    State<VisualizerSurface> surface(WidgetTester tester) =>
        tester.state(find.byType(VisualizerSurface));

    testWidgets('a library that closes takes the surface down, which stops '
        'the visualizer, and the next one starts it anew', (tester) async {
      await pumpPage(tester);
      final first = surface(tester);
      expect(_starts(sent), 1);
      expect(_stops(sent), 0);

      library.close();
      await tester.pump();
      expect(find.byType(VisualizerSurface), findsNothing);
      expect(_stops(sent), 1);

      library.open();
      await tester.pump();
      await tester.pump();
      expect(surface(tester), isNot(same(first)));
      expect(_starts(sent), 2);
      expect(_stops(sent), 1);
    });

    testWidgets('a library that takes the place of the open one without a '
        'close in between leaves the surface mounted', (tester) async {
      await pumpPage(tester);
      final first = surface(tester);

      library.open();
      await tester.pump();
      await tester.pump();
      expect(surface(tester), same(first));
      expect(_starts(sent), 1);
      expect(_stops(sent), 0);
    });

    testWidgets('a player of another kind that still feeds a checked scene '
        'leaves the surface mounted, and one that feeds none takes it down', (
      tester,
    ) async {
      await pumpPage(tester);
      final first = surface(tester);
      expect(_starts(sent), 1);

      // The library stays open while what plays changes kind. The page hears
      // of it only through what the new source can feed.
      scenes.setInputs(VisualizerInputs.spectrumOnly);
      await tester.pump();
      await tester.pump();
      expect(surface(tester), same(first));
      expect(_starts(sent), 1);
      expect(_stops(sent), 0);

      scenes.setInputs(VisualizerInputs.none);
      await tester.pump();
      expect(find.byType(VisualizerSurface), findsNothing);
      expect(_stops(sent), 1);

      scenes.setInputs(VisualizerInputs.full);
      await tester.pump();
      await tester.pump();
      expect(surface(tester), isNot(same(first)));
      expect(_starts(sent), 2);
      expect(_stops(sent), 1);
    });
  });

  group('the visualizer surface as a consumer of the spectrum, which it is '
      'while the app controls another device', () {
    late VisualizerScenesProvider scenes;
    late VisualizerTierProvider tier;
    late VisualizerController controller;
    late _OpenLibrary library;

    setUp(() {
      library = _OpenLibrary(remoteControl: true);
      scenes = _scenes();
      tier = VisualizerTierProvider(autoLoad: false);
      controller = VisualizerController();
    });

    Future<void> pump(
      WidgetTester tester,
      FFTVisualizerRegistry registry, {
      required bool surface,
    }) async {
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<LibraryOpenStateProvider>.value(
              value: library,
            ),
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenes,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
          ],
          child: FluentApp(
            home: surface
                ? _Page(controller: controller, sent: [], fft: registry)
                : const SizedBox.expand(),
          ),
        ),
      );
      await tester.pump();
    }

    Future<void> finish(WidgetTester tester) async {
      await tester.pumpWidget(const SizedBox());
      await tester.pump();
      controller.dispose();
      scenes.dispose();
      tier.dispose();
      library.dispose();
    }

    testWidgets('the visualizer of what plays on this device asks for no '
        'spectrum, shown or gone', (tester) async {
      library.switchTo(remoteControl: false);
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      await pump(tester, registry, surface: true);
      expect(find.byType(VisualizerSurface), findsOneWidget);
      expect(sent, isEmpty);
      expect(registry.shouldCalculateFFT, isFalse);

      await pump(tester, registry, surface: false);
      expect(sent, isEmpty);

      await finish(tester);
    });

    testWidgets('the bars of what plays on this device switch the spectrum '
        'off when they go away, whatever the visualizer shows', (tester) async {
      library.switchTo(remoteControl: false);
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      await pump(tester, registry, surface: true);
      expect(sent, [true]);

      registry.unregister(bars);
      expect(sent, [true, false]);

      await finish(tester);
    });

    testWidgets('the visualizer follows the open library while it is shown: '
        'it asks for the spectrum once the app controls another device, and '
        'no longer once it does not', (tester) async {
      library.switchTo(remoteControl: false);
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      await pump(tester, registry, surface: true);
      final shown = tester.state(find.byType(VisualizerSurface));
      expect(sent, isEmpty);

      library.switchTo(remoteControl: true);
      expect(sent, [true]);
      // The library tells of every change of its records.
      library.switchTo(remoteControl: true);
      expect(sent, [true]);

      library.switchTo(remoteControl: false);
      expect(sent, [true, false]);

      library.switchTo(remoteControl: true);
      expect(sent, [true, false, true]);
      await tester.pump();
      expect(tester.state(find.byType(VisualizerSurface)), same(shown));

      await pump(tester, registry, surface: false);
      expect(sent, [true, false, true, false]);
      // Gone, it no longer follows.
      library.switchTo(remoteControl: false);
      library.switchTo(remoteControl: true);
      expect(sent, [true, false, true, false]);

      await finish(tester);
    });

    testWidgets('the visualizer that no longer needs the spectrum leaves it '
        'on for the bars', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      await pump(tester, registry, surface: true);

      library.switchTo(remoteControl: false);
      expect(sent, [true]);
      registry.unregister(bars);
      expect(sent, [true, false]);

      await finish(tester);
    });

    testWidgets('the visualizer in a tree without an open library asks for '
        'no spectrum', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenes,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
          ],
          child: FluentApp(
            home: _Page(controller: controller, sent: [], fft: registry),
          ),
        ),
      );
      await tester.pump();
      expect(find.byType(VisualizerSurface), findsOneWidget);
      expect(sent, isEmpty);

      await finish(tester);
    });

    testWidgets('the bars that go away while the visualizer is shown do not '
        'switch the spectrum off', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      await pump(tester, registry, surface: true);
      expect(sent, [true]);

      registry.unregister(bars);
      expect(sent, [true]);
      expect(registry.shouldCalculateFFT, isTrue);

      await finish(tester);
    });

    testWidgets('the visualizer that goes away with no bars switches the '
        'spectrum off', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      await pump(tester, registry, surface: true);
      expect(sent, [true]);

      await pump(tester, registry, surface: false);
      expect(sent, [true, false]);

      await finish(tester);
    });

    testWidgets('the bars and the visualizer both going away switch the '
        'spectrum off once', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      await pump(tester, registry, surface: true);

      await pump(tester, registry, surface: false);
      expect(sent, [true]);
      registry.unregister(bars);
      expect(sent, [true, false]);

      await finish(tester);
    });

    testWidgets('the visualizer that is shown after the bars switched the '
        'spectrum off switches it on again', (tester) async {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      registry.unregister(bars);
      expect(sent, [true, false]);

      await pump(tester, registry, surface: true);
      expect(sent, [true, false, true]);

      await finish(tester);
    });

    test('the bars alone switch the spectrum as before', () {
      final sent = <bool>[];
      final registry = FFTVisualizerRegistry.forTesting(
        onEnabledChanged: sent.add,
      );
      final bars = Object();
      registry.register(bars);
      registry.setWindowVisibility(false);
      registry.setWindowVisibility(true);
      registry.unregister(bars);
      expect(sent, [true, false, true, false]);
    });
  });
}
