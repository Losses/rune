import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/visualizer_tier.dart';
import '../../screens/lyrics/lyrics.dart';
import '../../screens/lyrics/widgets/lyric_display.dart';
import '../../screens/lyrics/widgets/lyrics_layout.dart';
import '../../utils/playing_item.dart';
import '../../utils/settings_manager.dart';
import '../../widgets/cover_wall_background/cover_wall_background.dart';
import '../../widgets/playback_controller/static_menu_flyout.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_lyrics.dart';
import '../../widgets/visualizer/visualizer_surface.dart';

const _scene = 'builtin:Armillary';

const _armillary = VisualizerStatusResponse(
  runtime: VisualizerRuntimeStatusRunning(
    adapter: 'gpu',
    transport: VisualizerTransport.flutterShader,
  ),
  targetFps: 60,
  measuredFps: 60,
  presetName: 'Armillary',
  presetPath: _scene,
  presetCount: 2,
  inputs: VisualizerInputs.full,
);

final _oneLine = [
  LyricContentLine(
    startTime: 0,
    endTime: 5000,
    sections: [
      LyricContentLineSection(startTime: 0, endTime: 5000, content: 'One'),
    ],
  ),
];

final _untimed = [
  LyricContentLine(
    startTime: 0,
    endTime: 0,
    sections: [
      LyricContentLineSection(startTime: 0, endTime: 0, content: 'One'),
    ],
  ),
];

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  // They never load in the clock of a widget test, so the covers, which read
  // them first, ask no hub for tracks.
  setUpAll(SettingsManager.useInMemoryForTesting);

  group('the engine', () {
    testWidgets('keeps running when one page takes over from the other', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      expect(host.sent, ['start']);

      // The page that opens is mounted before the other one goes.
      await host.show(['cover wall', 'lyrics']);
      host.scenes.sceneShowing = true;
      await host.show(['lyrics']);
      expect(host.sent, ['start', 'start']);
      expect(host.scenes.sceneShowing, isTrue);

      await host.show([]);
      expect(host.sent, ['start', 'start', 'stop']);
      expect(host.scenes.sceneShowing, isFalse);
    });

    testWidgets('stops when the page that takes over has no room for it', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      await host.show(['cover wall', 'lyrics'], unsized: 'lyrics');
      await host.show(['lyrics'], unsized: 'lyrics');
      expect(host.sent, ['start', 'stop']);

      await host.show(['lyrics']);
      expect(host.sent, ['start', 'stop', 'start']);
      await host.show([]);
      expect(host.sent, ['start', 'stop', 'start', 'stop']);
    });

    testWidgets('stops under a page without a scene, and starts again', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      // Another page over the cover wall, and the lyrics over that.
      await host.show(['cover wall', 'lyrics'], covered: 'cover wall');
      expect(host.scenes.sceneShowing, isTrue);
      host.sent.clear();

      await host.show(['cover wall'], covered: 'cover wall');
      expect(host.sent, ['stop']);
      expect(host.scenes.sceneShowing, isFalse);

      await host.show(['cover wall']);
      expect(host.sent, ['stop', 'start']);
      expect(host.scenes.sceneShowing, isTrue);
    });

    testWidgets('starts once when its page is covered and back meanwhile', (
      tester,
    ) async {
      final host = _Surfaces(tester)..refresh = Completer();
      await host.show(['cover wall']);
      await host.show(['cover wall'], covered: 'cover wall');
      await host.show(['cover wall']);
      expect(host.sent, isEmpty);

      // So too if the page that covers it had the engine and gave it back.
      await host.show(['cover wall', 'lyrics'], covered: 'cover wall');
      await host.show(['cover wall'], covered: 'cover wall');
      expect(host.sent, ['stop']);
      await host.show(['cover wall']);
      host.refresh!.complete();
      await tester.pump();
      expect(host.sent, ['stop', 'start']);
    });

    testWidgets('does not start for a page that is covered', (tester) async {
      final host = _Surfaces(tester)..refresh = Completer();
      await host.show(['cover wall']);
      await host.show(['cover wall'], covered: 'cover wall');
      expect(VisualizerSurface.active, 1);
      host.refresh!.complete();
      await tester.pump();
      expect(host.sent, ['stop']);
      expect(VisualizerSurface.active, 0);
      host.sent.clear();
      await host.show(['cover wall']);
      expect(host.sent, ['start']);

      // One that comes under the page on screen leaves its scene alone.
      host.viewports = 0;
      await host.show(['cover wall', 'lyrics'], covered: 'lyrics');
      expect(host.sent, ['start']);
      expect(host.viewports, 0);
    });

    testWidgets('stops when the page that is left lost its room', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall', 'lyrics']);
      host.sent.clear();
      await host.show(['cover wall', 'lyrics'], unsized: 'lyrics');
      await host.show(['lyrics'], unsized: 'lyrics');
      expect(host.sent, ['stop']);

      await host.show(['lyrics']);
      expect(host.sent, ['stop', 'start']);
    });

    testWidgets('is left to the assistant once no page needs it', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      await host.show(['cover wall'], covered: 'cover wall');
      expect(VisualizerSurface.active, 1);

      await host.show(['cover wall', 'lyrics'], covered: 'cover wall');
      await host.show(['cover wall'], covered: 'cover wall');
      expect(host.sent.last, 'stop');
      expect(VisualizerSurface.active, 0);

      // A page that takes it over and leaves before it starts gives it back.
      await host.show([]);
      host.sent.clear();
      host.refresh = Completer();
      await host.show(['cover wall']);
      expect(VisualizerSurface.active, 1);
      await host.show([]);
      expect(host.sent, ['stop']);
      host.refresh!.complete();
      await tester.pump();
      expect(host.sent, ['stop']);
    });

    testWidgets('stops when a covered page that took it over fails to start', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      host.refresh = Completer();
      await host.show(['cover wall', 'lyrics']);
      await host.show(['lyrics']);
      await host.show(['lyrics'], covered: 'lyrics');
      expect(host.sent, ['start']);
      host.refresh!.completeError(StateError('no scenes'));
      await tester.pump();
      expect(host.sent, ['start', 'stop']);
      expect(VisualizerSurface.active, 0);

      host.refresh = null;
      await host.show(['lyrics']);
      expect(host.sent, ['start', 'stop', 'start']);
    });

    testWidgets('may fail to start after its page is gone', (tester) async {
      final host = _Surfaces(tester)..refresh = Completer();
      await host.show(['lyrics']);
      await host.show([]);
      host.controllers['lyrics']!.dispose();
      host.refresh!.completeError(StateError('no scenes'));
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(host.sent, ['stop']);
    });

    testWidgets('is not described by an answer from before the page was '
        'covered', (tester) async {
      final late = Completer<VisualizerStatusResponse>();
      final host = _Surfaces(tester)..status = late;
      await host.show(['cover wall']);
      await tester.pump(const Duration(milliseconds: 250));
      expect(host.asked, 1);
      await host.show(['cover wall'], covered: 'cover wall');
      host.status = Completer();
      await host.show(['cover wall']);
      late.complete(_armillary);
      await tester.pump();
      expect(host.controllers['cover wall']!.scenePath.value, isNull);

      host.status!.complete(_armillary);
      await tester.pump(const Duration(milliseconds: 250));
      expect(host.controllers['cover wall']!.scenePath.value, _scene);
    });

    testWidgets('is asked again when a page with the cover wall is back', (
      tester,
    ) async {
      final host = _Surfaces(tester)..status = Completer();
      await host.show(['cover wall']);
      await tester.pump(const Duration(milliseconds: 250));
      host.controllers['cover wall']!.scenePath.value = kCoverWallScenePath;
      // The scene changes under another page, and the answer comes too late.
      await host.show(['cover wall'], covered: 'cover wall');
      host.status!.complete(_armillary);
      await tester.pump();
      expect(
        host.controllers['cover wall']!.scenePath.value,
        kCoverWallScenePath,
      );

      await host.show(['cover wall']);
      await tester.pump(const Duration(milliseconds: 250));
      expect(host.controllers['cover wall']!.scenePath.value, _scene);
    });

    testWidgets('of a covered page says nothing about the page on screen', (
      tester,
    ) async {
      final host = _Surfaces(tester);
      await host.show(['cover wall']);
      expect(host.scenes.sceneShowing, isTrue);

      await host.show(['cover wall'], covered: 'cover wall');
      expect(host.scenes.sceneShowing, isFalse);
      await host.show(['cover wall', 'lyrics'], covered: 'cover wall');
      expect(host.scenes.sceneShowing, isTrue);
      // The covered one gives up its wait; the other has a scene by then.
      host.controllers['lyrics']!.scenePath.value = _scene;
      await tester.pump(VisualizerController.waitLimit);
      expect(host.scenes.sceneShowing, isTrue);
    });
  });

  group('the lyrics page', () {
    testWidgets('draws its covers and no scene unless the user wants one', (
      tester,
    ) async {
      final page = await _Page.show(tester, behindLyrics: false);

      expect(page.surfaces, 0);
      expect(find.byType(CoverWallBackground), findsOneWidget);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      expect(page.brightness, Brightness.light);
    });

    testWidgets('shows the scene in place of the covers, and is dark', (
      tester,
    ) async {
      final page = await _Page.show(tester);

      expect(page.surfaces, 1);
      expect(find.byType(CoverWallBackground), findsNothing);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      expect(page.brightness, Brightness.dark);
    });

    testWidgets('goes back to the covers when no scene comes', (tester) async {
      final page = await _Page.show(tester);
      final lyrics = tester.state(find.byType(LyricsDisplay));

      final coverArt = tester.element(find.byType(CoverArtFrame));

      await tester.pump(VisualizerController.waitLimit);
      await tester.pump();
      expect(find.byType(CoverWallBackground), findsOneWidget);
      expect(page.scenes.sceneShowing, isFalse);
      expect(page.brightness, Brightness.light);

      // It comes late.
      page.controller!.scenePath.value = _scene;
      await tester.pump();
      await tester.pump();
      expect(find.byType(CoverWallBackground), findsNothing);
      expect(page.mounted, 1);
      expect(page.brightness, Brightness.dark);
      expect(tester.state(find.byType(LyricsDisplay)), same(lyrics));
      expect(tester.element(find.byType(CoverArtFrame)), same(coverArt));
    });

    testWidgets('is not black when neither a scene nor the lyrics come', (
      tester,
    ) async {
      final page = await _Page.show(tester, loaded: false);
      final black = find.byWidgetPredicate(
        (widget) => widget is ColoredBox && widget.color == Colors.black,
      );
      expect(black, findsWidgets);
      await tester.pump(VisualizerController.waitLimit);
      await tester.pump();
      expect(black, findsNothing);
      expect(page.mounted, 1);
    });

    testWidgets('shows the scene before the lyrics come, and keeps it', (
      tester,
    ) async {
      final page = await _Page.show(tester, loaded: false);
      expect(find.byType(LyricsLayout), findsNothing);
      expect(page.surfaces, 1);

      page.lyrics.complete(_oneLine);
      await tester.pump(const Duration(seconds: 1));
      expect(find.byType(LyricsDisplay), findsOneWidget);

      page.lyrics = Completer()..complete(const []);
      page.status.playingItem = const PlayingItem.inLibrary(2);
      await tester.pump(const Duration(seconds: 1));
      expect(page.surfaces, 1);
      expect(page.mounted, 1);
    });

    testWidgets('has no scene when the cover wall showed the covers last', (
      tester,
    ) async {
      final page = await _Page.show(tester, resumesScene: false);

      expect(page.surfaces, 0);
      expect(find.byType(CoverWallBackground), findsOneWidget);
    });

    testWidgets('drops the scene when the source gives nothing to draw', (
      tester,
    ) async {
      final page = await _Page.show(tester);

      page.scenes.showVisualizer = false;
      await tester.pump();
      await tester.pump();
      expect(page.surfaces, 0);
      expect(find.byType(CoverWallBackground), findsOneWidget);

      page.scenes.showVisualizer = true;
      await tester.pump();
      await tester.pump();
      expect(page.surfaces, 1);
      expect(find.byType(CoverWallBackground), findsNothing);
    });

    testWidgets('has no scene on the weakest devices', (tester) async {
      final page = await _Page.show(tester, tier: VisualizerTier.t0);

      expect(page.surfaces, 0);
    });

    testWidgets('has no scene for a user who wants less motion', (
      tester,
    ) async {
      final page = await _Page.show(tester, lessMotion: true);

      expect(page.surfaces, 0);
    });

    testWidgets('has no scene in the narrow layouts', (tester) async {
      final page = await _Page.show(tester, size: const Size(800, 140));

      expect(page.surfaces, 0);
      expect(find.byType(LyricsLayout), findsNothing);
    });

    testWidgets('leaves the lyrics to a scene that draws them', (tester) async {
      final page = await _Page.show(tester, scene: kCityCraftScenePath);
      // From the start, not only once the scene is there.
      expect(find.byType(LyricsDisplay), findsNothing);
      expect(page.sung, ['One']);
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One']);
      expect(find.byType(LyricsLayout), findsOneWidget);
      expect(find.byType(LyricsDisplay), findsNothing);
      expect(find.byType(CoverArtFrame), findsNothing);
      expect(page.scrims, 0);

      // Another scene has the lyrics of the page over it again.
      page.controller!.scenePath.value = _scene;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One', '']);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      expect(find.byType(CoverArtFrame), findsOneWidget);
      expect(page.scrims, 1);
    });

    testWidgets('keeps lyrics without times, which no scene can draw', (
      tester,
    ) async {
      final page = await _Page.show(
        tester,
        scene: kCityCraftScenePath,
        lines: _untimed,
      );
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      await tester.pump();
      expect(page.sung, isEmpty);
      expect(page.surfaces, 1);
      expect(find.byType(LyricsDisplay), findsOneWidget);
    });

    testWidgets('draws the lyrics itself while the scene cannot', (
      tester,
    ) async {
      final page = await _Page.show(tester, scene: kCityCraftScenePath);
      // The scene does not come in time.
      await tester.pump(VisualizerController.waitLimit);
      await tester.pump();
      expect(page.sung, ['One', '']);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      expect(find.byType(CoverWallBackground), findsOneWidget);

      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One', '', 'One']);
      expect(find.byType(LyricsDisplay), findsNothing);

      page.controller!.problem.value = 'no shader';
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One', '', 'One', '']);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      expect(page.scrims, 1);

      // The city works again, but perhaps only without these lyrics.
      page.controller!.problem.value = null;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One', '', 'One', '']);
      expect(find.byType(LyricsDisplay), findsOneWidget);
    });

    testWidgets('gives the scene the lyrics after the problem of another', (
      tester,
    ) async {
      final page = await _Page.show(tester);
      page.controller!.problem.value = 'no texture';
      await tester.pump();
      // The status knows of the city before the problem is gone.
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      await tester.pump();
      expect(page.sung, isEmpty);
      page.controller!.problem.value = null;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One']);
      expect(find.byType(LyricsDisplay), findsNothing);
    });

    testWidgets('gives the scene no lyrics while it is covered', (
      tester,
    ) async {
      final page = await _Page.show(tester, scene: kCityCraftScenePath);
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      page.covered.value = true;
      await tester.pump();
      expect(page.sung, ['One', '']);
      page.covered.value = false;
      await tester.pump();
      expect(page.sung, ['One', '', 'One']);
    });

    testWidgets('gives the scene the lyrics of the next song', (tester) async {
      final page = await _Page.show(tester, scene: kCityCraftScenePath);
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      page.lyrics = Completer();
      page.status.playingItem = const PlayingItem.inLibrary(2);
      await tester.pump();
      expect(page.sung, ['One', '']);
      // The page does not flash up while they load.
      expect(find.byType(LyricsDisplay), findsNothing);
      expect(page.scrims, 0);

      page.lyrics.completeError(StateError('no lyrics'));
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One', '']);
      expect(page.scrims, 1);
      // Without lyrics, but with the way back.
      expect(find.byType(LyricsBackButton), findsOneWidget);
    });
  });

  group('the menu of the lyrics page', () {
    // The scene's loading indicator never settles.
    Future<void> settle(WidgetTester tester) async {
      for (var i = 0; i < 8; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
    }

    Future<void> open(WidgetTester tester) async {
      await tester.tapAt(const Offset(40, 300), buttons: kSecondaryButton);
      await settle(tester);
    }

    testWidgets('turns the covers into a scene and back', (tester) async {
      final page = await _Page.show(tester, behindLyrics: false);
      await open(tester);
      // The covers are offered though the user unchecked them.
      expect(page.offered, ['Armillary', 'City Craft', 'Cover wall']);
      expect(page.checked(), 'Cover wall');
      expect(page.menuBrightness, Brightness.light);
      await tester.tap(find.text('City Craft'));
      await settle(tester);
      expect(page.loaded, [kCityCraftScenePath]);
      expect(page.scenes.lastScene, kCityCraftScenePath);
      expect(page.surfaces, 1);
      page.controller!.scenePath.value = kCityCraftScenePath;
      await tester.pump();
      await tester.pump();
      expect(page.sung, ['One']);

      await open(tester);
      expect(page.checked(), 'City Craft');
      expect(page.menuBrightness, Brightness.dark);
      await tester.tap(find.text('Cover wall'));
      await settle(tester);
      expect(page.surfaces, 0);
      expect(find.byType(LyricsDisplay), findsOneWidget);
      // The cover wall keeps its scene.
      expect(page.loaded, [kCityCraftScenePath]);
      expect(page.scenes.lastScene, kCityCraftScenePath);
    });

    testWidgets('changes the scene on screen', (tester) async {
      final page = await _Page.show(tester);
      page.controller!.scenePath.value = _scene;
      await tester.pump();
      await open(tester);
      expect(page.checked(), 'Armillary');
      await tester.tap(find.text('City Craft'));
      await settle(tester);
      expect(page.loaded, [kCityCraftScenePath]);
      expect(page.mounted, 1);
    });

    testWidgets('is not there where the page can have no scene', (
      tester,
    ) async {
      await _Page.show(tester, tier: VisualizerTier.t0);
      await open(tester);
      expect(find.byType(StaticMenuFlyout), findsNothing);
    });
  });
}

Widget _app(Widget home) => FluentApp(
  theme: FluentThemeData(brightness: Brightness.light),
  localizationsDelegates: AppLocalizations.localizationsDelegates,
  supportedLocales: AppLocalizations.supportedLocales,
  locale: const Locale('en'),
  home: home,
);

List<ChangeNotifierProvider> _sizes() {
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  return [
    ChangeNotifierProvider<ScreenSizeProvider>(create: (_) => sizes),
    ChangeNotifierProvider<ResponsiveProvider>(
      create: (_) => ResponsiveProvider(sizes, () async => null),
    ),
  ];
}

/// Real surfaces of the visualizer, by the page they are on, and what they ask
/// of the engine.
class _Surfaces {
  _Surfaces(this.tester) {
    addTearDown(() async {
      await show([]);
      tier.dispose();
      scenes.dispose();
    });
  }

  final WidgetTester tester;
  final scenes = _Scenes();
  final tier = VisualizerTierProvider(autoLoad: false);
  final sent = <String>[];
  int viewports = 0;

  /// Holds the starts back until it completes.
  Completer<void>? refresh;

  /// Answers the questions for the status, counted in [asked]; none is asked
  /// without it.
  Completer<VisualizerStatusResponse>? status;
  int asked = 0;
  final controllers = <String, VisualizerController>{};
  final _visibility = VisualizerVisibilityCoordinator.forTesting(
    onVisibleChanged: (_, _) {},
  );

  /// [covered] is a page under another one: it stays, and its tickers stop.
  Future<void> show(
    List<String> pages, {
    String? unsized,
    String? covered,
  }) async {
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
          ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
        ],
        child: _app(
          Stack(
            children: [
              for (final page in pages)
                SizedBox(
                  key: ValueKey(page),
                  width: page == unsized ? 0 : 320,
                  height: page == unsized ? 0 : 180,
                  child: TickerMode(
                    enabled: page != covered,
                    child: VisualizerSurface(
                      controller: controllers[page] ??= VisualizerController(),
                      debugFrameStream:
                          const Stream<
                            RustSignalPack<VisualizerFrameSignal>
                          >.empty(),
                      debugVisibilityCoordinator: _visibility,
                      debugRefreshScenes: () async => refresh?.future,
                      debugFetchStatus: status == null
                          ? null
                          : () {
                              asked += 1;
                              return status!.future;
                            },
                      debugSendSignal: (request) {
                        switch (request) {
                          case SetVisualizerViewportRequest():
                            viewports += 1;
                          case StartVisualizerRequest():
                            sent.add('start');
                          case StopVisualizerRequest():
                            sent.add('stop');
                        }
                      },
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
  }
}

/// The lyrics page with a stand-in for what draws the scene.
class _Page {
  _Page._(this.tester);

  final WidgetTester tester;
  final scenes = _Scenes();
  final status = _Status();
  var lyrics = Completer<List<LyricContentLine>>();
  VisualizerController? controller;

  /// Whether another page is over it.
  final covered = ValueNotifier(false);

  /// How often a surface was mounted, and how many there are now.
  int mounted = 0;
  int get surfaces => find.byType(_Surface).evaluate().length;

  /// The scenes asked for, and the lyrics given to them.
  final loaded = <String>[];
  final sung = <String>[];

  /// How many layers darken all of the scene.
  int get scrims => find
      .byWidgetPredicate(
        (widget) =>
            widget is ColoredBox && widget.color == const Color(0x99000000),
      )
      .evaluate()
      .length;

  Iterable<MenuFlyoutItem> get _entries => tester
      .widget<StaticMenuFlyout>(find.byType(StaticMenuFlyout))
      .items
      .whereType<MenuFlyoutItem>();

  /// The entries of the open menu, and the one that is checked.
  List<String?> get offered => [
    for (final entry in _entries) (entry.text as Text).data,
  ];

  Brightness get menuBrightness =>
      FluentTheme.of(tester.element(find.byType(StaticMenuFlyout))).brightness;

  String? checked() {
    final item = _entries.singleWhere((entry) => entry.leading != null);
    return (item.text as Text).data;
  }

  Brightness get brightness =>
      FluentTheme.of(tester.element(find.byType(LyricsLayout))).brightness;

  static Future<_Page> show(
    WidgetTester tester, {
    bool loaded = true,
    bool behindLyrics = true,
    bool resumesScene = true,
    String scene = _scene,
    List<LyricContentLine>? lines,
    bool lessMotion = false,
    VisualizerTier tier = VisualizerTier.t2,
    Size size = const Size(1280, 720),
  }) async {
    // Without the native surfaces, which mobile platforms and Android have.
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final page = _Page._(tester);
    if (loaded) page.lyrics.complete(lines ?? _oneLine);
    page.scenes
      ..behindLyrics = behindLyrics
      ..lastScene = resumesScene ? scene : kCoverWallScenePath;
    final updates = StreamController<bool>.broadcast();
    final tiers = VisualizerTierProvider(autoLoad: false);
    unawaited(tiers.setOverride(tier));

    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ..._sizes(),
          ChangeNotifierProvider<PlaybackStatusProvider>.value(
            value: page.status,
          ),
          ChangeNotifierProvider<VisualizerScenesProvider>.value(
            value: page.scenes,
          ),
          ChangeNotifierProvider<VisualizerTierProvider>.value(value: tiers),
          ChangeNotifierProvider(
            create: (_) =>
                PlayingItemCapabilitiesProvider(changes: const Stream.empty()),
          ),
        ],
        child: _app(
          Builder(
            builder: (context) => MediaQuery(
              data: MediaQuery.of(
                context,
              ).copyWith(disableAnimations: lessMotion),
              child: ValueListenableBuilder(
                valueListenable: page.covered,
                builder: (context, covered, child) =>
                    TickerMode(enabled: !covered, child: child!),
                child: LyricsPage(
                  loadLyrics: (_) => page.lyrics.future,
                  onlineLyricsUpdates: updates.stream,
                  buildSceneSurface: (controller) => _Surface(page, controller),
                  loadScene: page.loaded.add,
                  sendSceneLyrics: (request) => page.sung.add(
                    request.lines.map((l) => l.sections.single.content).join(),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 2));
      await updates.close();
      page.covered.dispose();
      page.scenes.dispose();
      page.status.dispose();
      tiers.dispose();
      debugDefaultTargetPlatformOverride = null;
    });
    return page;
  }
}

/// The visualizer's surface, without an engine.
class _Surface extends StatefulWidget {
  const _Surface(this.page, this.controller);

  final _Page page;
  final VisualizerController controller;

  @override
  State<_Surface> createState() => _SurfaceState();
}

class _SurfaceState extends State<_Surface> {
  final _visibility = VisualizerVisibilityCoordinator.forTesting(
    onVisibleChanged: (_, _) {},
  );

  @override
  void initState() {
    super.initState();
    widget.page
      ..controller = widget.controller
      ..mounted += 1;
  }

  @override
  Widget build(BuildContext context) => VisualizerSurface(
    controller: widget.controller,
    debugFrameStream:
        const Stream<RustSignalPack<VisualizerFrameSignal>>.empty(),
    debugVisibilityCoordinator: _visibility,
    debugSendSignal: (_) {},
  );
}

class _Scenes extends ChangeNotifier implements VisualizerScenesProvider {
  bool _sceneShowing = false;
  bool _showVisualizer = true;

  @override
  bool behindLyrics = false;

  @override
  String? lastScene = _scene;

  @override
  bool get resumesScene => lastScene != kCoverWallScenePath;

  @override
  CityLyrics cityLyrics = CityLyrics.projected;

  @override
  final scenes = [
    for (final path in [_scene, kCityCraftScenePath, kCoverWallScenePath])
      VisualizerScene(
        path: path,
        name: path.split(':').last,
        group: '',
        builtin: true,
        enabled: path != kCoverWallScenePath,
        inputs: VisualizerSceneInputs.spectrum,
      ),
  ];

  @override
  void setBehindLyrics(bool value) {
    behindLyrics = value;
    notifyListeners();
  }

  @override
  bool get sceneShowing => _sceneShowing;

  @override
  set sceneShowing(bool value) {
    _sceneShowing = value;
    notifyListeners();
  }

  @override
  void setInputs(VisualizerInputs inputs) {}

  @override
  void setLastScene(String path) => lastScene = path;

  @override
  bool get showVisualizer => _showVisualizer;

  set showVisualizer(bool value) {
    _showVisualizer = value;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Status extends ChangeNotifier implements PlaybackStatusProvider {
  _Status() {
    playbackStatus
      ..state = PlaybackState.playing
      ..duration = 10
      ..ready = true;
  }

  PlayingItem? _item = const PlayingItem.inLibrary(1);

  @override
  final playbackStatus = PlaybackStatusState();

  @override
  final progressNotifier = ValueNotifier((
    progressSeconds: 1.0,
    progressPercentage: 0.1,
  ));

  @override
  PlayingItem? get playingItem => _item;

  set playingItem(PlayingItem? item) {
    _item = item;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
