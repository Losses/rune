import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'app_drop_target.dart';
import 'package:fast_file_picker/fast_file_picker.dart';

import '../../main.dart';

import '../../config/route_paths.dart';

import '../../utils/kept_clear.dart';
import '../../utils/query_list.dart';
import '../../utils/playing_item.dart';
import '../../utils/filter_audio_files.dart';
import '../../utils/is_cover_art_wall_layout.dart';
import '../../utils/api/operate_playback_with_mix_query.dart';
import '../../screens/bsod/bsod.dart';
import '../../screens/lyrics/widgets/lyrics_layout.dart'
    show shouldUseOverlayBackButton;
import '../../widgets/navigation_bar/flip_animation.dart';
import '../../widgets/navigation_bar/navigation_bar.dart';
import '../../widgets/navigation_bar/navigation_back_button.dart';
import '../../widgets/banding_animation/branding_animation.dart';
import '../../widgets/playback_controller/cover_art_disk.dart';
import '../../widgets/playback_controller/native_spectrum_underlay.dart';
import '../../widgets/playback_controller/playback_controller.dart';
import '../../widgets/status_bar_style.dart';

import '../../providers/crash.dart';
import '../../providers/status.dart';
import '../../providers/router_path.dart';
import '../../providers/library_open_state.dart';
import '../../providers/responsive_providers.dart';
import '../visualizer/visualizer_dark_theme.dart';
import '../visualizer/lab/lab_mode_builder.dart';
import '../../providers/visualizer_lab.dart';
import '../../providers/visualizer_scenes.dart';

import '../../bindings/bindings.dart';

import 'rune_stack.dart';
import 'scale_fade_container.dart';
import 'startup_open_ring.dart';
import 'static_content_snapshot.dart';

/// Repaint boundary keys exposed so idle flyouts can composite a lossless
/// snapshot of the layers behind them without re-running BackdropFilter blur
/// on every frame during playback.
final GlobalKey mainContentRepaintKey = GlobalKey(
  debugLabel: 'mainContentRepaintKey',
);
final GlobalKey navigationBarRepaintKey = GlobalKey(
  debugLabel: 'navigationBarRepaintKey',
);
final GlobalKey playbackControllerRepaintKey = GlobalKey(
  debugLabel: 'playbackControllerRepaintKey',
);
bool isMainContentBehindChrome = false;

class RuneRouterFrameImplementation extends StatefulWidget {
  const RuneRouterFrameImplementation({super.key, required this.child});

  /// True while at least one Cosmos Hero pop transition is actively reversing
  /// so chrome stays above the shrinking Cosmos card until all pops finish.
  static final ValueNotifier<bool> cosmosHeroPopInProgress =
      ValueNotifier<bool>(false);

  static final Set<Object> _activeCosmosHeroPops = <Object>{};
  static bool _cosmosHeroPopNotifyScheduled = false;

  static bool get isCosmosHeroPopActive =>
      _activeCosmosHeroPops.isNotEmpty || cosmosHeroPopInProgress.value;

  static void _publishCosmosHeroPopState() {
    final active = _activeCosmosHeroPops.isNotEmpty;
    if (SchedulerBinding.instance.schedulerPhase ==
        SchedulerPhase.persistentCallbacks) {
      if (!_cosmosHeroPopNotifyScheduled) {
        _cosmosHeroPopNotifyScheduled = true;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          _cosmosHeroPopNotifyScheduled = false;
          cosmosHeroPopInProgress.value = _activeCosmosHeroPops.isNotEmpty;
        });
      }
      return;
    }
    cosmosHeroPopInProgress.value = active;
  }

  /// Marks [token] as an active Cosmos Hero pop transition.
  static void beginCosmosHeroPop(Object token) {
    if (_activeCosmosHeroPops.add(token)) {
      _publishCosmosHeroPopState();
    }
  }

  /// Releases [token] and drops [cosmosHeroPopInProgress] once empty.
  static void endCosmosHeroPop(Object token) {
    if (_activeCosmosHeroPops.remove(token)) {
      _publishCosmosHeroPopState();
    }
  }

  final Widget child;

  @override
  State<RuneRouterFrameImplementation> createState() =>
      _RuneRouterFrameImplementationState();
}

class _RuneRouterFrameImplementationState
    extends State<RuneRouterFrameImplementation> {
  final _playbackControllerKey = GlobalKey();
  final _navigationBarKey = GlobalKey();
  final _mainContentKey = GlobalKey();

  /// Whether the one-shot startup branding animation is still shown.
  ///
  /// The branding animation only plays once per app launch. Keeping it mounted
  /// after it finished would leave an invisible layer in the tree that keeps
  /// scheduling frames (its lens flare used to tick every 16ms), so it is
  /// removed as soon as it completes.
  late bool _showBrandingAnimation;
  late bool _mainContentMounted;
  late bool _mainContentRevealed;
  bool _baseMainContentBehindChrome = false;
  bool _labMode = false;
  bool _showDisk = false;
  bool _pendingBaseBehindChrome = false;
  bool _pendingLabMode = false;
  bool _pendingShowDisk = false;
  bool _chromeSyncScheduled = false;
  bool _holdingCosmosPopChrome = false;
  String? _lastPath;

  void _syncChromeState() {
    final mainContentBehindChrome =
        _baseMainContentBehindChrome ||
        _holdingCosmosPopChrome ||
        RuneRouterFrameImplementation.isCosmosHeroPopActive;
    isMainContentBehindChrome = mainContentBehindChrome;
    NativeSpectrumUnderlayController.instance.updateChromeState(
      mainContentBehindChrome: mainContentBehindChrome,
      labMode: _labMode,
      showDisk: _showDisk,
    );
  }

  @override
  void initState() {
    super.initState();
    _showBrandingAnimation = !disableBrandingAnimation;
    _mainContentMounted = disableBrandingAnimation;
    _mainContentRevealed = disableBrandingAnimation;
    RuneRouterFrameImplementation.cosmosHeroPopInProgress.addListener(
      _syncChromeState,
    );
  }

  @override
  void dispose() {
    RuneRouterFrameImplementation.cosmosHeroPopInProgress.removeListener(
      _syncChromeState,
    );
    super.dispose();
  }

  void _handleBrandingMainMount() {
    if (!mounted || _mainContentMounted) {
      return;
    }
    setState(() {
      _mainContentMounted = true;
    });
  }

  void _handleBrandingMainReveal() {
    if (!mounted || (_mainContentMounted && _mainContentRevealed)) {
      return;
    }
    setState(() {
      _mainContentMounted = true;
      _mainContentRevealed = true;
    });
  }

  void _handleBrandingAnimationCompleted() {
    if (!mounted) {
      return;
    }
    if (!_showBrandingAnimation &&
        _mainContentMounted &&
        _mainContentRevealed) {
      return;
    }
    setState(() {
      _showBrandingAnimation = false;
      _mainContentMounted = true;
      _mainContentRevealed = true;
    });
  }

  @override
  Widget build(BuildContext context) {
    final currentPath = $router.path;
    if (currentPath == '/') {
      _lastPath = currentPath;
      _holdingCosmosPopChrome = false;
      return widget.child;
    }

    final library = Provider.of<LibraryOpenStateProvider>(context);
    final r = Provider.of<ResponsiveProvider>(context);
    final crash = Provider.of<CrashProvider>(context);

    final isCar = r.smallerOrEqualTo(DeviceType.car, false);
    final isZune = r.smallerOrEqualTo(DeviceType.zune, false);
    final diskOnRight = r.smallerOrEqualTo(DeviceType.car, false);

    final showDisk = isZune || isCar;

    if (crash.report != null) {
      _lastPath = currentPath;
      _holdingCosmosPopChrome = false;
      // The report is on a dark background in both themes.
      return StatusBarStyle(
        brightness: Brightness.dark,
        child: Bsod(report: crash.report!),
      );
    }

    if (!library.hasOpenLibrary) {
      _lastPath = currentPath;
      _holdingCosmosPopChrome = false;
      return library.isOpeningAtStartup
          ? const StartupOpenRing()
          : Container();
    }

    final path = Provider.of<RouterPathProvider>(context).path;
    if (_lastPath == historyCosmosRoute && path == historyRoute) {
      _holdingCosmosPopChrome = true;
    }
    _lastPath = path;
    final mainContentInvalidationKey = context.select<
      PlaybackStatusProvider,
      ({String? item, PlaybackState state})
    >(
      (p) => (item: p.playbackStatus.item, state: p.playbackStatus.state),
    );
    final mainContent = KeyedSubtree(
      key: _mainContentKey,
      child: RepaintBoundary(
        key: mainContentRepaintKey,
        child: FocusTraversalOrder(
          order: const NumericFocusOrder(2),
          child: StaticContentSnapshot(
            path: path,
            invalidationKey: mainContentInvalidationKey,
            child: widget.child,
          ),
        ),
      ),
    );

    final isSpecialLayout = isCoverArtWallLayout(path);
    final isCosmos = path == historyCosmosRoute;
    final hideOverlayNavigationBar =
        path == '/lyrics' && shouldUseOverlayBackButton(r);
    final labMode = watchVisualizerLabMode(context);
    final keptClear = context.keptClear;
    final appTheme = FluentTheme.of(context);

    final showsScenes =
        path == '/cover_wall' ||
        (path == '/lyrics' &&
            context.select<VisualizerScenesProvider, bool>(
              (p) => p.behindLyrics,
            ));

    // The page behind the chrome is dark on the Cosmos, and on the cover wall
    // and the lyrics page while they show a scene; the chrome over it is dark
    // as well. The scene's theme is the inner one: a theme between it and the
    // chrome would hide it.
    Widget chromeTheme({required bool darkCosmos, required Widget child}) =>
        FluentTheme(
          data: darkCosmos ? darkVariantOf(appTheme) : appTheme,
          child: VisualizerDarkTheme(
            enabled: showsScenes,
            child: child,
          ),
        );

    final baseBehindChrome = isSpecialLayout || isCosmos;
    _pendingBaseBehindChrome = baseBehindChrome;
    _pendingLabMode = labMode;
    _pendingShowDisk = showDisk;
    if (!_chromeSyncScheduled &&
        (_pendingBaseBehindChrome != _baseMainContentBehindChrome ||
            _pendingLabMode != _labMode ||
            _pendingShowDisk != _showDisk ||
            _holdingCosmosPopChrome)) {
      _chromeSyncScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _chromeSyncScheduled = false;
        if (!mounted) return;
        _baseMainContentBehindChrome = _pendingBaseBehindChrome;
        _labMode = _pendingLabMode;
        _showDisk = _pendingShowDisk;
        final wasHoldingCosmosPopChrome = _holdingCosmosPopChrome;
        _holdingCosmosPopChrome = false;
        final heroPopActive =
            RuneRouterFrameImplementation.isCosmosHeroPopActive;
        _syncChromeState();
        if (wasHoldingCosmosPopChrome && !heroPopActive) {
          setState(() {});
        }
      });
    }

    return AppDropTarget(
      onDragDone: (detail) {
        final files = detail.files
            .map((xfile) => FastFilePickerPath.fromPath(xfile.name, xfile.path))
            .toList();
        if (files.isEmpty) return;

        safeOperatePlaybackWithMixQuery(
          context: context,
          queries: QueryList(),
          playbackMode: null,
          hintPosition: -1,
          initialPlaybackId: null,
          instantlyPlay: true,
          operateMode: PlaylistOperateMode.replace,
          fallbackPlayingItems: filterAudioFiles(
            files,
          ).map(PlayingItem.independentFile).toList(),
        );
      },
      child: Stack(
        children: [
          if (_showBrandingAnimation)
            BrandingAnimation(
              key: const ValueKey('branding_animation'),
              onMainMount: _handleBrandingMainMount,
              onMainReveal: _handleBrandingMainReveal,
              onCompleted: _handleBrandingAnimationCompleted,
            ),
          if (_mainContentMounted)
            ScaleFadeContainer(
              key: const ValueKey('main_content_scale_fade'),
              revealed: _mainContentRevealed,
              duration: disableBrandingAnimation
                  ? const Duration(milliseconds: 200)
                  : const Duration(milliseconds: 500),
              child: FlipAnimationContext(
              child: FocusTraversalGroup(
                policy: OrderedTraversalPolicy(),
                child: ValueListenableBuilder<bool>(
                  valueListenable:
                      RuneRouterFrameImplementation.cosmosHeroPopInProgress,
                  builder: (context, cosmosHeroPopPending, _) {
                    final popChromeActive =
                        _holdingCosmosPopChrome || cosmosHeroPopPending;
                    final mainContentBehindChrome =
                        baseBehindChrome || popChromeActive;
                    final cosmosDarkChrome =
                        (isCosmos || popChromeActive) &&
                        !appTheme.brightness.isDark;
                    final playbackController = KeyedSubtree(
                      key: _playbackControllerKey,
                      child: RepaintBoundary(
                        key: playbackControllerRepaintKey,
                        child: chromeTheme(
                          darkCosmos: cosmosDarkChrome,
                          child: const FocusTraversalOrder(
                            order: NumericFocusOrder(3),
                            child: PlaybackController(),
                          ),
                        ),
                      ),
                    );
                    return RuneStack(
                  alignment: diskOnRight
                      ? Alignment.centerRight
                      : Alignment.bottomCenter,
                  children: [
                    if (mainContentBehindChrome && !showDisk) mainContent,
                    // Always keep the PlaybackController in the widget tree
                    // but make it visible only when needed
                    if (!showDisk)
                      Visibility(
                        visible: true, // Always in the tree
                        maintainState: true, // Keep the state
                        // In the lab mode the controller moves to the top of
                        // the window. It is the same widget, so it plays on.
                        // At the bottom it stays above Android's navigation
                        // bar, and runs under the home indicator on iOS.
                        child: AnimatedAlign(
                          alignment: labMode
                              ? Alignment.topCenter
                              : Alignment.bottomCenter,
                          duration: labModeDuration,
                          curve: labModeCurve,
                          child: AnimatedPadding(
                            padding: EdgeInsets.only(
                              top: labMode ? keptClear.top : 0,
                              bottom: labMode ? 0 : keptClear.bottom,
                            ),
                            duration: labModeDuration,
                            curve: labModeCurve,
                            child: playbackController,
                          ),
                        ),
                      ),
                    if (!hideOverlayNavigationBar)
                      KeyedSubtree(
                        key: _navigationBarKey,
                        child: FocusTraversalOrder(
                          order: const NumericFocusOrder(1),
                          child: DeviceTypeBuilder(
                          deviceType: const [
                            DeviceType.band,
                            DeviceType.dock,
                            DeviceType.tv,
                          ],
                          builder: (context, activeBreakpoint) {
                            final isSmallView =
                                activeBreakpoint == DeviceType.band ||
                                activeBreakpoint == DeviceType.dock;

                            if (!isSmallView) {
                              // The bar slides out through the top of the
                              // window in the lab mode.
                              return LabModeBuilder(
                                builder: (context, value, on, child) =>
                                    IgnorePointer(
                                      ignoring: on,
                                      child: Transform.translate(
                                        offset: Offset(
                                          0,
                                          -value * (240 + keptClear.top),
                                        ),
                                        child: child,
                                      ),
                                    ),
                                child: chromeTheme(
                                  darkCosmos: cosmosDarkChrome,
                                  child: RepaintBoundary(
                                    key: navigationBarRepaintKey,
                                    child: StaticContentSnapshot(
                                      path: path,
                                      ignoreRouteAllowlist: true,
                                      invalidationKey: path,
                                      child: NavigationBar(path: path),
                                    ),
                                  ),
                                ),
                              );
                            }

                            return Positioned(
                              top: -12 + keptClear.top,
                              left: -12 + keptClear.left,
                              child: chromeTheme(
                                darkCosmos: cosmosDarkChrome,
                                child: const NavigationBackButton(),
                              ),
                            );
                          },
                        ),
                      ),
                    ),
                    if (!(mainContentBehindChrome && !showDisk)) mainContent,
                    if (showDisk)
                      const BlockHitTestStack(
                        child: FocusTraversalOrder(
                          order: NumericFocusOrder(4),
                          child: CoverArtDisk(),
                        ),
                      ),
                  ],
                );
                  },
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
