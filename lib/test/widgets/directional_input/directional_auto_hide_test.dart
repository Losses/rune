import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../../bindings/bindings.dart';
import '../../../l10n/app_localizations.dart';
import '../../../main.dart' show cafeMode, rootNavigatorKey;
import '../../../providers/full_screen.dart';
import '../../../providers/responsive_providers.dart';
import '../../../providers/router_path.dart';
import '../../../providers/visualizer_lab.dart';
import '../../../providers/visualizer_scenes.dart';
import '../../../providers/visualizer_tier.dart';
import '../../../screens/cover_wall/widgets/cover_wall_auto_hide.dart';
import '../../../screens/cover_wall/widgets/cover_wall_keys.dart';
import '../../../screens/cover_wall/widgets/scene_menu_button.dart';
import '../../../utils/navigation/build_shortcuts.dart';
import '../../../utils/platform.dart';
import '../../../utils/router/history.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/directional_input/directional_auto_hide.dart';
import '../../../widgets/directional_input/directional_focus.dart';
import '../../../widgets/directional_input/directional_input_scope.dart';
import '../../../widgets/directional_input/directional_slider.dart';
import '../../../widgets/playback_controller/cover_wall_button.dart';
import '../../../widgets/playback_controller/fft_visualize.dart';
import '../../../widgets/router/library_back_scope.dart';
import '../../../widgets/router/no_effect_page_route.dart';
import '../../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';
import '../../../widgets/shortcuts/router_actions_manager.dart';
import '../../../widgets/visualizer/visualizer_controller.dart';
import '../../../widgets/visualizer/visualizer_surface.dart';

const _idle = Duration(seconds: 5);

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool strictOrientation = true]) =>
      false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool get overlayOpen => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FullScreen extends ChangeNotifier implements FullScreenProvider {
  @override
  bool get isFullScreen => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// What the controls and the page were asked to do.
class _Log {
  int plays = 0;
  int playPauseKeys = 0;
  int nexts = 0;
  int previouses = 0;
  int randoms = 0;
  final commits = <double>[];
  final scenes = <String>[];
  final sent = <Object>[];

  int get stops => sent.whereType<StopVisualizerRequest>().length;
}

VisualizerScene _scene(String name) => VisualizerScene(
  path: name == 'Cover Wall' ? kCoverWallScenePath : 'builtin:$name',
  name: name,
  group: '',
  builtin: true,
  enabled: true,
  inputs: VisualizerSceneInputs.spectrum,
);

Widget _button(String label, VoidCallback onPressed) => Button(
  focusNode: FocusNode(debugLabel: label),
  onPressed: onPressed,
  child: Text(label),
);

/// The button of the playback bar that opens its menu, with the entry that
/// opens the visualizer.
class _More extends StatefulWidget {
  const _More();

  @override
  State<_More> createState() => _MoreState();
}

class _MoreState extends State<_More> {
  final _menu = RouterAwareFlyoutController();

  @override
  void dispose() {
    _menu.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => FlyoutTarget(
    controller: _menu.controller,
    child: _button(
      'More',
      () => _menu.showFlyout(
        builder: (context) => MenuFlyout(
          items: [
            MenuFlyoutItem(
              text: const Text('Visualizer'),
              onPressed: () => $push('/cover_wall'),
            ),
            MenuFlyoutItem(text: const Text('Lyrics'), onPressed: () {}),
          ],
        ),
      ),
    ),
  );
}

/// The cover wall page as far as a remote is concerned: the visualizer, the
/// keys of the page and its button for the scenes.
class _CoverWall extends StatefulWidget {
  const _CoverWall(this.log, {required this.leave});

  final _Log log;

  /// Whether the page has its button to leave it, as the app's has. Without
  /// one, and without a visualizer, nothing on the page can be focused.
  final bool leave;

  @override
  State<_CoverWall> createState() => _CoverWallState();
}

class _CoverWallState extends State<_CoverWall> {
  final _controller = VisualizerController();
  final _current = ValueNotifier<String?>('builtin:Validation');

  @override
  void dispose() {
    _controller.dispose();
    _current.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final log = widget.log;
    final showVisualizer = context.select<VisualizerScenesProvider, bool>(
      (p) => p.showVisualizer,
    );
    return CoverWallKeys(
      showVisualizer: showVisualizer,
      onNext: () => log.nexts++,
      onPrevious: () => log.previouses++,
      onRandom: () => log.randoms++,
      child: Stack(
        children: [
          if (showVisualizer)
            Positioned.fill(
              child: VisualizerSurface(
                controller: _controller,
                debugFrameStream:
                    const Stream<RustSignalPack<VisualizerFrameSignal>>.empty(),
                debugVisibilityCoordinator:
                    VisualizerVisibilityCoordinator.forTesting(
                      onVisibleChanged: (_) {},
                    ),
                debugSendSignal: log.sent.add,
                debugFftRegistry: FFTVisualizerRegistry.forTesting(
                  onEnabledChanged: (_) {},
                ),
              ),
            ),
          // The page's own way out, which a television shows as a phone does.
          if (widget.leave)
            Positioned(
              left: 16,
              top: 16,
              child: DirectionalAutoHide(
                child: _button('Leave', showCoverArtWall),
              ),
            ),
          if (showVisualizer)
            Positioned(
              right: 16,
              bottom: 16,
              child: DirectionalAutoHide(
                child: SceneMenuButton(
                  current: _current,
                  onSelected: log.scenes.add,
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// The open library as the app shows it: the navigation bar, the pages in a
/// navigator of their own and the playback bar, under the app's shortcuts and
/// its actions.
Widget _library({
  required _Log log,
  required VisualizerScenesProvider scenes,
  required VisualizerTierProvider tier,
  required _Lab lab,
  bool leave = true,
}) => MultiProvider(
  providers: [
    ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
    ChangeNotifierProvider<ResponsiveProvider>(create: (_) => _Responsive()),
    ChangeNotifierProvider<FullScreenProvider>(create: (_) => _FullScreen()),
    ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
    ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
    ChangeNotifierProvider<VisualizerTierProvider>.value(value: tier),
  ],
  child: FluentApp(
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    navigatorKey: rootNavigatorKey,
    navigatorObservers: [FlyoutRouteObserver()],
    builder: (context, child) => Shortcuts(
      shortcuts: buildShortcuts(),
      child: NavigationShortcutManager(
        DirectionalInputScope(
          onPlayPause: (_) {
            log.playPauseKeys++;
            return true;
          },
          child: child!,
        ),
      ),
    ),
    initialRoute: '/library',
    onGenerateRoute: (settings) {
      if (settings.name == '/') {
        return PageRouteBuilder<void>(
          settings: settings,
          pageBuilder: (context, _, _) => const Text('Welcome'),
        );
      }
      return RuneLibraryPageRoute<void>(
        settings: settings,
        builder: (context) => LibraryBackScope(
          child: CoverWallAutoHide(
            idleDelay: _idle,
            child: Column(
              children: [
                DirectionalRegion(
                  region: ShellRegion.navigation,
                  child: DirectionalAutoHide(
                    child: Row(children: [_button('Library', () {})]),
                  ),
                ),
                Expanded(
                  child: DirectionalRegion(
                    region: ShellRegion.content,
                    child: Navigator(
                      key:
                          runeWithNavigationBarAndPlaybackControllorNavigatorKey,
                      observers: [FlyoutRouteObserver()],
                      initialRoute: '/library',
                      onGenerateRoute: (settings) => PageRouteBuilder<void>(
                        settings: settings,
                        transitionDuration: Duration.zero,
                        reverseTransitionDuration: Duration.zero,
                        pageBuilder: (context, _, _) =>
                            settings.name == '/cover_wall'
                            ? _CoverWall(log, leave: leave)
                            : Center(
                                child: _button(
                                  'Item of ${settings.name}',
                                  () {},
                                ),
                              ),
                      ),
                    ),
                  ),
                ),
                DirectionalRegion(
                  region: ShellRegion.playback,
                  child: DirectionalAutoHide(
                    child: Row(
                      mainAxisAlignment: MainAxisAlignment.end,
                      children: [
                        SizedBox(
                          width: 200,
                          child: DirectionalSlider(
                            value: 50,
                            step: 10,
                            onCommit: log.commits.add,
                            builder: (context, value) =>
                                Slider(value: value, onChanged: (_) {}),
                          ),
                        ),
                        // As the playback bar marks its own button.
                        ValueListenableBuilder<bool>(
                          valueListenable: DirectionalAutoHideScope.isActive,
                          builder: (context, active, child) =>
                              DirectionalInitialFocus(
                                enabled: active,
                                child: child!,
                              ),
                          child: _button('Play', () => log.plays++),
                        ),
                        const _More(),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      );
    },
  ),
);

FocusNode _node(WidgetTester tester, String label) =>
    tester.widget<Button>(find.widgetWithText(Button, label)).focusNode!;

bool _focused(WidgetTester tester, String label) =>
    _node(tester, label).hasPrimaryFocus;

/// The focus node of the button that opens the menu of the scenes.
FocusNode _scenesButton(WidgetTester tester) => Focus.of(
  tester.element(
    find.descendant(
      of: find.byType(SceneMenuButton),
      matching: find.byType(Icon),
    ),
  ),
);

/// Whether the focus is on nothing that can be seen.
bool _focusIsParked() =>
    FocusManager.instance.primaryFocus?.debugLabel == 'DirectionalAutoHide';

/// Whether the group of controls that holds [label] is drawn.
bool _shown(WidgetTester tester, String label) =>
    tester
        .widget<AnimatedOpacity>(
          find
              .ancestor(
                of: find.text(label),
                matching: find.byType(AnimatedOpacity),
              )
              .first,
        )
        .opacity ==
    1;

/// Lets what a key started finish. The visualizer waits for its first frame
/// with a turning mark, so the page never settles.
Future<void> _settle(WidgetTester tester) async {
  for (var i = 0; i < 6; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

Future<void> _press(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyEvent(key);
  await _settle(tester);
}

/// Presses Back as a remote does. Of the keyboards the test harness has,
/// only the web's can send the key.
Future<void> _back(WidgetTester tester) async {
  await tester.sendKeyEvent(
    LogicalKeyboardKey.goBack,
    platform: 'web',
    physicalKey: PhysicalKeyboardKey.browserBack,
  );
  await _settle(tester);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('the visualizer page with a remote', () {
    late _Log log;
    late VisualizerScenesProvider scenes;

    /// Opens the library, and the visualizer from the menu of the playback
    /// bar unless [enter] is false.
    Future<void> open(
      WidgetTester tester, {
      bool visualizer = true,
      bool enter = true,
      bool leave = true,
    }) async {
      debugIsTvOS = true;
      debugTvOSVisualizerDefine = true;
      cafeMode = false;
      $router.update('/library', null);
      $history.reset('/library');
      log = _Log();
      scenes = VisualizerScenesProvider.forTest(
        scenes: [
          _scene('Cover Wall'),
          if (visualizer) _scene('Validation'),
          if (visualizer) _scene('Meadow'),
        ],
      )..setInputs(VisualizerInputs.full);
      final tier = VisualizerTierProvider(autoLoad: false);
      final lab = _Lab();
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox());
        await tester.pump();
        debugIsTvOS = null;
        debugTvOSVisualizerDefine = null;
        $router.update('/library', null);
        $history.reset();
        scenes.dispose();
        tier.dispose();
        lab.dispose();
      });
      await tester.pumpWidget(
        _library(log: log, scenes: scenes, tier: tier, lab: lab, leave: leave),
      );
      await tester.pumpAndSettle();
      if (!enter) return;

      _node(tester, 'More').requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('Visualizer'), findsOneWidget);
      await _press(tester, LogicalKeyboardKey.enter);
      expect($router.path, '/cover_wall');
      expect(find.text('Visualizer'), findsNothing);
    }

    /// Shows the controls of the page that was entered with them hidden.
    Future<void> reveal(WidgetTester tester) async {
      await _press(tester, LogicalKeyboardKey.enter);
      expect(_focused(tester, 'Play'), isTrue);
    }

    testWidgets('is entered with its controls hidden: nothing that can be '
        'seen has the focus, and nothing hidden takes it or a tap', (
      tester,
    ) async {
      await open(tester);

      expect(find.byType(VisualizerSurface), findsOneWidget);
      for (final label in ['Library', 'Play']) {
        expect(_shown(tester, label), isFalse, reason: label);
      }
      expect(_focusIsParked(), isTrue);
      for (final label in ['Library', 'Play', 'More']) {
        expect(_node(tester, label).canRequestFocus, isFalse, reason: label);
      }
      expect(
        find.descendant(
          of: find.byType(SceneMenuButton),
          matching: find.byType(Focus),
        ),
        findsWidgets,
      );
      expect(
        Focus.of(
          tester.element(
            find.descendant(
              of: find.byType(SceneMenuButton),
              matching: find.byType(Icon),
            ),
          ),
        ).canRequestFocus,
        isFalse,
      );

      await tester.tap(find.text('Play'), warnIfMissed: false);
      await _settle(tester);
      expect(log.plays, 0);
      expect(_shown(tester, 'Play'), isFalse);
    });

    for (final key in [
      LogicalKeyboardKey.enter,
      LogicalKeyboardKey.select,
      LogicalKeyboardKey.arrowUp,
      LogicalKeyboardKey.arrowDown,
      LogicalKeyboardKey.arrowLeft,
      LogicalKeyboardKey.arrowRight,
    ]) {
      testWidgets('${key.debugName} shows the hidden controls with the focus '
          'on the play button, and does nothing else', (tester) async {
        await open(tester);

        await _press(tester, key);
        for (final label in ['Library', 'Play']) {
          expect(_shown(tester, label), isTrue, reason: label);
        }
        expect(_focused(tester, 'Play'), isTrue);
        expect(log.plays, 0);
        expect(log.nexts + log.previouses + log.randoms, 0);
        expect($router.path, '/cover_wall');
      });
    }

    testWidgets('Select that is held on the hidden controls activates '
        'nothing: the focus reaches a control once it is let go', (
      tester,
    ) async {
      await open(tester);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isTrue);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await _settle(tester);
      expect(log.plays, 0);
      expect(_focusIsParked(), isTrue);

      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await _settle(tester);
      expect(_focused(tester, 'Play'), isTrue);
      expect(log.plays, 0);
    });

    testWidgets('the controls a held key showed hide again when the app '
        'leaves the foreground before the key is let go', (tester) async {
      await open(tester);
      addTearDown(
        () => tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        ),
      );

      await tester.sendKeyDownEvent(LogicalKeyboardKey.arrowDown);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focusIsParked(), isTrue);

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect(_shown(tester, 'Library'), isFalse);
      expect(_focusIsParked(), isTrue);

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect(_focusIsParked(), isTrue);

      // The release that comes late, if it comes, shows nothing.
      await tester.sendKeyUpEvent(LogicalKeyboardKey.arrowDown);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect(_focusIsParked(), isTrue);

      await _press(tester, LogicalKeyboardKey.arrowDown);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focused(tester, 'Play'), isTrue);
    });

    testWidgets('the app leaving the foreground leaves the shown controls '
        'that have the focus as they are', (tester) async {
      await open(tester);
      await reveal(tester);
      addTearDown(
        () => tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        ),
      );

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focused(tester, 'Play'), isTrue);
    });

    testWidgets('a key pressed while the controls are shown with nothing '
        'focused, the release of the key that showed them being lost, moves '
        'the focus to them at once and activates nothing', (tester) async {
      await open(tester);

      // Its release never arrives.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.arrowDown);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focusIsParked(), isTrue);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await _settle(tester);
      expect(_focused(tester, 'Play'), isTrue);
      expect(log.plays, 0);

      // The press is still held on the button that has the focus now.
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await _settle(tester);
      expect(log.plays, 0);
      expect(_focused(tester, 'Play'), isTrue);
      expect(_shown(tester, 'Play'), isTrue);

      // The next press is the button's.
      await _press(tester, LogicalKeyboardKey.enter);
      expect(log.plays, 1);

      await tester.sendKeyUpEvent(LogicalKeyboardKey.arrowDown);
      await _settle(tester);
      expect(_focused(tester, 'Play'), isTrue);
    });

    testWidgets('Back on the hidden controls leaves the page, which stops '
        'the visualizer, and the focus is back where the page was entered '
        'from', (tester) async {
      await open(tester);
      expect(log.stops, 0);

      await _back(tester);
      expect($router.path, '/library');
      expect(find.byType(VisualizerSurface), findsNothing);
      expect(log.stops, 1);
      for (final label in ['Library', 'Play']) {
        expect(_shown(tester, label), isTrue, reason: label);
      }
      expect(_focused(tester, 'More'), isTrue);
    });

    testWidgets('the directions move the focus among the shown controls '
        'only, and never change the scene', (tester) async {
      await open(tester);
      await reveal(tester);

      await _press(tester, LogicalKeyboardKey.arrowRight);
      expect(_focused(tester, 'More'), isTrue);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      expect(_focused(tester, 'More'), isTrue);
      await _press(tester, LogicalKeyboardKey.arrowLeft);
      expect(_focused(tester, 'Play'), isTrue);
      await _press(tester, LogicalKeyboardKey.arrowLeft);
      expect(
        FocusManager.instance.primaryFocus?.debugLabel,
        'DirectionalSlider',
      );
      await _press(tester, LogicalKeyboardKey.arrowRight);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      expect(_focused(tester, 'More'), isTrue);

      // The button for the scenes is over the bar, and the navigation bar
      // over that.
      await _press(tester, LogicalKeyboardKey.arrowUp);
      expect(
        tester
            .widget<FocusableActionDetector>(
              find.descendant(
                of: find.byType(SceneMenuButton),
                matching: find.byType(FocusableActionDetector),
              ),
            )
            .enabled,
        isTrue,
      );
      final scenesButton = Focus.of(
        tester.element(
          find.descendant(
            of: find.byType(SceneMenuButton),
            matching: find.byType(Icon),
          ),
        ),
      );
      expect(scenesButton.hasPrimaryFocus, isTrue);
      // Up leads on over the page's own button to the navigation bar, and
      // down leads back, always to a control that is shown.
      Future<void> walk(LogicalKeyboardKey key, String to) async {
        for (var i = 0; i < 3 && !_focused(tester, to); i++) {
          await _press(tester, key);
          expect(_focusIsParked(), isFalse);
          expect(
            scenesButton.hasPrimaryFocus ||
                ['Leave', 'Library', 'Play', 'More'].any(
                  (label) => _focused(tester, label),
                ) ||
                FocusManager.instance.primaryFocus?.debugLabel ==
                    'DirectionalSlider',
            isTrue,
            reason: '${FocusManager.instance.primaryFocus}',
          );
        }
        expect(_focused(tester, to), isTrue);
      }

      await walk(LogicalKeyboardKey.arrowUp, 'Library');
      await _press(tester, LogicalKeyboardKey.arrowDown);
      expect(_focused(tester, 'Leave'), isTrue);

      expect(log.nexts + log.previouses + log.randoms, 0);
      expect(log.scenes, isEmpty);
      expect($router.path, '/cover_wall');
    });

    testWidgets('Select activates the focused control', (tester) async {
      await open(tester);
      await reveal(tester);

      await _press(tester, LogicalKeyboardKey.enter);
      expect(log.plays, 1);
      expect(_shown(tester, 'Play'), isTrue);
    });

    testWidgets('Back hides the shown controls first, and leaves the page '
        'the second time', (tester) async {
      await open(tester);
      await reveal(tester);

      await _back(tester);
      expect($router.path, '/cover_wall');
      expect(_shown(tester, 'Play'), isFalse);
      expect(_focusIsParked(), isTrue);
      expect(log.stops, 0);

      await _back(tester);
      expect($router.path, '/library');
      expect(log.stops, 1);
      expect(_focused(tester, 'More'), isTrue);
    });

    testWidgets('the page left through its own button, with the controls '
        'shown, also gives the focus back to where it was entered from', (
      tester,
    ) async {
      await open(tester);
      await reveal(tester);
      _node(tester, 'Leave').requestFocus();
      await _settle(tester);

      await _press(tester, LogicalKeyboardKey.enter);
      expect($router.path, '/library');
      expect(log.stops, 1);
      expect(_focused(tester, 'More'), isTrue);
    });

    testWidgets('the shown controls hide again when no key is pressed for a '
        'while, and every key keeps them', (tester) async {
      await open(tester);
      await reveal(tester);

      await tester.pump(_idle - const Duration(seconds: 2));
      expect(_shown(tester, 'Play'), isTrue);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      expect(_focused(tester, 'More'), isTrue);
      await tester.pump(_idle - const Duration(seconds: 2));
      expect(_shown(tester, 'Play'), isTrue);

      await tester.pump(const Duration(seconds: 2));
      await _settle(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect(_shown(tester, 'Library'), isFalse);
      expect(_focusIsParked(), isTrue);
      expect($router.path, '/cover_wall');

      // They come back with the focus where it was.
      await _press(tester, LogicalKeyboardKey.arrowDown);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focused(tester, 'Play'), isTrue);
    });

    testWidgets('the controls stay while the seek bar is adjusted, and Back '
        'gives the value up before it hides them', (tester) async {
      await open(tester);
      await reveal(tester);
      await _press(tester, LogicalKeyboardKey.arrowLeft);
      await _press(tester, LogicalKeyboardKey.enter);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      expect(DirectionalSlider.isAdjusting, isTrue);
      expect(tester.widget<Slider>(find.byType(Slider)).value, 60);

      await tester.pump(_idle * 3);
      await _settle(tester);
      expect(_shown(tester, 'Play'), isTrue);
      expect(DirectionalSlider.isAdjusting, isTrue);

      await _back(tester);
      expect(DirectionalSlider.isAdjusting, isFalse);
      expect(_shown(tester, 'Play'), isTrue);
      expect(log.commits, isEmpty);

      await _back(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect($router.path, '/cover_wall');

      await _back(tester);
      expect($router.path, '/library');
    });

    testWidgets('the controls stay while a menu is open, and Back closes the '
        'menu before it hides them', (tester) async {
      await open(tester);
      await reveal(tester);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      await _press(tester, LogicalKeyboardKey.enter);
      expect(find.text('Lyrics'), findsOneWidget);

      await tester.pump(_idle * 3);
      await _settle(tester);
      expect(find.text('Lyrics'), findsOneWidget);
      expect(_shown(tester, 'Play'), isTrue);

      await _back(tester);
      expect(find.text('Lyrics'), findsNothing);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focused(tester, 'More'), isTrue);

      await _back(tester);
      expect(_shown(tester, 'Play'), isFalse);
      expect($router.path, '/cover_wall');
    });

    testWidgets('the scenes are chosen from a menu its button opens', (
      tester,
    ) async {
      await open(tester);
      await reveal(tester);
      await _press(tester, LogicalKeyboardKey.arrowRight);
      await _press(tester, LogicalKeyboardKey.arrowUp);

      await _press(tester, LogicalKeyboardKey.enter);
      expect(find.text('Cover wall'), findsOneWidget);
      expect(find.text('Validation'), findsOneWidget);
      expect(find.text('Meadow'), findsOneWidget);

      // The first scene has the focus, and the directions move it in the
      // menu.
      await _press(tester, LogicalKeyboardKey.arrowDown);
      await _press(tester, LogicalKeyboardKey.arrowDown);
      await _press(tester, LogicalKeyboardKey.enter);
      expect(log.scenes, ['builtin:Meadow']);
      expect(find.text('Meadow'), findsNothing);
      expect(log.nexts + log.previouses + log.randoms, 0);
      expect($router.path, '/cover_wall');
      // The menu gives the focus back to its button.
      expect(_scenesButton(tester).hasPrimaryFocus, isTrue);
      expect(_shown(tester, 'Play'), isTrue);

      // So does a menu that Back closes, which chooses nothing and hides
      // nothing.
      await _press(tester, LogicalKeyboardKey.enter);
      expect(find.text('Meadow'), findsOneWidget);
      await _back(tester);
      expect(find.text('Meadow'), findsNothing);
      expect(log.scenes, ['builtin:Meadow']);
      expect(_scenesButton(tester).hasPrimaryFocus, isTrue);
      expect(_shown(tester, 'Play'), isTrue);
      expect($router.path, '/cover_wall');
    });

    testWidgets('Play/Pause plays and pauses whether the controls are hidden '
        'or shown, and leaves them as they are', (tester) async {
      await open(tester);

      await _press(tester, LogicalKeyboardKey.mediaPlayPause);
      expect(log.playPauseKeys, 1);
      expect(_shown(tester, 'Play'), isFalse);
      expect(_focusIsParked(), isTrue);

      await reveal(tester);
      await _press(tester, LogicalKeyboardKey.mediaPlayPause);
      expect(log.playPauseKeys, 2);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focused(tester, 'Play'), isTrue);
      expect(log.plays, 0);
    });

    testWidgets('the plain cover wall keeps its controls', (tester) async {
      await open(tester, visualizer: false);

      expect($router.path, '/cover_wall');
      expect(find.byType(VisualizerSurface), findsNothing);
      await tester.pump(_idle * 3);
      await _settle(tester);
      for (final label in ['Library', 'Play']) {
        expect(_shown(tester, label), isTrue, reason: label);
      }
      expect(_focusIsParked(), isFalse);

      await _back(tester);
      expect($router.path, '/library');
    });

    testWidgets('a plain cover wall with nothing of its own to focus leaves '
        'the focus on the controls around it', (tester) async {
      await open(tester, visualizer: false, leave: false);

      expect($router.path, '/cover_wall');
      await tester.pump(_idle);
      await _settle(tester);
      expect(tester.takeException(), isNull);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focusIsParked(), isFalse);
      expect(_focused(tester, 'Library'), isTrue);

      await _back(tester);
      expect($router.path, '/library');
    });

    testWidgets('a visualizer that goes away shows the controls again', (
      tester,
    ) async {
      await open(tester);
      expect(_shown(tester, 'Play'), isFalse);

      scenes.setInputs(VisualizerInputs.none);
      await _settle(tester);
      expect(find.byType(VisualizerSurface), findsNothing);
      expect(log.stops, 1);
      expect(_shown(tester, 'Play'), isTrue);
      expect(_focusIsParked(), isFalse);
      expect(_focused(tester, 'More'), isTrue);
    });
  });

  group('the visualizer page without a remote', () {
    testWidgets('never hides its controls, takes no focus for them, and '
        'leaves on the first Esc', (tester) async {
      cafeMode = false;
      $router.update('/library', null);
      $history.reset('/library');
      final log = _Log();
      final scenes = VisualizerScenesProvider.forTest(
        scenes: [_scene('Cover Wall'), _scene('Validation')],
      )..setInputs(VisualizerInputs.full);
      final tier = VisualizerTierProvider(autoLoad: false);
      final lab = _Lab();
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox());
        await tester.pump();
        $router.update('/library', null);
        $history.reset();
        scenes.dispose();
        tier.dispose();
        lab.dispose();
      });
      await tester.pumpWidget(
        _library(log: log, scenes: scenes, tier: tier, lab: lab),
      );
      await tester.pumpAndSettle();
      $push('/cover_wall');
      await _settle(tester);

      expect(find.byType(VisualizerSurface), findsOneWidget);
      expect(find.byType(DirectionalAutoHideScope), findsNothing);
      expect(
        find.ancestor(
          of: find.text('Play'),
          matching: find.byType(AnimatedOpacity),
        ),
        findsNothing,
      );
      expect(find.byType(SceneMenuButton), findsOneWidget);
      expect(DirectionalAutoHideScope.isActive.value, isFalse);
      expect(DirectionalAutoHideScope.isShown.value, isTrue);
      expect(DirectionalAutoHideScope.hide(), isFalse);

      await tester.pump(_idle * 3);
      await _settle(tester);
      expect(_focusIsParked(), isFalse);
      expect(_node(tester, 'Play').canRequestFocus, isTrue);
      await tester.tap(find.text('Play'));
      expect(log.plays, 1);

      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await _settle(tester);
      expect($router.path, '/library');
      expect(log.stops, 1);
    });
  });
}
