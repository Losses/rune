import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/router_path.dart';
import '../../providers/status.dart';
import '../../utils/api/history/cosmos_library.dart';
import '../../utils/api/operate_playback_with_mix_query.dart';
import '../../utils/dialogs/information/error.dart';
import '../../utils/l10n.dart';
import '../../utils/playing_item.dart';
import '../../utils/query_list.dart';
import '../../utils/router/router_transition_parameter.dart';
import '../../widgets/navigation_bar/page_chrome.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../widgets/no_shortcuts.dart';
import '../../widgets/router/rune_router_frame_implementation.dart';
import '../../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart'
    show isCosmosHeroTransition;
import '../../widgets/visualizer/visualizer_dark_theme.dart';
import 'cosmos/cosmos_camera.dart';
import 'cosmos/cosmos_controller.dart';
import 'cosmos/cosmos_controls.dart';
import 'cosmos/cosmos_map.dart';
import 'cosmos/cosmos_panel.dart';
import 'cosmos/cosmos_sky.dart';
import 'history_entity_flyout.dart';
import 'history_route_parameters.dart';
import 'widgets/cosmos_preview.dart'
    show
        CosmosHeroSurface,
        CosmosPreviewData,
        CosmosSkyHeroBridge,
        cosmosHeroFlightShuttle,
        kCosmosBackdropColor,
        kCosmosHeroTag,
        kCosmosStagePose;
import 'widgets/cosmos_sidebar.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

/// A library map whose star brightness and listening journeys follow the
/// History period. Deep links can focus a track, a day, or a sidebar browser.
class HistoryCosmosPage extends StatefulWidget {
  const HistoryCosmosPage({
    super.key,
    this.library = const CosmosLibrary(),
    this.parameter,
    this.isHeroTransition,
  });

  final CosmosLibrary library;
  final HistoryCosmosParameter? parameter;
  final bool? isHeroTransition;

  @override
  State<HistoryCosmosPage> createState() => _HistoryCosmosPageState();
}

class _HistoryCosmosPageState extends State<HistoryCosmosPage>
    with
        TickerProviderStateMixin,
        HistoryScopedLoaderMixin<HistoryCosmosPage, CosmosMap> {
  static const _sidebarInterval = Interval(
    0.0,
    300 / 333,
    curve: HistoryMetro.ease,
  );
  static const _identityInterval = Interval(
    33 / 333,
    300 / 333,
    curve: HistoryMetro.ease,
  );
  static const _controlsInterval = Interval(
    66 / 333,
    1.0,
    curve: HistoryMetro.ease,
  );

  HistoryCosmosParameter? _parameter;
  int? _source;
  String? _requestedDay;
  CosmosInitResponse? _cachedResponse;
  CosmosPreviewData? _previewData;
  CosmosMap? _cachedMap;
  CosmosMap? _mapPreviewSource;
  CosmosPreviewData? _mapPreviewData;
  CosmosMap? _stageMap;
  GlobalKey<_StageState> _stageKey = GlobalKey<_StageState>();
  final _livePose = ValueNotifier<CosmosCameraPose?>(null);
  late final AnimationController _entranceController;
  late final AnimationController _hudRevealController;
  Animation<double>? _routeAnimation;
  bool _hasEntered = false;
  bool _awaitingInterruptedPopReveal = false;
  int _revealGeneration = 0;
  bool _isHeroTransition = true;
  final Object _popChromeToken = Object();
  CosmosSessionState? _savedSession;
  (HistoryPeriodScope, String, int)? _savedSessionKey;

  GlobalKey<_StageState> _keyForMap(CosmosMap map) {
    if (_stageMap == null) {
      _stageMap = map;
    } else if (!identical(_stageMap, map)) {
      final status = _routeAnimation?.status;
      final animating =
          status != null &&
          status != AnimationStatus.completed &&
          status != AnimationStatus.dismissed;
      _stageMap = map;
      if (!animating) {
        // Keep the live Stage (and its Hero/CosmosSky GlobalKey) mounted
        // while a Hero flight is active so the shuttle never loses its host.
        _stageKey = GlobalKey<_StageState>();
      }
    }
    return _stageKey;
  }

  @override
  void initState() {
    super.initState();
    _entranceController = AnimationController(
      vsync: this,
      duration: HistoryMetro.cosmosEntranceTotalDuration,
    );
    _hudRevealController = AnimationController(
      vsync: this,
      duration: HistoryMetro.cosmosEntranceTotalDuration,
    );
  }

  void _syncPopChrome(AnimationStatus status) {
    if (!_isHeroTransition) return;
    if (status == AnimationStatus.reverse) {
      RuneRouterFrameImplementation.beginCosmosHeroPop(_popChromeToken);
    } else if (status == AnimationStatus.forward ||
        status == AnimationStatus.dismissed ||
        status == AnimationStatus.completed) {
      RuneRouterFrameImplementation.endCosmosHeroPop(_popChromeToken);
    }
  }

  void _handleRouteStatus(AnimationStatus status) {
    if (!mounted) return;
    _syncPopChrome(status);
    if (!_isHeroTransition) {
      _hasEntered = true;
      _awaitingInterruptedPopReveal = false;
      _entranceController.value = 1.0;
      _hudRevealController.value = 1.0;
      return;
    }
    if (status == AnimationStatus.reverse ||
        status == AnimationStatus.dismissed) {
      _awaitingInterruptedPopReveal = _hasEntered;
      _hudRevealController.value = 0.0;
    } else if (status == AnimationStatus.completed) {
      _hasEntered = true;
      _awaitingInterruptedPopReveal = false;
      final reduced =
          MediaQuery.disableAnimationsOf(context) ||
          MediaQuery.accessibleNavigationOf(context);
      if (reduced) {
        _entranceController.value = 1.0;
        _hudRevealController.value = 1.0;
      } else {
        if (_entranceController.value < 1.0) {
          unawaited(_entranceController.forward(from: 0.0));
        }
        if (_hudRevealController.value < 1.0) {
          unawaited(_hudRevealController.forward(from: 0.0));
        }
      }
    } else if (status == AnimationStatus.forward &&
        ((_routeAnimation?.value ?? 0.0) == 0.0 || !_hasEntered)) {
      _hasEntered = false;
      _awaitingInterruptedPopReveal = false;
      _entranceController.value = 0.0;
      _hudRevealController.value = 0.0;
      _revealGeneration++;
    }
  }

  @override
  void dispose() {
    RuneRouterFrameImplementation.endCosmosHeroPop(_popChromeToken);
    _routeAnimation?.removeStatusListener(_handleRouteStatus);
    _entranceController.dispose();
    _hudRevealController.dispose();
    _livePose.dispose();
    super.dispose();
  }

  // Keep this exploration session stable while listening. A new projection
  // would reset the camera, selected track and any active journey.
  @override
  bool get reloadsOnHistoryChange => false;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.cosmosInitRequest;

  @override
  void didChangeDependencies() {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final generation = scopeProvider.libraryGeneration;
    if (_source == null) {
      final routeSettings = ModalRoute.of(context)?.settings;
      final rawArgs = routeSettings?.arguments ?? $router.parameter;
      _parameter =
          widget.parameter ??
          extractHistoryRouteParameter<HistoryCosmosParameter>(rawArgs);
      _isHeroTransition =
          widget.isHeroTransition ??
          (routeSettings == null
              ? true
              : isCosmosHeroTransition(
                  routeSettings,
                  getRouterTransitionParameter(),
                ));
    } else if (_source != generation) {
      // Numeric file IDs are scoped to one catalog.
      _parameter = null;
      _cachedResponse = null;
      _previewData = null;
      _cachedMap = null;
      _mapPreviewSource = null;
      _mapPreviewData = null;
      _savedSession = null;
      _livePose.value = null;
    }
    _source = generation;
    final sessionKey = (
      scopeProvider.scope,
      scopeProvider.todayLocalDate,
      generation,
    );
    if (_savedSessionKey != sessionKey) {
      _savedSessionKey = sessionKey;
      _savedSession = scopeProvider.savedCosmosSession(
        scopeProvider.scope,
        scopeProvider.todayLocalDate,
        generation: generation,
      );
    }
    super.didChangeDependencies();
    final routeAnimation = ModalRoute.of(context)?.animation;
    if (!identical(routeAnimation, _routeAnimation)) {
      RuneRouterFrameImplementation.endCosmosHeroPop(_popChromeToken);
      _routeAnimation?.removeStatusListener(_handleRouteStatus);
      _routeAnimation = routeAnimation;
      _routeAnimation?.addStatusListener(_handleRouteStatus);
      if (routeAnimation != null) {
        if (!_isHeroTransition) {
          _hasEntered = true;
          _awaitingInterruptedPopReveal = false;
          _entranceController.value = 1.0;
          _hudRevealController.value = 1.0;
        } else if (routeAnimation.status == AnimationStatus.reverse) {
          _syncPopChrome(AnimationStatus.reverse);
          _hudRevealController.value = 0.0;
        } else if (routeAnimation.status == AnimationStatus.completed) {
          _hasEntered = true;
          _awaitingInterruptedPopReveal = false;
          _entranceController.value = 1.0;
          _hudRevealController.value = 1.0;
        } else if (!_hasEntered ||
            (routeAnimation.status == AnimationStatus.forward &&
                routeAnimation.value == 0.0)) {
          _hasEntered = false;
          _awaitingInterruptedPopReveal = false;
          _entranceController.value = 0.0;
          _hudRevealController.value = 0.0;
        }
      }
    }
    final cached = scopeProvider.cachedCosmosPreview(
      scopeProvider.scope,
      scopeProvider.todayLocalDate,
    );
    if (!identical(cached, _cachedResponse)) {
      _cachedResponse = cached;
      _previewData = cached == null ? null : CosmosPreviewData.decode(cached);
    }
    _cachedMap ??= scopeProvider.cachedCosmosMap(
      scopeProvider.scope,
      scopeProvider.todayLocalDate,
    );
    // Only a populated stage owns a controller that can refresh in place.
    // A midnight during the first request must invalidate its older result.
    if ((data == null || data!.length == 0) &&
        _requestedDay != scopeProvider.todayLocalDate &&
        ModalRoute.isCurrentOf(context) != false) {
      reloadHistoryData(notify: false);
    }
  }

  @override
  Future<CosmosMap> loadHistoryData(HistoryPeriodScope scope) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final today = scopeProvider.todayLocalDate;
    _requestedDay = today;
    final response = await widget.library.map(scope, today, 0);
    final map = await CosmosMap.fromSignal(response);
    if (mounted) {
      _cachedMap = map;
      scopeProvider.cacheCosmosPreview(scope, today, response);
      scopeProvider.cacheCosmosMap(scope, today, map);
    }
    return map;
  }

  List<CosmosPosition> _initialHighlights(
    CosmosMap? map, {
    int? preferredFileId,
  }) {
    if (map != null && map.length > 0) {
      final preferredIndex = preferredFileId == null
          ? null
          : map.indexOf(preferredFileId);
      final seed = preferredIndex ?? map.brightest;
      final nearby = map.nearby(seed);
      return [
        map.position(seed),
        if (nearby.isNotEmpty) map.position(nearby.first),
      ];
    }
    return _previewData?.initialHighlights ?? const [];
  }

  CosmosAccess _access(BuildContext context) {
    bool has(RequestCapability Function(RequestCapabilities) select) =>
        libraryRequestAvailable(context, select, listen: true);
    return (
      metadata: has((p) => p.fetchMediaFileByIdsRequest),
      resolve: has((p) => p.historyArtworkRequest),
      steering: has((p) => p.cosmosNearbyRequest),
      playlists:
          has((p) => p.fetchAllPlaylistsRequest) &&
          has((p) => p.fetchPlaylistOccurrencesRequest),
      months: has((p) => p.cosmosMonthlyJourneyRequest),
      history: has((p) => p.historyDeepPageRequest),
      playback: historyPlaybackAvailable(context),
    );
  }

  CosmosPreviewData _resolvePreviewData(CosmosMap? effectiveMap) {
    if (effectiveMap != null && effectiveMap.length > 0) {
      if (!identical(effectiveMap, _mapPreviewSource)) {
        _mapPreviewSource = effectiveMap;
        _mapPreviewData = CosmosPreviewData.fromMap(effectiveMap);
      }
      return _mapPreviewData!;
    }
    return _previewData ?? const CosmosPreviewData(0, []);
  }

  @override
  Widget build(BuildContext context) {
    final map = data;
    final today = context.select<HistoryScopeProvider, String>(
      (scope) => scope.todayLocalDate,
    );
    final access = _access(context);
    final s = S.of(context);
    final appTheme = FluentTheme.of(context);
    final darkTheme = appTheme.brightness.isDark
        ? appTheme
        : darkVariantOf(appTheme);
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    final effectiveMap = (map != null && map.length > 0) ? map : _cachedMap;
    final hasMap = effectiveMap != null && effectiveMap.length > 0;
    final heroData = _resolvePreviewData(effectiveMap);
    final hasPreview = heroData.stars.isNotEmpty;
    // On full layouts the pane reaches above the pivot. Rune's smaller
    // layouts keep their shared back button and cover disk clear as usual.
    // Include hasPreview so the Hero destination rect does not jump down
    // when the full map finishes loading after frame 0.
    final overPivot =
        (hasMap || hasPreview) &&
        !context.watch<ResponsiveProvider>().smallerOrEqualTo(
          DeviceType.car,
          false,
        );
    return FluentTheme(
      data: darkTheme,
      child: Builder(
        builder: (context) {
          final m = HistoryMetro.of(context);
          final routeAnimation = ModalRoute.of(context)?.animation;
          Widget buildBackdrop(
            bool showStars, {
            double starOpacity = 1.0,
            required CosmosCameraPose pose,
          }) => CosmosHeroSurface(
            data: heroData,
            ink: m.ink,
            accent: m.accent,
            highContrast: m.highContrast,
            pose: pose,
            poseResolver: () =>
                _stageKey.currentState?.currentPose ??
                _livePose.value ??
                pose,
            showStars: showStars,
            starOpacity: starOpacity,
          );
          final pageContent = PageContentFrame(
            top: !overPivot,
            bottom: false,
            builder: (context) {
                final chrome = pageChromeOf(context);
                final mediaPadding = MediaQuery.paddingOf(context);
                final bottomInset = chrome.controller + mediaPadding.bottom;
                return Padding(
                  padding: getScrollContainerPadding(
                    context,
                    bottom: false,
                  ).copyWith(top: mediaPadding.top),
                  child: MediaQuery.removePadding(
                    context: context,
                    removeLeft: true,
                    removeTop: true,
                    removeRight: true,
                    removeBottom: true,
                    child: LayoutBuilder(
                      builder: (context, constraints) {
                        final stageSize = constraints.biggest;
                        final stageLayout = CosmosPaneLayout.forSize(
                          stageSize.width,
                          stageSize.height,
                          open: false,
                          twoColumns: false,
                        );
                        final rotated =
                            stageSize.width < 150 && stageSize.height >= 260;
                        final targetTopInset = rotated
                            ? 0.0
                            : math.min(
                                overPivot ? chrome.header : 0.0,
                                stageSize.height,
                              );
                        final targetBottomInset = rotated
                            ? 0.0
                            : math.min(
                                bottomInset,
                                math.max(0.0, stageSize.height - targetTopInset),
                              );
                        final targetTitleSpace = _cosmosTitleSpace(
                          context: context,
                          width: math.max(0.0, stageSize.width - stageLayout.inset),
                          usableHeight: math.max(
                            0.0,
                            stageSize.height -
                                targetTopInset -
                                targetBottomInset,
                          ),
                          overlay: stageLayout.overlay,
                        );
                        final heroTopOffset = targetTitleSpace > 0
                            ? math.min(
                                targetTopInset + targetTitleSpace,
                                stageSize.height,
                              )
                            : 0.0;
                        final skyBoxSize = Size(
                          stageSize.width,
                          math.max(0.0, stageSize.height - heroTopOffset),
                        );
                        final now = context
                            .read<PlaybackStatusProvider?>()
                            ?.playingItem;
                        final explicitFocus =
                            _parameter?.focusFileId != null ||
                            (_parameter?.focusTrackKey?.isNotEmpty ?? false);
                        final preferredFileId = explicitFocus
                            ? _parameter?.focusFileId
                            : now?.inLibrary;
                        final savedSession = _savedSession;
                        final canRestoreCamera =
                            savedSession?.cameraState != null &&
                            (!explicitFocus ||
                                (_parameter?.focusFileId != null &&
                                    _parameter?.focusFileId ==
                                        savedSession?.selectedFileId) ||
                                (_parameter?.focusTrackKey != null &&
                                    _parameter?.focusTrackKey ==
                                        savedSession?.selectedTrackKey));
                        final targetPose = canRestoreCamera
                            ? savedSession!.cameraState!.pose
                            : CosmosCamera.computeInitialPose(
                                _initialHighlights(
                                  effectiveMap,
                                  preferredFileId: preferredFileId,
                                ),
                                skyBoxSize,
                                hudInset: stageLayout.inset,
                                topInset: targetTitleSpace > 0
                                    ? 0.0
                                    : targetTopInset,
                                bottomInset: targetBottomInset,
                              );
                        Widget buildContent({
                          double hudOpacity = 1.0,
                          double sidebarProgress = 1.0,
                          double sidebarOpacity = 1.0,
                          double identityProgress = 1.0,
                          double identityOpacity = 1.0,
                          double controlsProgress = 1.0,
                          double controlsOpacity = 1.0,
                          bool skySettled = true,
                          double popExit = 1.0,
                        }) => !hasMap
                            ? (isLoading && hasPreview
                                  ? const SizedBox.expand()
                                  : Opacity(
                                      opacity: hudOpacity,
                                      child: SingleChildScrollView(
                                        primary: false,
                                        padding: EdgeInsets.fromLTRB(
                                          12,
                                          12,
                                          12,
                                          12 + bottomInset,
                                        ),
                                        child: HistoryEntrance(
                                          child: HistoryRawStateBanner(
                                            isUnavailable: !isRequestAvailable,
                                            isLoading: isLoading,
                                            error: loadError,
                                            isEmpty: map != null,
                                            emptyMessage:
                                                s.historyCosmosNoTracks,
                                            onRetry: retryHistoryLoad,
                                          ),
                                        ),
                                      ),
                                    ))
                            : _Stage(
                                key: _keyForMap(effectiveMap),
                                header: overPivot ? chrome.header : 0,
                                bottomInset: bottomInset,
                                map: effectiveMap,
                                parameter: _parameter,
                                library: widget.library,
                                scope: activeScope!,
                                today: today,
                                access: access,
                                initialPose: targetPose,
                                savedCameraState: canRestoreCamera
                                    ? savedSession!.cameraState
                                    : null,
                                savedSession:
                                    (!explicitFocus || canRestoreCamera)
                                    ? savedSession
                                    : null,
                                poseNotifier: _livePose,
                                useHero:
                                    _isHeroTransition &&
                                    !reduced &&
                                    routeAnimation != null,
                                skySettled: skySettled,
                                revealGeneration: _revealGeneration,
                                popExit: popExit,
                                hudOpacity: hudOpacity,
                                sidebarProgress: sidebarProgress,
                                sidebarOpacity: sidebarOpacity,
                                identityProgress: identityProgress,
                                identityOpacity: identityOpacity,
                                controlsProgress: controlsProgress,
                                controlsOpacity: controlsOpacity,
                              );
                        if (reduced ||
                            routeAnimation == null ||
                            !_isHeroTransition) {
                          if (hasMap) return buildContent();
                          return Stack(
                            fit: StackFit.expand,
                            children: [
                              Positioned.fill(
                                top: heroTopOffset,
                                child: IgnorePointer(
                                  child: reduced || !_isHeroTransition
                                      ? buildBackdrop(
                                          hasPreview,
                                          pose: targetPose,
                                        )
                                      : ValueListenableBuilder<
                                          CosmosCameraPose?
                                        >(
                                          valueListenable: _livePose,
                                          builder: (context, livePose, _) =>
                                              Hero(
                                                tag: kCosmosHeroTag,
                                                flightShuttleBuilder:
                                                    cosmosHeroFlightShuttle,
                                                placeholderBuilder:
                                                    (_, size, _) =>
                                                        SizedBox.fromSize(
                                                          size: size,
                                                        ),
                                                child: buildBackdrop(
                                                  hasPreview,
                                                  pose: livePose ?? targetPose,
                                                ),
                                              ),
                                        ),
                                ),
                              ),
                              buildContent(),
                            ],
                          );
                        }
                        final stageAnimation = Listenable.merge([
                          routeAnimation,
                          _entranceController,
                          _hudRevealController,
                        ]);
                        return AnimatedBuilder(
                          animation: stageAnimation,
                          builder: (context, _) {
                            final t = routeAnimation.value;
                            final status = routeAnimation.status;
                            final isPopping =
                                status == AnimationStatus.reverse ||
                                status == AnimationStatus.dismissed;
                            final hideHud =
                                isPopping || _awaitingInterruptedPopReveal;
                            final entranceT = _entranceController.value;
                            final hudT = _hudRevealController.value;
                            final popExit = _hasEntered
                                ? (1.0 -
                                          HistoryMetro.exit.transform(
                                            ((1.0 - t) / 0.38).clamp(0.0, 1.0),
                                          ))
                                      .clamp(0.0, 1.0)
                                : (isPopping ? 0.0 : 1.0);
                            final showEntrance =
                                _hasEntered ||
                                status == AnimationStatus.completed ||
                                isPopping;
                            final sidebarProgress = ((showEntrance
                                        ? _sidebarInterval.transform(entranceT)
                                        : 0.0) *
                                    popExit)
                                .clamp(0.0, 1.0);
                            final sidebarOpacity = sidebarProgress;
                            final identityProgress = hideHud
                                ? 0.0
                                : ((showEntrance
                                            ? _identityInterval.transform(hudT)
                                            : 0.0) *
                                        popExit)
                                    .clamp(0.0, 1.0);
                            final identityOpacity = identityProgress;
                            final controlsProgress = hideHud
                                ? 0.0
                                : ((showEntrance
                                            ? _controlsInterval.transform(hudT)
                                            : 0.0) *
                                        popExit)
                                    .clamp(0.0, 1.0);
                            final controlsOpacity = controlsProgress;
                            final clampedHudOpacity = hasMap
                                ? controlsOpacity
                                : 1.0;
                            if (hasMap) {
                              return buildContent(
                                hudOpacity: clampedHudOpacity,
                                sidebarProgress: sidebarProgress,
                                sidebarOpacity: sidebarOpacity,
                                identityProgress: identityProgress,
                                identityOpacity: identityOpacity,
                                controlsProgress: controlsProgress,
                                controlsOpacity: controlsOpacity,
                                skySettled: status == AnimationStatus.completed,
                                popExit: popExit,
                              );
                            }
                            return Stack(
                              fit: StackFit.expand,
                              children: [
                                Positioned.fill(
                                  top: heroTopOffset,
                                  child: IgnorePointer(
                                    child: ValueListenableBuilder<
                                      CosmosCameraPose?
                                    >(
                                      valueListenable: _livePose,
                                      builder: (context, livePose, _) => Hero(
                                        tag: kCosmosHeroTag,
                                        flightShuttleBuilder:
                                            cosmosHeroFlightShuttle,
                                        placeholderBuilder: (_, size, _) =>
                                            SizedBox.fromSize(size: size),
                                        child: buildBackdrop(
                                          hasPreview,
                                          starOpacity: hasPreview ? 1.0 : 0.0,
                                          pose: livePose ?? targetPose,
                                        ),
                                      ),
                                    ),
                                  ),
                                ),
                                buildContent(
                                  hudOpacity: clampedHudOpacity,
                                  sidebarProgress: sidebarProgress,
                                  sidebarOpacity: sidebarOpacity,
                                  identityProgress: identityProgress,
                                  identityOpacity: identityOpacity,
                                  controlsProgress: controlsProgress,
                                  controlsOpacity: controlsOpacity,
                                ),
                              ],
                            );
                          },
                        );
                      },
                    ),
                  ),
                );
              },
          );
          if (reduced || routeAnimation == null || !_isHeroTransition) {
            return ColoredBox(
              color: kCosmosBackdropColor,
              child: pageContent,
            );
          }
          return AnimatedBuilder(
            animation: routeAnimation,
            child: pageContent,
            builder: (context, child) {
              final t = routeAnimation.value;
              final backdropOpacity = HistoryMetro.ease
                  .transform(t.clamp(0.0, 1.0))
                  .clamp(0.0, 1.0);
              return ColoredBox(
                color: kCosmosBackdropColor.withValues(alpha: backdropOpacity),
                child: child,
              );
            },
          );
        },
      ),
    );
  }
}

class _Stage extends StatefulWidget {
  const _Stage({
    super.key,
    required this.header,
    required this.bottomInset,
    required this.map,
    required this.parameter,
    required this.library,
    required this.scope,
    required this.today,
    required this.access,
    this.initialPose,
    this.savedCameraState,
    this.savedSession,
    required this.poseNotifier,
    this.useHero = false,
    this.skySettled = true,
    this.revealGeneration = 0,
    this.popExit = 1.0,
    this.hudOpacity = 1.0,
    this.sidebarProgress = 1.0,
    this.sidebarOpacity = 1.0,
    this.identityProgress = 1.0,
    this.identityOpacity = 1.0,
    this.controlsProgress = 1.0,
    this.controlsOpacity = 1.0,
  });

  final double header;
  final double bottomInset;
  final CosmosMap map;
  final HistoryCosmosParameter? parameter;
  final CosmosLibrary library;
  final HistoryPeriodScope scope;
  final String today;
  final CosmosAccess access;
  final CosmosCameraPose? initialPose;
  final CosmosSavedCameraState? savedCameraState;
  final CosmosSessionState? savedSession;
  final ValueNotifier<CosmosCameraPose?> poseNotifier;
  final bool useHero;
  final bool skySettled;
  final int revealGeneration;
  final double popExit;
  final double hudOpacity;
  final double sidebarProgress;
  final double sidebarOpacity;
  final double identityProgress;
  final double identityOpacity;
  final double controlsProgress;
  final double controlsOpacity;

  @override
  State<_Stage> createState() => _StageState();
}

class _StageState extends State<_Stage> with SingleTickerProviderStateMixin {
  final _sky = GlobalKey<CosmosSkyState>();
  final _paneOwner = Object();

  /// Synchronous read of the live camera pose for Hero pop transitions.
  CosmosCameraPose? get currentPose => _sky.currentState?.currentPose;
  late final HistoryScopeProvider _scope;
  late final int _libraryGeneration;
  late final AnimationController _skyRevealController;
  bool _skyDataReady = false;
  ({double right, bool overlay})? _reportedPane;
  ({bool open, bool home, CosmosSidebarMode mode, String? detail})? _lastFocus;
  final _yaw = ValueNotifier(.48);
  final _mapFocus = FocusNode(debugLabel: 'Cosmos map');
  final _panelFocus = FocusNode(debugLabel: 'Cosmos panel back');
  final _panelScope = FocusScopeNode(debugLabel: 'Cosmos panel scope');
  late final CosmosSidebarController _sidebar;
  late final CosmosController _c;
  bool _playing = false;
  bool _openedByKeyboard = false;
  bool _restoringSession = false;
  bool _applyingSessionRestore = false;
  bool _userModifiedDuringRestore = false;

  double get _rawLineReveal => _skyRevealController.value;

  double get _rawOverlayOpacity =>
      HistoryMetro.ease.transform(_skyRevealController.value);

  double get _rawHighlightBlend =>
      HistoryMetro.ease.transform(_skyRevealController.value);

  double get _effectiveLineReveal =>
      (_skyRevealController.value * widget.popExit).clamp(0.0, 1.0);

  double get _effectiveOverlayOpacity =>
      (HistoryMetro.ease.transform(_skyRevealController.value) * widget.popExit)
          .clamp(0.0, 1.0);

  double get _effectiveHighlightBlend =>
      (HistoryMetro.ease.transform(_skyRevealController.value) * widget.popExit)
          .clamp(0.0, 1.0);

  void _maybeStartSkyReveal() {
    if (!mounted || !_skyDataReady || !widget.skySettled) return;
    if (widget.useHero) {
      // On frame 0, TransitionRoute may transiently report completed before
      // didPush resets the animation to forward at t=0.0, leaving
      // widget.skySettled stale until the next AnimatedBuilder rebuild.
      final routeAnim = ModalRoute.of(context)?.animation;
      if (routeAnim != null && routeAnim.status != AnimationStatus.completed) {
        return;
      }
    }
    if (_skyRevealController.value >= 1.0 || _skyRevealController.isAnimating) {
      return;
    }
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    if (reduced) {
      _skyRevealController.value = 1.0;
    } else {
      unawaited(_skyRevealController.forward());
    }
  }

  bool get _restoreInterrupted =>
      !mounted ||
      _userModifiedDuringRestore ||
      _sky.currentState?.hasUserInteracted == true;

  void _markUserModifiedDuringRestore() {
    if (_restoringSession && !_applyingSessionRestore) {
      _userModifiedDuringRestore = true;
    }
  }

  void _onSidebarChanged() {
    _markUserModifiedDuringRestore();
    _persistSession();
  }

  CosmosSidebarMode? _resolveSavedPathMode(CosmosSessionState saved) {
    final pathId = saved.pathId;
    if (pathId == null) return null;
    final savedMode = CosmosSidebarMode.values
        .where((m) => m.name == saved.sidebarModeName)
        .firstOrNull;
    if (savedMode != null && savedMode != CosmosSidebarMode.nearby) {
      return savedMode;
    }
    return int.tryParse(pathId) != null
        ? CosmosSidebarMode.routes
        : CosmosSidebarMode.journeys;
  }

  void _persistSession([CosmosSavedCameraState? cameraState]) {
    if (!mounted ||
        (_restoringSession &&
            !_userModifiedDuringRestore &&
            _sky.currentState?.hasUserInteracted != true)) {
      return;
    }
    final existing = _scope.savedCosmosSession(
      widget.scope,
      widget.today,
      generation: _libraryGeneration,
    );
    final state = CosmosSessionState(
      cameraState:
          cameraState ??
          _sky.currentState?.currentCameraState ??
          existing?.cameraState ??
          widget.savedCameraState,
      selectedFileId: _c.map.length > 0 ? _c.map.id(_c.selected) : null,
      selectedTrackKey: _c.track?.track,
      lens: _c.lens,
      pathId: _c.pathId,
      stop: _c.stop,
      sidebarOpen: _sidebar.isPanelOpen,
      sidebarModeName: _sidebar.mode.name,
      sidebarShowingHome: _sidebar.showingHome,
      sidebarSelectedItemId: _sidebar.selectedItemId,
    );
    _scope.saveCosmosSession(
      widget.scope,
      widget.today,
      state,
      generation: _libraryGeneration,
    );
  }

  @override
  void initState() {
    super.initState();
    _skyRevealController = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 300),
    );
    _scope = context.read<HistoryScopeProvider>();
    _libraryGeneration = _scope.libraryGeneration;
    final param = widget.parameter;
    final saved = widget.savedSession;
    final mode = switch (param?.initialMode?.toLowerCase()) {
      'nearby' => CosmosSidebarMode.nearby,
      'routes' => CosmosSidebarMode.routes,
      'journeys' => CosmosSidebarMode.journeys,
      _ => null,
    };
    final date = parseCalendarDateUtc(param?.focusDate) == null
        ? null
        : param!.focusDate;
    final now = context.read<PlaybackStatusProvider?>()?.playingItem;
    final explicit =
        param?.focusFileId != null ||
        (param?.focusTrackKey?.isNotEmpty ?? false);
    final savedMode = saved == null
        ? null
        : CosmosSidebarMode.values
              .where((m) => m.name == saved.sidebarModeName)
              .firstOrNull;
    final savedPathMode = saved == null ? null : _resolveSavedPathMode(saved);
    final initialMode =
        mode ??
        (!explicit ? (savedPathMode ?? savedMode) : null) ??
        CosmosSidebarMode.nearby;
    _sidebar = CosmosSidebarController(initialMode: initialMode);
    _sidebar.addListener(_restoreFocus);
    _sidebar.addListener(_onSidebarChanged);
    _c = CosmosController(
      library: widget.library,
      scope: widget.scope,
      today: widget.today,
      map: widget.map,
      sidebar: _sidebar,
      access: widget.access,
      date: date,
    );
    _c.onUserInteraction = _markUserModifiedDuringRestore;
    _c.addListener(_persistSession);
    final restoreFileId = !explicit ? saved?.selectedFileId : null;
    final restoreKey = !explicit ? saved?.selectedTrackKey : null;
    _restoringSession = true;
    try {
      // Start the list independently of the player lookup, after subscribing
      // the controller. A calendar jump already opened its own panel.
      _applyingSessionRestore = true;
      try {
        if (mode != null && !_sidebar.isPanelOpen) {
          _sidebar.openPanel(mode);
        } else if (saved != null && saved.sidebarOpen && !_sidebar.isPanelOpen) {
          final targetMode = savedPathMode ?? savedMode;
          if (saved.sidebarShowingHome) {
            _sidebar.openPanel();
          } else if (targetMode != null) {
            _sidebar.openPanel(targetMode);
          }
          if (saved.sidebarSelectedItemId != null) {
            _sidebar.openDetail(saved.sidebarSelectedItemId!);
          }
        }
      } finally {
        _applyingSessionRestore = false;
      }
      unawaited(
        _restoreAndStart(
          fileId: explicit
              ? param?.focusFileId
              : (restoreFileId ?? now?.inLibrary),
          key: explicit ? param?.focusTrackKey : (restoreKey ?? now?.fileUuid),
          explicit: explicit,
          saved: saved,
        ),
      );
    } catch (_) {
      _restoringSession = false;
      rethrow;
    }
  }

  Future<void> _restoreAndStart({
    required int? fileId,
    required String? key,
    required bool explicit,
    required CosmosSessionState? saved,
  }) async {
    try {
      await _c.start(fileId: fileId, key: key, explicit: explicit);
      if (_restoreInterrupted || saved == null) return;
      final savedLens = saved.lens;
      if (savedLens != null && savedLens != _c.lens && _c.map.analyzed > 0) {
        final Future<void> lensFuture;
        _applyingSessionRestore = true;
        try {
          lensFuture = _c.changeLens(savedLens);
        } finally {
          _applyingSessionRestore = false;
        }
        await lensFuture;
        if (_restoreInterrupted) return;
      }
      final savedPathId = saved.pathId;
      if (!explicit && savedPathId != null) {
        final targetMode = _resolveSavedPathMode(saved);
        final canRestorePath = switch (targetMode) {
          CosmosSidebarMode.routes =>
            widget.access.playlists && int.tryParse(savedPathId) != null,
          CosmosSidebarMode.journeys =>
            savedPathId == 'months'
                ? widget.access.months
                : (savedPathId == 'date'
                      ? _c.date != null &&
                            widget.access.resolve &&
                            widget.access.history
                      : widget.access.resolve && widget.access.history),
          CosmosSidebarMode.nearby || null => false,
        };
        if (canRestorePath) {
          final Future<void> pathFuture;
          _applyingSessionRestore = true;
          try {
            pathFuture = _c.openPath(
              savedPathId,
              preserveStep: false,
              preview: true,
            );
          } finally {
            _applyingSessionRestore = false;
          }
          await pathFuture;
          if (_restoreInterrupted) return;
          if (_c.stops.isNotEmpty && saved.stop >= 0) {
            _applyingSessionRestore = true;
            try {
              _c.selectStop(saved.stop.clamp(0, _c.stops.length - 1));
            } finally {
              _applyingSessionRestore = false;
            }
          }
        }
      }
      if (_restoreInterrupted) return;
      if (widget.savedCameraState case final savedCamera?) {
        _sky.currentState?.restoreCameraState(savedCamera);
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!_restoreInterrupted) {
            _sky.currentState?.restoreCameraState(savedCamera);
          }
        });
      }
    } finally {
      _restoringSession = false;
      if (mounted) {
        _skyDataReady = true;
        _maybeStartSkyReveal();
      }
    }
  }

  void _restoreFocus() {
    final target = (
      open: _sidebar.isPanelOpen,
      home: _sidebar.showingHome,
      mode: _sidebar.mode,
      detail: _sidebar.selectedItemId,
    );
    if (target == _lastFocus) return;
    _lastFocus = target;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final fromKeyboard = _openedByKeyboard;
      _openedByKeyboard = false;
      if (!mounted || ModalRoute.isCurrentOf(context) == false) return;
      if (!_sidebar.isPanelOpen) {
        if (_mapFocus.canRequestFocus && _mapFocus.context != null) {
          _mapFocus.requestFocus();
        }
        return;
      }
      if (fromKeyboard &&
          _panelFocus.canRequestFocus &&
          _panelFocus.context != null) {
        _panelFocus.requestFocus();
      } else if (_panelScope.canRequestFocus && _panelScope.context != null) {
        final child = _panelScope.focusedChild;
        if (child != null && child != _panelScope) {
          child.unfocus(disposition: UnfocusDisposition.scope);
        }
        _panelScope.requestFocus();
      }
    });
  }

  @override
  void didUpdateWidget(_Stage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.today != oldWidget.today) _c.updateToday(widget.today);
    if (widget.access != oldWidget.access) _c.updateAccess(widget.access);
    if (widget.revealGeneration != oldWidget.revealGeneration) {
      _skyRevealController.value = 0.0;
    }
    if (widget.skySettled && !oldWidget.skySettled) {
      _maybeStartSkyReveal();
    }
  }

  // Header and page are siblings of RuneStack. Publish only changes in
  // target geometry, never the camera's per-frame animation or selection.
  void _reportPane(CosmosPaneLayout layout) {
    final pane = (right: layout.inset, overlay: layout.overlay);
    if (_reportedPane == pane) return;
    _reportedPane = pane;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _reportedPane == pane) {
        _scope.reportCosmosPane(
          _paneOwner,
          right: pane.right,
          overlay: pane.overlay,
        );
      }
    });
  }

  @override
  void dispose() {
    _persistSession();
    _c.onUserInteraction = null;
    _c.removeListener(_persistSession);
    _sidebar.removeListener(_onSidebarChanged);
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => _scope.reportCosmosPane(_paneOwner),
    );
    _yaw.dispose();
    _skyRevealController.dispose();
    _c.dispose();
    _sidebar.dispose();
    _panelScope.dispose();
    _panelFocus.dispose();
    _mapFocus.dispose();
    super.dispose();
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is! KeyDownEvent) return KeyEventResult.ignored;
    final focus = FocusManager.instance.primaryFocus?.context;
    if (focus?.widget is EditableText ||
        focus?.findAncestorWidgetOfExactType<NoShortcuts>() != null ||
        focus?.findAncestorWidgetOfExactType<EditableText>() != null) {
      return KeyEventResult.ignored;
    }
    final hardware = HardwareKeyboard.instance;
    if (hardware.isControlPressed ||
        hardware.isAltPressed ||
        hardware.isMetaPressed ||
        hardware.isShiftPressed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.keyI) {
      if (!_sidebar.isPanelOpen) _openedByKeyboard = true;
      _sidebar.togglePanel();
    } else if (key == LogicalKeyboardKey.keyR) {
      _sky.currentState?.center();
    } else if ((_panelFocus.hasPrimaryFocus || _panelScope.hasPrimaryFocus) &&
        _c.stops.isNotEmpty &&
        (key == LogicalKeyboardKey.arrowLeft ||
            key == LogicalKeyboardKey.arrowRight)) {
      // A picked waypoint puts focus on the drawer. Keep horizontal route
      // navigation active there as well as on the map itself.
      final right = key == LogicalKeyboardKey.arrowRight;
      _c.move(
        right == (Directionality.of(context) == TextDirection.ltr) ? 1 : -1,
      );
    } else {
      const digits = [
        LogicalKeyboardKey.digit1,
        LogicalKeyboardKey.digit2,
        LogicalKeyboardKey.digit3,
        LogicalKeyboardKey.digit4,
      ];
      final index = digits.indexOf(key);
      if (index == -1 || _c.map.analyzed == 0) return KeyEventResult.ignored;
      unawaited(_c.changeLens(CosmosLens.values[index]));
    }
    // Escape and Backspace belong to Rune's route stack, including drawer
    // levels and flyouts. They must not pop the page while a level is visible.
    return KeyEventResult.handled;
  }

  void _inspect() {
    final track = _c.track;
    if (track == null || track.track.isEmpty) return;
    showHistoryEntity(
      HistoryEntityParameter(
        kind: HistoryEntityKindSignal.track,
        key: track.track,
        displayName: track.title,
      ),
    );
  }

  Future<void> _play() async {
    final track = _c.track;
    if (_playing || track == null || !track.canPlay || !_c.access.playback) {
      return;
    }
    setState(() => _playing = true);
    try {
      await safeOperatePlaybackWithMixQuery(
        context: context,
        queries: const QueryList([]),
        source: HistoryPlaySourceContext.cosmos,
        playbackMode: null,
        hintPosition: 0,
        initialPlaybackId: track.id,
        operateMode: PlaylistOperateMode.replace,
        instantlyPlay: true,
        fallbackPlayingItems: [PlayingItem.inLibrary(track.id)],
      );
    } catch (error) {
      if (!mounted) return;
      await showErrorDialog(
        context: context,
        title: S.of(context).unknownError,
        technicalDetails: error.toString(),
      );
    } finally {
      if (mounted) setState(() => _playing = false);
    }
  }

  Widget _status(BuildContext context) {
    final s = S.of(context);
    final retry = _c.canRetryMap;
    final text = retry ? s.historyLoadFailed : s.historyCosmosMissing;
    return Semantics(
      liveRegion: true,
      child: SingleChildScrollView(
        primary: false,
        child: ColoredBox(
          color: FluentTheme.of(context).micaBackgroundColor,
          child: !retry
              ? Padding(padding: const EdgeInsets.all(6), child: Text(text))
              : HistoryAction(
                  label: '$text. ${s.retry}',
                  onPressed: _c.retryMap,
                  child: Padding(
                    padding: const EdgeInsets.all(8),
                    child: Text(
                      '$text, ${s.retry}',
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
                ),
        ),
      ),
    );
  }

  Widget _map(
    BuildContext context,
    BoxConstraints constraints,
    CosmosPaneLayout layout,
    bool drillDown, {
    bool rotated = false,
  }) {
    final showViews = layout.grip == 0;
    final inset = layout.inset;
    final width = math.max(0.0, constraints.maxWidth - inset);
    final height = constraints.maxHeight;
    final topInset = rotated ? 0.0 : math.min(widget.header, height);
    final bottomInset = rotated
        ? 0.0
        : math.min(widget.bottomInset, math.max(0.0, height - topInset));
    final usableHeight = math.max(0.0, height - topInset - bottomInset);
    final gutter = width >= 200 && usableHeight >= 300 ? 24.0 : 4.0;
    final identityLeft = gutter == 24 ? 32.0 : gutter;
    final textHeight = MediaQuery.textScalerOf(context).scale(18);
    final short = usableHeight < textHeight * 11 || width < 200;
    final band = usableHeight < math.max(160, 4 * textHeight);
    // The sky and compact menu already announce the full selection. Avoid
    // covering the focused star with a title in a single-row Band viewport.
    final showIdentity =
        usableHeight >= math.max(144, textHeight * 2.5) &&
        width >= (band ? 170 : 100);
    // With a one-line heading and very little height, the title can cover
    // the first route marker. Keep the framed region below that line while
    // keeping the sky canvas itself full-bleed so it matches the Hero rect.
    final titleSpace = _cosmosTitleSpace(
      context: context,
      width: width,
      usableHeight: usableHeight,
      overlay: layout.overlay,
    );
    final open = (_c.track?.track.isNotEmpty ?? false) ? _inspect : null;
    final play = _c.access.playback && (_c.track?.canPlay ?? false) && !_playing
        ? _play
        : null;
    final error = _c.missing || _c.canRetryMap;
    final selectionLabel = cosmosSelection(context, _c);
    final skyTitle = _c.title(
      _c.stops.isEmpty ? _c.map.id(_c.selected) : _c.stops[_c.stop].fileId,
    );
    Widget buildSky({
      CosmosCameraPose? flightPose,
      double highlightBlend = 1.0,
      required double lineReveal,
      required double overlayOpacity,
      double? railWidthOverride,
      double parallaxShift = 0.0,
    }) => CosmosSky(
      key: _sky,
      map: _c.map,
      lens: _c.lens,
      selected: _c.selected,
      inspecting: _c.inspecting,
      nearby: _c.nearby,
      awaitingNeighbors: _c.awaitingNeighbors,
      suppressInitialNearbyRefit:
          _c.suppressInitialNearbyRefit ||
          (widget.savedCameraState?.userAdjusted ?? false),
      stops: _c.stops,
      stop: _c.stop,
      pathId: _c.pathId,
      categoryRevision: _sidebar.categoryRevision,
      drawerOpen: _sidebar.isPanelOpen,
      drill: _sidebar.mode != CosmosSidebarMode.nearby,
      journey: _sidebar.mode == CosmosSidebarMode.journeys,
      hudInset: inset,
      railWidth: layout.rail,
      railWidthOverride: railWidthOverride,
      parallaxShift: parallaxShift,
      topInset: titleSpace > 0 ? 0.0 : topInset,
      bottomInset: bottomInset,
      yaw: _yaw,
      initialPose: widget.initialPose,
      savedCameraState: flightPose != null ? null : widget.savedCameraState,
      poseNotifier: flightPose != null ? null : widget.poseNotifier,
      onCameraStateChanged: flightPose != null ? null : _persistSession,
      flightPose: flightPose,
      highlightBlend: highlightBlend,
      lineReveal: lineReveal,
      overlayOpacity: overlayOpacity,
      label: selectionLabel,
      title: skyTitle,
      hoverTitle: _c.hoverLabel,
      onSelect: _c.select,
      onSelectStop: (stop) {
        _c.selectStop(stop);
        if (_c.pathId case final id?) {
          if (drillDown && _c.twoColumns) {
            _sidebar.openDetail(id);
          } else if (!_sidebar.isPanelOpen || _sidebar.showingHome) {
            _sidebar.openPanel(_sidebar.mode);
          }
        }
      },
      onMove: _c.move,
      onActivate: open,
      autofocus: !_sidebar.isPanelOpen,
      focusNode: _mapFocus,
    );
    final stationarySky = AnimatedBuilder(
      animation: _skyRevealController,
      builder: (context, _) => buildSky(
        lineReveal: _effectiveLineReveal,
        overlayOpacity: _effectiveOverlayOpacity,
        highlightBlend: _effectiveHighlightBlend,
      ),
    );
    final sky = widget.useHero
        ? Hero(
            tag: kCosmosHeroTag,
            flightShuttleBuilder: cosmosHeroFlightShuttle,
            placeholderBuilder: (_, size, _) => SizedBox.fromSize(size: size),
            child: CosmosSkyHeroBridge(
              buildFlightSky: ({
                required CosmosCameraPose flightPose,
                required double highlightBlend,
                required double lineReveal,
                required double overlayOpacity,
                required double railWidth,
                required double parallaxShift,
              }) => buildSky(
                flightPose: flightPose,
                highlightBlend: highlightBlend,
                lineReveal: lineReveal,
                overlayOpacity: overlayOpacity,
                railWidthOverride: railWidth,
                parallaxShift: parallaxShift,
              ),
              poseResolver: () =>
                  _sky.currentState?.currentPose ??
                  widget.poseNotifier.value ??
                  widget.initialPose ??
                  kCosmosStagePose,
              railWidth: layout.rail,
              lineRevealResolver: () => _rawLineReveal,
              overlayOpacityResolver: () => _rawOverlayOpacity,
              highlightBlendResolver: () => _rawHighlightBlend,
              theme: FluentTheme.of(context),
              textDirection: Directionality.of(context),
              child: stationarySky,
            ),
          )
        : stationarySky;
    return Stack(
      fit: StackFit.expand,
      children: [
        Positioned.fill(
          top: titleSpace > 0 ? topInset + titleSpace : 0,
          child: sky,
        ),
        if (showIdentity && !layout.overlay)
          Positioned(
            left: identityLeft + (band ? 52 : 0),
            top: topInset + gutter,
            child: Transform.translate(
              offset: Offset(0, -16.0 * (1.0 - widget.identityProgress)),
              child: Opacity(
                opacity: widget.identityOpacity,
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    maxWidth: math.min(
                      420.0,
                      width - identityLeft - gutter - (band ? 52 : 0),
                    ),
                  ),
                  child: CosmosIdentity(
                    controller: _c,
                    short: short,
                    onOpen: open,
                    onPlay: play,
                  ),
                ),
              ),
            ),
          ),
        if (_c.pendingLens != null && !layout.overlay)
          PositionedDirectional(
            top: topInset,
            start: 0,
            end: 0,
            child: Opacity(
              opacity: widget.hudOpacity,
              child: Semantics(
                liveRegion: true,
                label: S.of(context).historyLoading,
                child: const ProgressBar(),
              ),
            ),
          ),
        if (error && !layout.overlay)
          Positioned(
            left: gutter + (band ? historyActionExtent : 0),
            right: inset + gutter,
            bottom: bottomInset + gutter + (band ? 0 : historyActionExtent),
            child: Opacity(
              opacity: widget.hudOpacity,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxHeight: usableHeight * .33),
                child: _status(context),
              ),
            ),
          ),
        if (!layout.overlay)
          Positioned(
            left: gutter,
            bottom: bottomInset + (gutter == 24 ? 18 : gutter),
            child: Transform.translate(
              offset: Offset(0, 16.0 * (1.0 - widget.controlsProgress)),
              child: Opacity(
                opacity: widget.controlsOpacity,
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    maxHeight: math.max(0, usableHeight - 2 * gutter),
                    maxWidth: math.max(0, width - 2 * gutter),
                  ),
                  child: CosmosControls(
                    controller: _c,
                    yaw: _yaw,
                    center: () => _sky.currentState?.center(),
                    zoom: (factor) => _sky.currentState?.zoom(factor),
                    showViews: showViews,
                    compact: band || short,
                    onOpen: open,
                    onPlay: play,
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) => Focus(
    canRequestFocus: false,
    skipTraversal: true,
    onKeyEvent: _key,
    child: ListenableBuilder(
      listenable: _c,
      builder: (context, _) => LayoutBuilder(
        builder: (context, constraints) {
          final width = constraints.maxWidth;
          final height = constraints.maxHeight;
          if (width < 1 || height < 1) return const SizedBox.shrink();
          final layout = CosmosPaneLayout.forSize(
            width,
            height,
            open: _sidebar.isPanelOpen,
            twoColumns: _c.twoColumns,
          );
          _reportPane(layout);
          final drillDown = CosmosPaneLayout.drillDown(
            context,
            layout.width,
            height,
          );
          final rotated = width < 150 && height >= 260;
          return Stack(
            children: [
              Positioned.fill(
                child: ExcludeFocus(
                  excluding: layout.overlay,
                  child: ExcludeSemantics(
                    excluding: layout.overlay,
                    child: IgnorePointer(
                      ignoring: layout.overlay,
                      child: RotatedBox(
                        quarterTurns: rotated ? 3 : 0,
                        child: LayoutBuilder(
                          builder: (context, c) => _map(
                            context,
                            c,
                            layout,
                            drillDown,
                            rotated: rotated,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              Positioned(
                right: 0,
                top: 0,
                bottom: 0,
                child: Transform.translate(
                  offset: Offset(40.0 * (1.0 - widget.sidebarProgress), 0.0),
                  child: Opacity(
                    opacity: widget.sidebarOpacity,
                    child: CosmosSidebar(
                      controller: _sidebar,
                      maxAvailableWidth: width,
                      backFocus: _panelFocus,
                      panelScope: _panelScope,
                      twoColumns: _c.twoColumns,
                      bottomInset: widget.bottomInset,
                      bodyBuilder: (context) => CosmosPanel(
                        controller: _c,
                        overlay: layout.overlay,
                        drillDown: drillDown,
                        bottomInset: widget.bottomInset,
                      ),
                    ),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    ),
  );
}

double _cosmosTitleSpace({
  required BuildContext context,
  required double width,
  required double usableHeight,
  required bool overlay,
}) {
  final gutter = width >= 200 && usableHeight >= 300 ? 24.0 : 4.0;
  final textHeight = MediaQuery.textScalerOf(context).scale(18);
  final short = usableHeight < textHeight * 11 || width < 200;
  final band = usableHeight < math.max(160, 4 * textHeight);
  final showIdentity =
      usableHeight >= math.max(144, textHeight * 2.5) &&
      width >= (band ? 170 : 100);
  return short && showIdentity && !overlay
      ? math.max(historyActionExtent, textHeight * 1.1) + gutter
      : 0.0;
}
