import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../main.dart';
import '../../providers/crash.dart';
import '../../providers/full_screen.dart';
import '../../providers/library_open_state.dart';
import '../../providers/linux_custom_window_controls.dart';
import '../../providers/playback_controller.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/renderer_attachment.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_lab.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/volume.dart';
import '../../utils/playing_item.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/navigation_bar/navigation_bar.dart';
import '../../widgets/playback_controller/controller_buttons.dart';
import '../../widgets/playback_controller/fft_visualize.dart';
import '../../widgets/playback_controller/now_playing.dart';
import '../../widgets/playback_controller/playback_controller.dart';
import '../../widgets/router/rune_router_frame_implementation.dart';
import '../../widgets/visualizer/visualizer_dark_theme.dart';

const _coverWall = '/cover_wall';
const _cosmos = '/history/cosmos';

void main() {
  setUpAll(() {
    SettingsManager.useInMemoryForTesting();
    disableBrandingAnimation = true;
    cafeMode = false;
    // The registry tells the hub only of changes. There is no hub library in a
    // test, so its first message fails here instead of in the first test, and
    // the hidden window leaves nothing more to tell.
    try {
      FFTVisualizerRegistry().setWindowVisibility(false);
    } on ArgumentError catch (error) {
      debugPrint('No hub library: ${error.message}');
    }
  });

  for (final (name, app, path, scene, controls) in [
    ('over a scene', Brightness.light, _coverWall, true, Brightness.dark),
    (
      'over the plain wall',
      Brightness.light,
      _coverWall,
      false,
      Brightness.light,
    ),
    ('off the cover wall', Brightness.light, '/library', true, Brightness.light),
    ('over the Cosmos', Brightness.light, _cosmos, false, Brightness.dark),
    (
      'in a dark app over a scene',
      Brightness.dark,
      _coverWall,
      true,
      Brightness.dark,
    ),
    (
      'in a dark app elsewhere',
      Brightness.dark,
      '/lyrics',
      false,
      Brightness.dark,
    ),
  ]) {
    testWidgets('the controls $name are ${controls.name}', (tester) async {
      await _pumpFrame(tester, path: path, scene: scene, brightness: app);

      expect(_brightnessOf<ControllerButtons>(tester), controls);
      expect(_brightnessOf<NowPlaying>(tester), controls);
      await _unmount(tester);
    });
  }

  testWidgets('the controls over the lyrics are dark only if a scene may show '
      'there', (tester) async {
    final frame = await _pumpFrame(tester, path: '/lyrics', scene: true);
    // The scene of the cover wall goes a little after its page.
    expect(_brightnessOf<ControllerButtons>(tester), Brightness.light);

    frame.scenes.setBehindLyrics(true);
    await tester.pump(const Duration(milliseconds: 16));
    await tester.pump(const Duration(seconds: 1));
    expect(_brightnessOf<ControllerButtons>(tester), Brightness.dark);
    await _unmount(tester);
  });

  testWidgets('the controls follow the scene and the page with their state', (
    tester,
  ) async {
    final frame = await _pumpFrame(tester, path: _coverWall, scene: false);
    final state = tester.state(find.byType(PlaybackController));

    Future<void> expectControls(Brightness brightness) async {
      // Longer than the frame keeps the order of a page it just left.
      await tester.pump(const Duration(milliseconds: 16));
      await tester.pump(const Duration(seconds: 1));
      expect(_brightnessOf<ControllerButtons>(tester), brightness);
      expect(tester.state(find.byType(PlaybackController)), same(state));
    }

    frame.scenes.show(true);
    await expectControls(Brightness.dark);
    frame.scenes.show(false);
    await expectControls(Brightness.light);
    $router.update(_cosmos, null);
    await expectControls(Brightness.dark);
    $router.update('/library', null);
    await expectControls(Brightness.light);
    $router.update(_coverWall, null);
    await expectControls(Brightness.light);
    frame.scenes.show(true);
    await expectControls(Brightness.dark);
    $router.update(_cosmos, null);
    await expectControls(Brightness.dark);
    $router.update('/library', null);
    await expectControls(Brightness.light);
    await _unmount(tester);
  });

  testWidgets('the search button is dark over a scene and over the Cosmos', (
    tester,
  ) async {
    final frame = await _pumpFrame(tester, path: _coverWall, scene: false);
    final search = find.byIcon(Symbols.search);
    Brightness brightness() =>
        FluentTheme.of(tester.element(search)).brightness;

    expect(brightness(), Brightness.light);
    frame.scenes.show(true);
    await tester.pump();
    expect(brightness(), Brightness.dark);
    frame.scenes.show(false);
    await tester.pump();
    expect(brightness(), Brightness.light);
    $router.update(_cosmos, null);
    await tester.pump();
    expect(brightness(), Brightness.dark);
    await _unmount(tester);
  });

  testWidgets('a scene drops the snapshots of the light chrome once', (
    tester,
  ) async {
    final frame = await _pumpFrame(
      tester,
      path: _coverWall,
      scene: false,
      playback: PlaybackState.playing,
    );
    final snapshots = {
      for (final chrome in [ControllerButtons, NavigationBar])
        chrome: tester
            .widget<SnapshotWidget>(
              find
                  .ancestor(
                    of: find.byType(chrome),
                    matching: find.byType(SnapshotWidget),
                  )
                  .first,
            )
            .controller,
    };
    final changes = {for (final chrome in snapshots.keys) chrome: 0};
    for (final MapEntry(key: chrome, value: snapshot) in snapshots.entries) {
      expect(snapshot.allowSnapshotting, isTrue, reason: '$chrome');
      snapshot.addListener(() => changes[chrome] = changes[chrome]! + 1);
    }

    frame.scenes.show(true);
    await tester.pump();
    for (final MapEntry(key: chrome, value: snapshot) in snapshots.entries) {
      expect(snapshot.allowSnapshotting, isFalse, reason: '$chrome');
    }

    await tester.pump(const Duration(seconds: 1));
    frame.crash.changed();
    await tester.pump(const Duration(seconds: 1));
    for (final MapEntry(key: chrome, value: snapshot) in snapshots.entries) {
      expect(snapshot.allowSnapshotting, isTrue, reason: '$chrome');
      // Dropped and taken again, and left alone by the frame's rebuild.
      expect(changes[chrome], 2, reason: '$chrome');
    }
    await _unmount(tester);
  });

  for (final (name, path, scene) in [
    ('over a scene', _coverWall, true),
    ('over the Cosmos', _cosmos, false),
  ]) {
    testWidgets('a rebuild of the frame leaves the dark controls $name alone', (
      tester,
    ) async {
      final frame = await _pumpFrame(tester, path: path, scene: scene);

      final rebuilt = await _rebuiltControls(tester, frame.crash.changed);

      expect(rebuilt.frame, 1);
      expect(rebuilt.controls, isEmpty);
      expect(_brightnessOf<ControllerButtons>(tester), Brightness.dark);
      await _unmount(tester);
    });
  }

  testWidgets('a scene that appears rebuilds each control at most once', (
    tester,
  ) async {
    final frame = await _pumpFrame(tester, path: _coverWall, scene: false);

    final rebuilt = await _rebuiltControls(
      tester,
      () => frame.scenes.show(true),
    );

    expect(rebuilt.frame, 0);
    expect(rebuilt.controls.values, everyElement(1));
    // It reads the theme but not the scene, so only the theme rebuilds it.
    expect(rebuilt.controls, contains(tester.element(find.byType(NowPlaying))));
    expect(_brightnessOf<NowPlaying>(tester), Brightness.dark);
    await _unmount(tester);
  });

  test('a theme keeps its dark variant and a new theme gets its own', () {
    final theme = FluentThemeData(accentColor: Colors.red);
    final other = FluentThemeData(accentColor: Colors.green);

    expect(darkVariantOf(theme), same(darkVariantOf(theme)));
    expect(darkVariantOf(theme).accentColor, theme.accentColor);
    expect(darkVariantOf(other).accentColor, other.accentColor);
  });
}

Brightness _brightnessOf<T extends Widget>(WidgetTester tester) =>
    FluentTheme.of(tester.element(find.byType(T))).brightness;

/// How often the frame, and each widget inside the controller, is rebuilt by
/// [change] and the frame after it.
Future<({int frame, Map<Element, int> controls})> _rebuiltControls(
  WidgetTester tester,
  VoidCallback change,
) async {
  final controller = tester.element(find.byType(PlaybackController));
  var frame = 0;
  final controls = <Element, int>{};
  debugOnRebuildDirtyWidget = (element, _) {
    if (element.widget is RuneRouterFrameImplementation) frame++;
    var inside = element == controller;
    element.visitAncestorElements((ancestor) {
      inside = inside || ancestor == controller;
      return !inside;
    });
    if (inside) controls.update(element, (n) => n + 1, ifAbsent: () => 1);
  };
  try {
    change();
    await tester.pump();
  } finally {
    debugOnRebuildDirtyWidget = null;
  }
  // A controller mounted anew would not be counted.
  expect(tester.element(find.byType(PlaybackController)), same(controller));
  return (frame: frame, controls: controls);
}

typedef _Frame = ({_Scenes scenes, _Crash crash});

/// Pumps the real frame, with the real playback controller, on [path].
Future<_Frame> _pumpFrame(
  WidgetTester tester, {
  required String path,
  required bool scene,
  Brightness brightness = Brightness.light,
  PlaybackState playback = PlaybackState.paused,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = const Size(1280, 720);
  addTearDown(tester.view.reset);
  $router.update(path, null);

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final scenes = _Scenes()..sceneShowing = scene;
  final crash = _Crash();
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider(create: (_) => sizes),
        ChangeNotifierProvider(
          create: (_) => ResponsiveProvider(sizes, () async => null),
        ),
        ChangeNotifierProvider<CrashProvider>(create: (_) => crash),
        ChangeNotifierProvider.value(value: $router),
        ChangeNotifierProvider<LibraryOpenStateProvider>(
          create: (_) => _OpenLibrary(),
        ),
        ChangeNotifierProvider<PlaybackStatusProvider>(
          create: (_) => _Status(playback),
        ),
        ChangeNotifierProvider<VisualizerScenesProvider>(create: (_) => scenes),
        ChangeNotifierProvider<VisualizerLabProvider>(create: (_) => _Lab()),
        ChangeNotifierProvider<LinuxCustomWindowControlsProvider>(
          create: (_) => _WindowControls(),
        ),
        ChangeNotifierProvider<FullScreenProvider>(
          create: (_) => _FullScreen(),
        ),
        ChangeNotifierProvider(create: (_) => RendererAttachmentProvider()),
        ChangeNotifierProvider<VolumeProvider>(create: (_) => _Volume()),
        ChangeNotifierProvider(create: (_) => PlaybackControllerProvider()),
        ChangeNotifierProvider(create: (_) => RequestCapabilitiesProvider()),
        ChangeNotifierProvider(
          create: (_) => PlayingItemCapabilitiesProvider(),
        ),
      ],
      child: FluentApp(
        theme: FluentThemeData(brightness: brightness),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: const RevealEffectContext(
          child: RuneRouterFrameImplementation(child: SizedBox()),
        ),
      ),
    ),
  );
  await tester.pump(const Duration(seconds: 1));
  return (scenes: scenes, crash: crash);
}

Future<void> _unmount(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox());
  await tester.pump(const Duration(seconds: 2));
  debugDefaultTargetPlatformOverride = null;
}

class _Crash extends CrashProvider {
  void changed() => notifyListeners();
}

abstract class _Fake extends ChangeNotifier {
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _OpenLibrary extends _Fake implements LibraryOpenStateProvider {
  @override
  bool get hasOpenLibrary => true;

  @override
  bool get isRemoteControl => false;
}

class _Status extends _Fake implements PlaybackStatusProvider {
  _Status(PlaybackState state) {
    playbackStatus.state = state;
  }

  @override
  final playbackStatus = PlaybackStatusState();

  @override
  final progressNotifier = ValueNotifier((
    progressSeconds: 0.0,
    progressPercentage: 0.0,
  ));

  @override
  PlayingItem? get playingItem => null;

  @override
  bool get notReady => false;
}

class _Scenes extends _Fake implements VisualizerScenesProvider {
  @override
  bool sceneShowing = false;

  @override
  bool get showVisualizer => true;

  @override
  bool behindLyrics = false;

  @override
  void setBehindLyrics(bool wanted) {
    behindLyrics = wanted;
    notifyListeners();
  }

  void show(bool scene) {
    sceneShowing = scene;
    notifyListeners();
  }
}

class _FullScreen extends _Fake implements FullScreenProvider {
  @override
  bool get isFullScreen => false;
}

class _Volume extends _Fake implements VolumeProvider {
  @override
  double get volume => 1;

  @override
  bool get usesSystemVolume => false;

  @override
  bool get showsSystemVolumeView => false;

  @override
  bool get adjustable => true;
}

class _Lab extends _Fake implements VisualizerLabProvider {
  @override
  bool get overlayOpen => false;

  @override
  bool get enabled => false;
}

class _WindowControls extends _Fake
    implements LinuxCustomWindowControlsProvider {
  @override
  bool get enabled => false;
}
