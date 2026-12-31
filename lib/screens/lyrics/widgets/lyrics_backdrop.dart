import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/gradient.dart';
import '../../../utils/visualizer_supported.dart';
import '../../../widgets/status_bar_style.dart';
import '../../../widgets/playback_controller/constants/playback_controller_height.dart';
import '../../../widgets/visualizer/scene_menu.dart';
import '../../../widgets/visualizer/visualizer_controller.dart';
import '../../../widgets/visualizer/visualizer_dark_theme.dart';
import '../../../widgets/visualizer/visualizer_lyrics.dart';
import '../../../widgets/visualizer/visualizer_problem.dart';
import '../../../widgets/visualizer/visualizer_surface.dart';
import '../../../providers/responsive_providers.dart';
import '../../../providers/visualizer_scenes.dart';
import '../../../providers/visualizer_tier.dart';

/// How dark the scene is made. The lyrics are white, at 63% for the lines that
/// are not sung: over a white scene that leaves them a contrast of 3.4:1, and
/// 5.7:1 for the line that is.
const _scrim = Color(0x99000000);

/// Shows the visualizer's scene behind the lyrics page, [child], if the user
/// wants that. The page draws its covers as long as no scene shows, which it
/// learns from [LyricsSceneScope].
///
/// A scene that draws the lyrics itself takes the place of the page's own.
///
/// The scene belongs to the page and not to its lyrics, so that it goes on
/// while the lyrics of another track load, and without any. A right click on
/// the page chooses the scene, or the covers.
class LyricsBackdrop extends StatefulWidget {
  const LyricsBackdrop({
    super.key,
    required this.lyrics,
    required this.child,
    this.buildSurface = visualizer,
    this.loadScene = loadInVisualizer,
    this.sendLyrics = VisualizerLyrics.sendToRust,
  });

  /// The lyrics of the song that plays; null while they load.
  final List<LyricContentLine>? lyrics;

  /// The lyrics page, or what it shows while it loads.
  final Widget child;

  /// Builds what draws the scene; the visualizer by default.
  final Widget Function(VisualizerController controller) buildSurface;

  /// Changes to the scene at a path, or has the visualizer start with it.
  final void Function(String path) loadScene;

  /// Gives the visualizer the lyrics.
  final void Function(SetVisualizerLyricsRequest request) sendLyrics;

  /// The visualizer's surface, driven by [controller].
  static Widget visualizer(VisualizerController controller) =>
      VisualizerSurface(controller: controller);

  /// Asks the visualizer for the scene at [path].
  static void loadInVisualizer(String path) =>
      LoadVisualizerPresetRequest(path: path).sendSignalToRust();

  @override
  State<LyricsBackdrop> createState() => _LyricsBackdropState();
}

class _LyricsBackdropState extends State<LyricsBackdrop> {
  final _controller = VisualizerController();
  // The page keeps its state when a scene comes or goes.
  final _pageKey = GlobalKey();
  bool _hasSurface = false;
  bool _showing = false;
  // The path of the scene that shows, or that the page waits for.
  String? _scene;
  // Whether the visualizer has a problem, and may draw nothing.
  bool _failing = false;
  // Whether the scene is to draw the lyrics, and those it failed to draw: it may
  // work again without them, and fail again with them.
  bool _drawsLyrics = false;
  List<LyricContentLine>? _failedLyrics;
  bool _syncDue = false;

  @override
  void initState() {
    super.initState();
    _controller.scenePath.addListener(_onSceneChanged);
    _controller.waiting.addListener(_onSceneChanged);
    _controller.problem.addListener(_onSceneChanged);
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  /// The surface changes the controller while the page is built or taken down
  /// as well, when nothing may be marked for a rebuild.
  void _onSceneChanged() {
    if (_syncDue) return;
    _syncDue = true;
    scheduleMicrotask(() {
      _syncDue = false;
      if (!mounted) return;
      final path = _controller.scenePath.value;
      final showing =
          _hasSurface &&
          (path == null
              ? _controller.waiting.value
              : path != kCoverWallScenePath);
      final scene = path ?? context.read<VisualizerScenesProvider>().lastScene;
      final failing = _controller.problem.value != null;
      if (showing == _showing && scene == _scene && failing == _failing) return;
      setState(() {
        if (scene != _scene) {
          _failedLyrics = null;
        } else if (failing && _drawsLyrics) {
          _failedLyrics = widget.lyrics;
        }
        _showing = showing;
        _scene = scene;
        _failing = failing;
      });
    });
  }

  /// Whether the page can have a scene. Not on the narrow layouts, which have
  /// no background, on the weakest devices, where the scene would take the
  /// lyrics' frames, or for a user who wants less motion.
  bool _hasPlaceForScene(BuildContext context) {
    final type = context.select<ResponsiveProvider, DeviceType>(
      (r) => r.getActiveDeviceType(const [
        DeviceType.band,
        DeviceType.dock,
        DeviceType.zune,
        DeviceType.tv,
      ]),
    );
    return isVisualizerSupported &&
        type != DeviceType.band &&
        type != DeviceType.dock &&
        context.select<VisualizerTierProvider, bool>(
          (p) => p.effectiveTier != VisualizerTier.t0,
        ) &&
        !MediaQuery.disableAnimationsOf(context);
  }

  void _choose(String path) {
    final scenes = context.read<VisualizerScenesProvider>();
    if (path == kCoverWallScenePath) {
      // The cover wall keeps its scene.
      scenes.setBehindLyrics(false);
      return;
    }
    widget.loadScene(path);
    if (_hasSurface) return;
    scenes.setLastScene(path);
    scenes.setBehindLyrics(true);
  }

  @override
  Widget build(BuildContext context) {
    final hasPlace = _hasPlaceForScene(context);
    final wanted =
        hasPlace &&
        context.select<VisualizerScenesProvider, bool>(
          (p) => p.behindLyrics && p.showVisualizer && p.resumesScene,
        );
    // A surface that begins waits in the dark for the scene it resumes.
    if (wanted != _hasSurface) {
      _showing = wanted;
      _failing = false;
      _failedLyrics = null;
      _scene = context.read<VisualizerScenesProvider>().lastScene;
    }
    _hasSurface = wanted;

    final page = KeyedSubtree(key: _pageKey, child: widget.child);
    return SceneMenu(
      enabled: hasPlace,
      alwaysOffersCovers: true,
      current: () => _showing ? _scene : kCoverWallScenePath,
      onChosen: _choose,
      theme: () => FluentTheme.of(_pageKey.currentContext!),
      // The page has places where it draws nothing, which take clicks too.
      child: ColoredBox(
        color: Colors.transparent,
        child: wanted ? _overScene(page) : page,
      ),
    );
  }

  Widget _overScene(Widget page) {
    final lyrics = widget.lyrics;
    // Until the lyrics are known, those of the page stay away as well.
    final drawsLyrics =
        _showing &&
        !_failing &&
        (lyrics == null
            ? _scene == kCityCraftScenePath
            : !identical(lyrics, _failedLyrics) &&
                  sceneDrawsLyrics(_scene, lyrics));
    _drawsLyrics = drawsLyrics;
    return VisualizerDarkTheme(
      child: StatusBarStyle(
        child: Stack(
          fit: StackFit.expand,
          children: [
            // Not without a scene: the page draws no covers until it has its
            // lyrics, and would be black.
            ColoredBox(color: _showing ? Colors.black : Colors.transparent),
            widget.buildSurface(_controller),
            VisualizerLyrics(
              lyrics: drawsLyrics ? lyrics ?? const [] : const [],
              send: widget.sendLyrics,
            ),
            if (_showing)
              RepaintBoundary(
                child: _Scrim(color: drawsLyrics ? null : _scrim),
              ),
            LyricsSceneScope(
              showing: _showing,
              drawsLyrics: drawsLyrics,
              child: page,
            ),
            VisualizerProblem(controller: _controller),
          ],
        ),
      ),
    );
  }
}

/// Darkens the scene under the playback controller, and all of it with [color].
class _Scrim extends StatelessWidget {
  const _Scrim({required this.color});

  final Color? color;

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: color ?? Colors.transparent,
      child: Align(
        alignment: Alignment.bottomCenter,
        child: Container(
          height: playbackControllerHeight,
          decoration: BoxDecoration(
            gradient: fadeGradient(Colors.black.withAlpha(200)),
          ),
        ),
      ),
    );
  }
}

/// Tells the lyrics page whether a scene shows behind it.
class LyricsSceneScope extends InheritedWidget {
  const LyricsSceneScope({
    super.key,
    required this.showing,
    required this.drawsLyrics,
    required super.child,
  });

  /// Whether a scene shows, and the page draws no covers.
  final bool showing;

  /// Whether the scene draws the lyrics, and the page only its back button.
  final bool drawsLyrics;

  /// Whether [context] is over a scene; not outside a [LyricsBackdrop].
  static bool showingOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<LyricsSceneScope>()?.showing ??
      false;

  /// Whether [context] is over a scene that draws the lyrics.
  static bool drawsLyricsOf(BuildContext context) =>
      context
          .dependOnInheritedWidgetOfExactType<LyricsSceneScope>()
          ?.drawsLyrics ??
      false;

  @override
  bool updateShouldNotify(LyricsSceneScope oldWidget) =>
      showing != oldWidget.showing || drawsLyrics != oldWidget.drawsLyrics;
}
