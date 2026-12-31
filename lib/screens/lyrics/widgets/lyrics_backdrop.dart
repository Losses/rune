import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/gradient.dart';
import '../../../widgets/status_bar_style.dart';
import '../../../widgets/playback_controller/constants/playback_controller_height.dart';
import '../../../widgets/visualizer/visualizer_controller.dart';
import '../../../widgets/visualizer/visualizer_dark_theme.dart';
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
/// The scene belongs to the page and not to its lyrics, so that it goes on
/// while the lyrics of another track load, and without any.
class LyricsBackdrop extends StatefulWidget {
  const LyricsBackdrop({
    super.key,
    required this.child,
    this.buildSurface = visualizer,
  });

  /// The lyrics page, or what it shows while it loads.
  final Widget child;

  /// Builds what draws the scene; the visualizer by default.
  final Widget Function(VisualizerController controller) buildSurface;

  /// The visualizer's surface, driven by [controller].
  static Widget visualizer(VisualizerController controller) =>
      VisualizerSurface(controller: controller);

  @override
  State<LyricsBackdrop> createState() => _LyricsBackdropState();
}

class _LyricsBackdropState extends State<LyricsBackdrop> {
  final _controller = VisualizerController();
  // The page keeps its state when a scene comes or goes.
  final _pageKey = GlobalKey();
  bool _hasSurface = false;
  bool _showing = false;
  bool _syncDue = false;

  @override
  void initState() {
    super.initState();
    _controller.scenePath.addListener(_onSceneChanged);
    _controller.waiting.addListener(_onSceneChanged);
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
      if (showing != _showing) setState(() => _showing = showing);
    });
  }

  /// Whether the page has a visualizer. Not on the narrow layouts, which have
  /// no background, on the weakest devices, where the scene would take the
  /// lyrics' frames, or for a user who wants less motion.
  bool _wantsSurface(BuildContext context) {
    final type = context.select<ResponsiveProvider, DeviceType>(
      (r) => r.getActiveDeviceType(const [
        DeviceType.band,
        DeviceType.dock,
        DeviceType.zune,
        DeviceType.tv,
      ]),
    );
    return type != DeviceType.band &&
        type != DeviceType.dock &&
        context.select<VisualizerScenesProvider, bool>(
          (p) => p.behindLyrics && p.showVisualizer && p.resumesScene,
        ) &&
        context.select<VisualizerTierProvider, bool>(
          (p) => p.effectiveTier != VisualizerTier.t0,
        ) &&
        !MediaQuery.disableAnimationsOf(context);
  }

  @override
  Widget build(BuildContext context) {
    final page = KeyedSubtree(key: _pageKey, child: widget.child);
    final wanted = _wantsSurface(context);
    // A surface that begins waits in the dark for the scene it resumes.
    if (wanted != _hasSurface) _showing = wanted;
    _hasSurface = wanted;
    if (!wanted) return page;

    return VisualizerDarkTheme(
      child: StatusBarStyle(
        child: Stack(
          fit: StackFit.expand,
          children: [
            // Not without a scene: the page draws no covers until it has its
            // lyrics, and would be black.
            ColoredBox(color: _showing ? Colors.black : Colors.transparent),
            widget.buildSurface(_controller),
            if (_showing) const RepaintBoundary(child: _Scrim()),
            LyricsSceneScope(showing: _showing, child: page),
            VisualizerProblem(controller: _controller),
          ],
        ),
      ),
    );
  }
}

/// Darkens the scene for the lyrics, and more so under the playback controller.
class _Scrim extends StatelessWidget {
  const _Scrim();

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: _scrim,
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
    required super.child,
  });

  /// Whether a scene shows, and the page draws no covers.
  final bool showing;

  /// Whether [context] is over a scene; not outside a [LyricsBackdrop].
  static bool showingOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<LyricsSceneScope>()?.showing ??
      false;

  @override
  bool updateShouldNotify(LyricsSceneScope oldWidget) =>
      showing != oldWidget.showing;
}
