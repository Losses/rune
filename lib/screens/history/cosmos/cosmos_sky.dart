import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' show PointMode;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show listEquals, visibleForTesting;
import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:intl/intl.dart' show DateFormat;
import 'package:flutter/semantics.dart' show CustomSemanticsAction;
import 'package:flutter/services.dart';

import '../../../utils/history/history_formatters.dart';
import '../../../utils/l10n.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_charts.dart' show historyWorldName;
import 'cosmos_camera.dart';
import 'cosmos_label_bounds.dart';
import 'cosmos_route.dart';
import 'cosmos_map.dart';

part 'cosmos_painter.dart';

/// A single adjustable accessibility node for the entire star field. Pointer
/// picking uses the painted sample. Assistive and keyboard actions can visit
/// every recording and every occurrence, including overlapping stars.
class CosmosSky extends StatefulWidget {
  const CosmosSky({
    super.key,
    required this.map,
    required this.lens,
    required this.selected,
    required this.nearby,
    required this.stops,
    required this.stop,
    required this.label,
    required this.title,
    required this.hoverTitle,
    required this.onSelect,
    required this.onSelectStop,
    required this.onMove,
    required this.onActivate,
    required this.focusNode,
    this.autofocus = false,
    this.awaitingNeighbors = false,
    this.suppressInitialNearbyRefit = false,
    this.inspecting = false,
    this.drawerOpen = false,
    this.drill = false,
    this.journey = false,
    this.pathId,
    this.categoryRevision = 0,
    this.hudInset = 0,
    this.railWidth = 0,
    this.topInset = 0,
    this.bottomInset = 0,
    this.yaw,
    this.initialPose,
    this.savedCameraState,
    this.poseNotifier,
    this.onCameraStateChanged,
    this.lineReveal = 1.0,
    this.overlayOpacity = 1.0,
    this.flightPose,
    this.highlightBlend = 1.0,
    this.railWidthOverride,
    this.parallaxShift = 0.0,
  });

  final CosmosMap map;
  final CosmosLens lens;
  final int selected;
  final List<int> nearby;
  final List<CosmosStop> stops;
  final int stop;
  final String label;
  final String? title;
  final Future<String?> Function(int fileId) hoverTitle;
  final ValueChanged<int> onSelect;
  final ValueChanged<int> onSelectStop;
  final ValueChanged<int> onMove;
  final VoidCallback? onActivate;
  final FocusNode focusNode;
  final bool autofocus;

  /// Postpone automatic framing until the new selection's ranking settles.
  final bool awaitingNeighbors;

  /// When true, resolving the initial background neighbor lookup updates
  /// neighbor lines/highlights without refitting the camera away from
  /// [initialPose]. Cleared on any explicit user selection/steering action.
  final bool suppressInitialNearbyRefit;

  /// Show a picked background star alongside the active route waypoint.
  final bool inspecting;
  final bool drawerOpen;
  final bool drill;
  final bool journey;

  /// Stable identity of the playlist, listening session, or monthly journey.
  /// A new path begins at its current stop without flying from the old path.
  final String? pathId;

  /// Refit on deliberate re-entry, including when the same seed is active.
  final int categoryRevision;

  /// Physical width reserved on the right for the drawer and its grip.
  final double hudInset;

  /// The transparent rail reserves paint space only. Keep the full viewport
  /// for projecting stars and the moving optical center.
  final double railWidth;

  /// Vertical HUD clearance reserved for the navigation bar and playback bar.
  /// Used for camera framing and label placement without shrinking the sky box.
  final double topInset;
  final double bottomInset;
  final ValueNotifier<double>? yaw;

  /// Exact pose the Hero transition landed on, applied immediately on first
  /// layout when neighbor lookup defers automatic fitting.
  final CosmosCameraPose? initialPose;

  /// Persisted camera state including manual orbit/pan/zoom offsets. When set,
  /// restores this exact interactive view on first layout instead of auto-fitting.
  final CosmosSavedCameraState? savedCameraState;

  /// Receives the live camera pose whenever it changes so a popping Hero
  /// transition can reverse smoothly from the user's current view.
  final ValueNotifier<CosmosCameraPose?>? poseNotifier;

  /// Called whenever the camera pose or offsets change so the parent can
  /// persist the interactive state across route transitions.
  final ValueChanged<CosmosSavedCameraState>? onCameraStateChanged;

  /// Draw-on progress (0.0..1.0) for highlight connecting lines, route splines,
  /// and the selected star's leader line. Defaults to 1.0 for immediate display.
  final double lineReveal;

  /// Continuous fade opacity (0.0..1.0) for beacon, title leader label,
  /// waypoints, and semantic anchors. Defaults to 1.0 for immediate display.
  final double overlayOpacity;

  /// Optional camera pose override used only while this single [CosmosSky]
  /// instance is flying inside the Hero shuttle. When null, the live internal
  /// camera drives projection.
  final CosmosCameraPose? flightPose;

  /// Smooth blend (0.0..1.0) between plain overview tile star styling (`0.0`)
  /// and full interactive [CosmosSky] highlights, beacon, and labels (`1.0`).
  final double highlightBlend;

  /// Optional rail clip width override during Hero flight so the clip opens
  /// and closes smoothly with the expanding/shrinking card.
  final double? railWidthOverride;

  /// Horizontal parallax shift carried from the overview preview tile during
  /// Hero flight so guide rings, dust, and lit stars match 1:1 on landing.
  final double parallaxShift;

  List<int> get _analyzedStops => [
    for (var i = 0; i < stops.length; i++)
      if (stops[i].isAnalyzed(map)) i,
  ];
  int get _index => stops.isEmpty ? selected : stop;
  int get _total => stops.isEmpty ? map.length : stops.length;
  bool get _canBack {
    if (stops.isEmpty) return map.length > 1;
    if (stop < 0) return false;
    for (var i = stop - 1; i >= 0; i--) {
      if (stops[i].isAnalyzed(map)) return true;
    }
    return false;
  }
  bool get _canForward {
    if (stops.isEmpty) return map.length > 1;
    if (stop < 0) return false;
    for (var i = stop + 1; i < stops.length; i++) {
      if (stops[i].isAnalyzed(map)) return true;
    }
    return false;
  }

  @override
  State<CosmosSky> createState() => CosmosSkyState();
}

/// The camera is shared by keyboard shortcuts, gestures and the map flyout.
/// Only the painter and compass subscribe to frames. A stationary map stops
/// the ticker, including when the current track is still playing.
class CosmosSkyState extends State<CosmosSky>
    with SingleTickerProviderStateMixin {
  final _camera = CosmosCamera();
  final _frame = ValueNotifier(0);
  final _labels = _LabelCache();
  late _SkyBuffers _buffers;
  late final Ticker _ticker;
  Duration _last = Duration.zero;
  double _frameInterval = 1 / 60;
  double? _pendingSeconds;
  Size _size = Size.zero;
  bool _reduced = false, _showFocus = false;
  double _shift = 0, _shiftFrom = 0, _shiftTo = 0, _shiftTime = 1;
  Map<String, CosmosPosition> _anchors = const {};
  CosmosMap? _previous;
  double _morphTime = 1, _blend = 1;
  Map<int, CosmosPosition>? _interrupted;
  CosmosRoute? _route;
  ({int start, List<int> indices, List<int> stopIndices, Set<int> stars})?
  _window;
  final _cursor = CosmosRouteCursor();
  Map<String, CosmosPosition>? _oldMonthly;
  Timer? _hoverTimer;
  int _hoverGeneration = 0;
  _Hit? _hover;
  String? _hoverLabel;
  final _pointers = <int, Offset>{};
  bool _secondary = false;
  double _moved = 0, _trackpadScale = 1;
  CosmosSavedCameraState? _lastEmittedCameraState;
  bool _posePersistScheduled = false;
  bool _poseNotifyScheduled = false;
  bool _restoredSavedCamera = false;
  bool _hasUserInteracted = false;

  /// Whether the user has manually orbited, panned, zoomed, or reset the view.
  bool get hasUserInteracted => _hasUserInteracted;

  CosmosViewport get _view => CosmosViewport(_size, shift: _shift);
  bool get _railReturning =>
      !widget.drawerOpen && widget.railWidth > 0 && _shift < widget.hudInset;

  // A phone's rail can reappear before a neighbor lookup finishes. Frame
  // against its final position while the painted optical center glides.
  // Keep _view free of vertical insets so frame 0 matches CosmosHeroSurface
  // pixel-for-pixel; only camera framing reserves header/controller space.
  CosmosViewport get _framingView => CosmosViewport(
    _size,
    shift: _railReturning ? widget.hudInset : _shift,
    topInset: widget.topInset,
    bottomInset: widget.bottomInset,
  );

  /// Synchronous live pose read so Hero pop shuttles never lag behind gestures.
  CosmosCameraPose get currentPose => _camera.pose(shift: _shift);

  /// Synchronous live camera state including manual orbit, pan, and zoom offsets.
  CosmosSavedCameraState get currentCameraState =>
      _camera.saveState(shift: _shift);

  /// Restores a previously saved camera state and publishes the updated pose.
  void restoreCameraState(CosmosSavedCameraState state) {
    _restoredSavedCamera = true;
    _camera.restoreState(state);
    _camera.advance(0, immediate: true);
    _publishPose();
    _frame.value++;
  }

  /// Current highlight connecting line draw-on progress (0.0..1.0).
  @visibleForTesting
  double get debugLineReveal => widget.lineReveal;

  /// Current canvas overlay opacity (0.0..1.0).
  @visibleForTesting
  double get debugOverlayOpacity => widget.overlayOpacity;

  /// Current Hero flight highlight blend factor (0.0..1.0).
  @visibleForTesting
  double get debugHighlightBlend => widget.highlightBlend;

  /// Current Hero flight camera pose override, or null when stationary.
  @visibleForTesting
  CosmosCameraPose? get debugFlightPose => widget.flightPose;

  /// Read the live pose without exposing the mutable camera to input tests.
  @visibleForTesting
  ({
    double yaw,
    double pitch,
    double distance,
    CosmosPosition focus,
    double shift,
    double cursor,
    bool moving,
    CosmosProjected? beacon,
    List<Offset>? highlight,
    CosmosProjected? Function(int) project,
  })
  get debugPose {
    final projection = _camera.project(_view);
    final route = _route;
    final cursor = _cursor.position;
    return (
      yaw: _camera.yaw,
      pitch: _camera.pitch,
      distance: _camera.distance,
      focus: _camera.focus,
      shift: _shift,
      cursor: cursor,
      moving: _cursor.moving,
      beacon: route == null || route.stops.isEmpty
          ? null
          : projection(
              route.at(_cursor.moving ? cursor : widget.stop.toDouble()),
            ),
      highlight:
          route == null ||
              route.stops.length < 2 ||
              route.highlightLength(cursor) <= .01
          ? null
          : [
              for (var i = 0; i <= CosmosRoute.highlightSteps; i++)
                if (projection(route.highlightAt(cursor, i)) case final p?)
                  p.point,
            ],
      project: (int index) => projection(_position(index)),
    );
  }

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_tick);
    _buffers = _SkyBuffers(widget.map.sample.length);
    _cursor.reset(widget.stop);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final refresh = View.of(context).display.refreshRate;
    _frameInterval = (1000000 / (refresh > 0 ? refresh : 60)).round() / 1000000;
    _reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    _anchors = _makeAnchors();
    if (_reduced && _ticker.isActive) {
      _ticker.stop();
      _pendingSeconds = null;
      _cursor.reset(widget.stop);
      _followCursor();
      _shift = _shiftTo;
      _shiftTime = 1;
      if (_previous != null) {
        _finishMorph();
        _fit(preserve: true);
      }
      _camera.advance(0, immediate: true);
      _publishPose();
    }
  }

  Map<String, CosmosPosition> _makeAnchors() {
    if (widget.map.analyzed == 0) return const {};
    final s = S.of(context);
    CosmosPosition orbit(double angle, double r) =>
        (x: math.cos(angle) * r, y: 0, z: math.sin(angle) * r);
    return switch (widget.lens) {
      CosmosLens.semantic => {
        for (final (i, id) in CosmosMap.worldIds.indexed)
          if (widget.map.worlds.containsKey(id))
            historyWorldName(context, id): orbit(i * math.pi / 3, 1.08),
      },
      CosmosLens.mood => {
        s.historyCosmosBright: (x: 1.12, y: 0, z: 0),
        s.historyCosmosMelancholic: (x: -1.12, y: 0, z: 0),
        s.historyCosmosHighEnergy: (x: 0, y: .98, z: 0),
        s.historyCosmosCalm: (x: 0, y: -.98, z: 0),
        s.historyCosmosAcoustic: (x: 0, y: 0, z: 1.12),
        s.historyElectronic: (x: 0, y: 0, z: -1.12),
      },
      CosmosLens.time => {
        s.stationMorning: orbit(.35, .24),
        s.stationDaytime: orbit(1.45, .43),
        s.stationEvening: orbit(2.55, .62),
        s.stationNight: orbit(3.75, .81),
        s.stationMidnight: orbit(5.15, .96),
      },
      CosmosLens.instruments => {
        s.historyCosmosPiano: orbit(.2, 1.04),
        s.historyCosmosStrings: orbit(1.45, 1.04),
        s.historyCosmosSynth: orbit(2.85, 1.04),
        s.historyCosmosAcoustic: orbit(4.15, 1.04),
      },
    };
  }

  @override
  void didUpdateWidget(CosmosSky oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.flightPose != null &&
        widget.flightPose == null &&
        !_restoredSavedCamera &&
        widget.savedCameraState != null) {
      _restoredSavedCamera = true;
      _camera.restoreState(widget.savedCameraState!);
      _camera.advance(0, immediate: true);
      _publishPose();
    }
    final lens = oldWidget.map != widget.map;
    final pathChanged =
        widget.pathId != oldWidget.pathId ||
        widget.journey != oldWidget.journey ||
        widget.stops.length != oldWidget.stops.length;
    if (pathChanged || _reduced) _cursor.reset(widget.stop);
    final selection =
        widget.selected != oldWidget.selected ||
        widget.inspecting != oldWidget.inspecting ||
        widget.stop != oldWidget.stop ||
        pathChanged ||
        !identical(widget.stops, oldWidget.stops);
    if (lens) {
      // When another switch interrupts the flight, use the visible positions
      // as our next starting pose. Snapshot only the bounded painted sample.
      final interrupted = _previous == null
          ? null
          : <int, CosmosPosition>{
              for (final i in [
                ...oldWidget.map.sample,
                oldWidget.selected,
                ...oldWidget.nearby,
                ...?_window?.indices,
              ])
                oldWidget.map.id(i): _position(i, oldWidget.map),
            };
      Map<String, CosmosPosition>? oldMonths;
      if (oldWidget.stops.firstOrNull?.month != null) {
        final route = _route;
        if (route != null && route.stops.isNotEmpty) {
          oldMonths = {
            for (
              var i = 0;
              i < route.stops.length && i < route.indices.length;
              i++
            )
              if (route.indices[i] >= 0 &&
                  route.indices[i] < oldWidget.stops.length)
                if (oldWidget.stops[route.indices[i]].month?.yearMonth
                    case final ym?)
                  ym: route.stops[i],
          };
        } else if (_monthly(oldWidget.stops) case final m?) {
          oldMonths = {
            for (var i = 0; i < m.positions.length; i++)
              if (oldWidget.stops[m.stopIndices[i]].month?.yearMonth
                  case final ym?)
                ym: m.positions[i],
          };
        }
      }
      _finishMorph();
      if (!_reduced) {
        _interrupted = interrupted;
        _previous = oldWidget.map;
        _oldMonthly = oldMonths;
        _morphTime = _blend = 0;
      }
      if (oldWidget.map.sample.length != widget.map.sample.length) {
        _buffers = _SkyBuffers(widget.map.sample.length);
      }
      _anchors = _makeAnchors();
    }
    final reentered = oldWidget.categoryRevision != widget.categoryRevision;
    final neighborsResolved =
        !selection &&
        !lens &&
        !reentered &&
        ((oldWidget.awaitingNeighbors && !widget.awaitingNeighbors) ||
            !listEquals(oldWidget.nearby, widget.nearby));
    if (neighborsResolved && widget.suppressInitialNearbyRefit) {
      // Initial background nearby ranking arrived after Hero landed: update
      // neighbor lines/highlights in place without jumping the camera away.
      _clearHover();
      _wake(currentFrame: true);
    } else if (selection ||
        lens ||
        reentered ||
        (oldWidget.awaitingNeighbors && !widget.awaitingNeighbors) ||
        !listEquals(oldWidget.nearby, widget.nearby)) {
      _clearHover();
      if (lens || pathChanged || !identical(widget.stops, oldWidget.stops)) {
        _route = null;
        _window = null;
      }
      final updatedMonth =
          widget.stop == oldWidget.stop &&
          oldWidget.stops.firstOrNull?.month != null &&
          widget.stops.firstOrNull?.month != null;
      // Picking a background star keeps the route and any deliberate pan or
      // zoom. Refitting the route could move the picked star out of view.
      if (!widget.inspecting || _route == null || reentered) {
        _fit(preserve: !reentered && (lens || updatedMonth));
      }
      _wake(currentFrame: true);
    }
    // Closing without choosing a new star only changes the optical center
    // if the existing selection still fits. Never fit a pending seed alone.
    if (oldWidget.drawerOpen &&
        _railReturning &&
        !selection &&
        !widget.awaitingNeighbors) {
      final folded = _framingView;
      final points = _highlights();
      final route = widget.stops.isNotEmpty;
      if (_camera.clipsHorizontally(folded, points, route: route)) {
        _camera.fit(folded, points, route: route, preserveOffsets: true);
        _wake(currentFrame: true);
      }
    }
  }

  CosmosPosition _position(int index, [CosmosMap? map]) {
    final current = map ?? widget.map;
    final to = current.position(index);
    final from = _previous;
    if (from == null) return to;
    final id = current.id(index);
    final snapshot = _interrupted?[id];
    if (snapshot != null) return snapshot.toward(to, _blend);
    final j = index < from.length && from.id(index) == id
        ? index
        : from.indexOf(id);
    return j == null ? to : from.position(j).toward(to, _blend);
  }

  ({List<CosmosPosition> positions, List<int> stopIndices})? _monthly(
    List<CosmosStop> stops,
  ) {
    if (stops.isEmpty || stops.first.month == null) return null;
    final raw = <({double x, double y, double z})>[];
    final stopIndices = <int>[];
    for (var i = 0; i < stops.length; i++) {
      final m = stops[i].month;
      if (m != null && m.x.isFinite && m.y.isFinite && m.z.isFinite) {
        raw.add((x: m.x, y: m.y, z: m.z));
        stopIndices.add(i);
      }
    }
    if (raw.isEmpty) return null;
    return (positions: CosmosRoute.monthly(raw), stopIndices: stopIndices);
  }

  CosmosRoute _buildRoute(int at) {
    const capacity = CosmosRoute.radius * 2 + 1;
    final count = math.min(capacity, widget.stops.length);
    final start = (at - CosmosRoute.radius).clamp(
      0,
      widget.stops.length - count,
    );
    final end = start + count;
    // Resolve track IDs only when entering a new window. During a flight the
    // same occurrences are projected many times, including duplicate tracks.
    var window = _window;
    if (window == null || window.start != start) {
      final indices = <int>[];
      final stopIndices = <int>[];
      for (var i = start; i < end; i++) {
        if (widget.map.indexOf(widget.stops[i].fileId) case final index?
            when widget.map.world(index) != null) {
          indices.add(index);
          stopIndices.add(i);
        }
      }
      _window = window = (
        start: start,
        indices: indices,
        stopIndices: stopIndices,
        stars: indices.toSet(),
      );
    }
    if (widget.stops.firstOrNull?.month != null) {
      final monthly = _monthly(widget.stops);
      if (monthly == null) {
        return CosmosRoute(0, const [], indices: const []);
      }
      final old = _oldMonthly;
      return CosmosRoute(
        monthly.stopIndices.first,
        old == null
            ? monthly.positions
            : [
                for (var i = 0; i < monthly.positions.length; i++)
                  if (old[widget.stops[monthly.stopIndices[i]].month?.yearMonth]
                      case final from?)
                    from.toward(monthly.positions[i], _blend)
                  else
                    monthly.positions[i],
              ],
        indices: monthly.stopIndices,
      );
    }
    return CosmosRoute(
      start,
      [for (final i in window.indices) _position(i)],
      indices: window.stopIndices,
    );
  }

  // A jump across a long playlist still follows every intervening curve.
  // Only rebuild when the beacon or its next segment leaves this window.
  void _followCursor() {
    final route = _route;
    if (route != null &&
        route.stops.isNotEmpty &&
        (_cursor.position < route.start ||
            _cursor.position + 1 > route.end &&
                route.end < widget.stops.length - 1)) {
      _route = _buildRoute(_cursor.position.floor());
    }
  }

  List<CosmosPosition> _highlights() {
    if (widget.stops.isNotEmpty) {
      final route = _route ??= _buildRoute(math.max(0, widget.stop));
      if (route.stops.isNotEmpty &&
          (widget.stop < route.start || widget.stop > route.end)) {
        _route = _buildRoute(math.max(0, widget.stop));
      }
      if (_route!.stops.isNotEmpty) return _route!.stops;
    }
    return [
      _position(widget.selected),
      if (widget.nearby.isNotEmpty) _position(widget.nearby.first),
    ];
  }

  void _fit({bool preserve = false, bool reset = false}) {
    // Never zoom into a temporary one-star selection, then zoom back out
    // when the nearest neighbor arrives. An explicit reset still takes effect.
    if (widget.awaitingNeighbors && !reset) return;
    _camera.fit(
      _framingView,
      _highlights(),
      route: widget.stops.isNotEmpty,
      preserveOffsets: preserve,
      resetOrientation: reset,
    );
  }

  void _layout(Size size) {
    final initial = _size.isEmpty;
    final resized = size != _size;
    _size = size;
    final target = widget.hudInset;
    if (target != _shiftTo) {
      _shiftFrom = _shift;
      _shiftTo = target;
      if (initial || _reduced || _shift >= size.width) {
        _shift = target;
        _shiftTime = 1;
      } else {
        _shiftTime = 0;
        _wake(currentFrame: true);
      }
    }
    if (resized) {
      if (widget.flightPose != null) {
        if (initial && widget.savedCameraState != null) {
          _restoredSavedCamera = true;
          _camera.restoreState(widget.savedCameraState!);
          _camera.advance(0, immediate: true);
        } else if (initial && widget.initialPose != null) {
          _camera.applyPose(widget.initialPose!);
          _camera.advance(0, immediate: true);
        }
      } else if (initial && widget.savedCameraState != null) {
        _restoredSavedCamera = true;
        _camera.restoreState(widget.savedCameraState!);
        _camera.advance(0, immediate: true);
      } else if (initial &&
          widget.awaitingNeighbors &&
          widget.initialPose != null) {
        _camera.applyPose(widget.initialPose!);
      } else {
        _fit(preserve: !initial);
        if (initial) {
          _camera.advance(0, immediate: true);
        } else {
          _camera.advanceFocus(0, immediate: true);
        }
      }
      _publishPose();
    }
  }

  void _finishMorph() {
    _previous = null;
    _interrupted = null;
    _oldMonthly = null;
    _morphTime = _blend = 1;
    _route = null;
  }

  void _wake({bool currentFrame = false}) {
    if (_reduced) {
      _camera.advance(0, immediate: true);
      _publishPose();
      _frame.value++;
    } else {
      if (currentFrame) _pendingSeconds ??= _frameInterval;
      if (!_ticker.isActive) {
        _last = Duration.zero;
        _ticker.start();
      }
    }
  }

  void _publishPose() {
    _publishYaw();
    final saved = widget.onCameraStateChanged;
    if (saved != null) {
      final state = _camera.saveState(shift: _shift);
      if (state != _lastEmittedCameraState) {
        _lastEmittedCameraState = state;
        if (SchedulerBinding.instance.schedulerPhase ==
            SchedulerPhase.persistentCallbacks) {
          if (!_posePersistScheduled) {
            _posePersistScheduled = true;
            WidgetsBinding.instance.addPostFrameCallback((_) {
              _posePersistScheduled = false;
              if (!mounted) return;
              final latest = _lastEmittedCameraState;
              if (latest != null) widget.onCameraStateChanged?.call(latest);
            });
          }
        } else {
          saved(state);
        }
      }
    }
    final notifier = widget.poseNotifier;
    if (notifier == null) return;
    final next = _camera.pose(shift: _shift);
    if (notifier.value == next) return;
    if (SchedulerBinding.instance.schedulerPhase ==
        SchedulerPhase.persistentCallbacks) {
      if (!_poseNotifyScheduled) {
        _poseNotifyScheduled = true;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          _poseNotifyScheduled = false;
          if (!mounted) return;
          final latest = _camera.pose(shift: _shift);
          final target = widget.poseNotifier;
          if (target != null && target.value != latest) {
            target.value = latest;
          }
        });
      }
    } else {
      notifier.value = next;
    }
  }

  void _publishYaw() {
    if (widget.yaw == null || widget.yaw!.value == _camera.yaw) return;
    if (SchedulerBinding.instance.schedulerPhase ==
        SchedulerPhase.persistentCallbacks) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) widget.yaw?.value = _camera.yaw;
      });
    } else {
      widget.yaw!.value = _camera.yaw;
    }
  }

  void _tick(Duration elapsed) {
    // A covered or offstage view may skip paint entirely.
    if (_pendingSeconds != null) _advanceScene();
    if (!_ticker.isActive) return;
    final seconds =
        (elapsed - _last).inMicroseconds / Duration.microsecondsPerSecond;
    _pendingSeconds = seconds <= 0 ? _frameInterval : seconds;
    _last = elapsed;
    _frame.value++;
  }

  // Tick callbacks run before parent rebuilds. Sample once, immediately
  // before projection, so an incoming selection or interrupted lens is
  // already visible on its first frame. Repainting twice cannot advance it.
  void _advanceScene() {
    final seconds = _pendingSeconds;
    if (seconds == null) return;
    _pendingSeconds = null;
    final dt = math.min(.05, seconds);
    if (_shiftTime < 1) {
      _shiftTime = math.min(1.0, _shiftTime + seconds / .42);
      final u = 1 - _shiftTime;
      _shift = _shiftFrom + (_shiftTo - _shiftFrom) * (1 - u * u * u);
    }
    if (_morphTime < 1) {
      _morphTime = math.min(1.0, _morphTime + dt / .60);
      final t = _morphTime, u = 1 - t;
      _blend = t < .5 ? 4 * t * t * t : 1 - 4 * u * u * u;
      _route = null;
      if (t >= 1) _finishMorph();
      _fit(preserve: true);
    }
    final traveling = _cursor.advance(seconds, widget.stop);
    _followCursor();
    final moving = _camera.advance(dt);
    _publishPose();
    if (!traveling && !moving && _morphTime >= 1 && _shiftTime >= 1) {
      _ticker.stop();
    }
  }

  /// Restore the camera orientation and frame the active constellation.
  void center() {
    _hasUserInteracted = true;
    _clearHover();
    _fit(reset: true);
    _wake();
  }

  /// Magnify the view around the current focal point.
  void zoom(double factor) {
    _hasUserInteracted = true;
    _clearHover();
    _camera.zoom(factor);
    _wake();
  }

  void _drag(Offset delta, {bool pan = false}) {
    _hasUserInteracted = true;
    _clearHover();
    _camera.drag(delta, pan: pan);
    _wake();
  }

  int _firstAnalyzedStop() {
    for (var i = 0; i < widget.stops.length; i++) {
      if (widget.stops[i].isAnalyzed(widget.map)) return i;
    }
    return -1;
  }

  int _lastAnalyzedStop() {
    for (var i = widget.stops.length - 1; i >= 0; i--) {
      if (widget.stops[i].isAnalyzed(widget.map)) return i;
    }
    return -1;
  }

  int _step(int delta) {
    if (widget.stops.isEmpty) {
      return (widget._index + delta) % widget._total;
    }
    final analyzed = widget._analyzedStops;
    if (analyzed.isEmpty) return -1;
    final pos = analyzed.indexOf(widget.stop);
    if (pos < 0) return -1;
    return (pos + delta).clamp(0, analyzed.length - 1);
  }

  String _counter(int delta) {
    if (widget.stops.isEmpty) {
      return '${_step(delta) + 1} / ${widget._total}';
    }
    final analyzed = widget._analyzedStops;
    final step = _step(delta);
    if (analyzed.isEmpty || step < 0) return '';
    return '${step + 1} / ${analyzed.length}';
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    final hardware = HardwareKeyboard.instance;
    if (event is KeyUpEvent ||
        hardware.isAltPressed ||
        hardware.isControlPressed ||
        hardware.isMetaPressed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    final arrow = switch (key) {
      LogicalKeyboardKey.arrowRight => const Offset(1, 0),
      LogicalKeyboardKey.arrowLeft => const Offset(-1, 0),
      LogicalKeyboardKey.arrowUp => const Offset(0, -1),
      LogicalKeyboardKey.arrowDown => const Offset(0, 1),
      _ => null,
    };
    if (arrow != null) {
      if (hardware.isShiftPressed) {
        _drag(arrow * 16);
      } else {
        final rtl = Directionality.of(context) == TextDirection.rtl;
        widget.onMove(((rtl ? -arrow.dx : arrow.dx) + arrow.dy).toInt());
      }
    } else if (key == LogicalKeyboardKey.home ||
        key == LogicalKeyboardKey.end) {
      if (widget.stops.isEmpty) {
        widget.onSelect(key == LogicalKeyboardKey.home ? 0 : widget._total - 1);
      } else {
        final target = key == LogicalKeyboardKey.home
            ? _firstAnalyzedStop()
            : _lastAnalyzedStop();
        if (target >= 0) widget.onSelectStop(target);
      }
    } else if (key == LogicalKeyboardKey.equal ||
        key == LogicalKeyboardKey.add ||
        key == LogicalKeyboardKey.numpadAdd) {
      zoom(1.25);
    } else if (key == LogicalKeyboardKey.minus ||
        key == LogicalKeyboardKey.numpadSubtract) {
      zoom(.8);
    } else if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter) {
      if (event is KeyDownEvent) widget.onActivate?.call();
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  void _down(PointerDownEvent event) {
    widget.focusNode.requestFocus();
    if (_pointers.isEmpty) {
      _moved = 0;
      _secondary = event.buttons & kSecondaryMouseButton != 0;
    } else {
      _moved = double.infinity;
    }
    _pointers[event.pointer] = event.localPosition;
  }

  void _move(PointerMoveEvent event) {
    final old = _pointers[event.pointer];
    if (old == null) return;
    final current = event.localPosition;
    final delta = current - old;
    _pointers[event.pointer] = current;
    _moved += delta.distance;
    if (_pointers.length == 1) {
      _drag(delta, pan: _secondary || HardwareKeyboard.instance.isShiftPressed);
    } else if (_pointers.length == 2) {
      final other = _pointers.entries
          .firstWhere((e) => e.key != event.pointer)
          .value;
      final before = (old - other).distance;
      final after = (current - other).distance;
      if (before > 1 && after > 1) {
        _hasUserInteracted = true;
        _camera.zoom(after / before);
      }
      _drag(delta * .5, pan: true);
    }
  }

  void _up(PointerUpEvent event) {
    if (_pointers.remove(event.pointer) == null ||
        _pointers.isNotEmpty ||
        _moved >= 5) {
      return;
    }
    // Every click resolves against the current frame. A second click never
    // overrides the selection's framing with a separate zoom operation.
    final target = _buffers.pick(event.localPosition);
    if (target == null) return;
    if (target.stop && target.index >= widget.stops.length) return;
    if (!target.stop && target.index >= widget.map.length) return;
    (target.stop ? widget.onSelectStop : widget.onSelect)(target.index);
    if ((target.stop || widget.stops.isEmpty) &&
        target.index == (target.stop ? widget.stop : widget.selected)) {
      _fit();
      _wake();
    }
  }

  void _wheel(PointerSignalEvent event) {
    if (event is PointerScaleEvent) {
      GestureBinding.instance.pointerSignalResolver.register(event, (_) {
        if (mounted) zoom(event.scale);
      });
      return;
    }
    if (event is! PointerScrollEvent || event.scrollDelta.dy == 0) return;
    GestureBinding.instance.pointerSignalResolver.register(event, (_) {
      if (!mounted) return;
      _hasUserInteracted = true;
      _clearHover();
      _camera.wheel(event.scrollDelta.dy);
      _wake();
    });
  }

  void _trackpad(PointerPanZoomUpdateEvent event) {
    // Native trackpad scrolling is delivered as a pan in content coordinates.
    // Match the browser's wheel direction, preserving pinch magnification.
    if (event.scale == 1 &&
        _trackpadScale == 1 &&
        !HardwareKeyboard.instance.isShiftPressed) {
      if (event.panDelta.dy != 0) {
        _hasUserInteracted = true;
        _clearHover();
        _camera.wheel(-event.panDelta.dy);
        _wake();
      }
      return;
    }
    _hasUserInteracted = true;
    _camera.zoom(event.scale / _trackpadScale);
    _trackpadScale = event.scale;
    _drag(event.panDelta, pan: true);
  }

  void _clearHover() {
    _hoverGeneration++;
    _hoverTimer?.cancel();
    _hover = null;
    _hoverLabel = null;
  }

  void _hoverAt(Offset? at) {
    final hit = at == null ? null : _buffers.pick(at);
    if (_hover == hit) return;
    setState(() {
      _clearHover();
      _hover = hit;
    });
    if (hit == null ||
        hit.stop ||
        hit.index >= widget.map.length ||
        hit.index == widget.selected) {
      return;
    }
    final fileId = widget.map.id(hit.index);
    // Coalesce a sweep across a dense cluster into a single metadata read.
    _hoverTimer = Timer(const Duration(milliseconds: 65), () async {
      final token = _hoverGeneration;
      final label = await widget.hoverTitle(fileId);
      if (mounted &&
          token == _hoverGeneration &&
          _hover == hit &&
          label != null &&
          label.isNotEmpty) {
        setState(() => _hoverLabel = label);
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final direction = Directionality.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final months = <({String short, String full})>[];
    if (widget.stops.firstOrNull?.month != null) {
      final locale = verifiedHistoryDateLocale(context);
      final short = DateFormat.MMM(locale);
      final full = DateFormat.yMMMM(locale);
      for (final stop in widget.stops) {
        final label = stop.month?.yearMonth ?? '';
        final date = parseCalendarDateUtc('$label-01');
        months.add((
          short: date == null ? label : short.format(date).toUpperCase(),
          full: date == null ? label : full.format(date).toUpperCase(),
        ));
      }
    }
    return Focus(
      canRequestFocus: false,
      skipTraversal: true,
      onKeyEvent: _key,
      child: FocusableActionDetector(
        focusNode: widget.focusNode,
        autofocus: widget.autofocus,
        includeFocusSemantics: false,
        onFocusChange: (_) => setState(() {}),
        onShowFocusHighlight: (show) => setState(() => _showFocus = show),
        child: Semantics(
          container: true,
          focusable: true,
          focused: widget.focusNode.hasPrimaryFocus,
          label: s.historyCosmosMap,
          value: switch (_counter(0)) {
            '' => widget.label,
            final counter => '${widget.label}, $counter',
          },
          hint: '${s.historyCosmosMapHelp} ${s.historyCosmosKeyHelp}',
          increasedValue: widget._canForward ? _counter(1) : null,
          decreasedValue: widget._canBack ? _counter(-1) : null,
          onIncrease: widget._canForward ? () => widget.onMove(1) : null,
          onDecrease: widget._canBack ? () => widget.onMove(-1) : null,
          onTap: widget.onActivate,
          customSemanticsActions: {
            CustomSemanticsAction(label: s.historyCosmosCenter): center,
            CustomSemanticsAction(label: s.historyCosmosZoomIn): () =>
                zoom(1.25),
            CustomSemanticsAction(label: s.historyCosmosZoomOut): () =>
                zoom(.8),
          },
          child: MouseRegion(
            cursor: _hover != null
                ? SystemMouseCursors.click
                : SystemMouseCursors.grab,
            onHover: (event) => _hoverAt(event.localPosition),
            onExit: (_) => _hoverAt(null),
            child: Listener(
              behavior: HitTestBehavior.opaque,
              onPointerSignal: _wheel,
              onPointerDown: _down,
              onPointerMove: _move,
              onPointerUp: _up,
              onPointerCancel: (event) => _pointers.remove(event.pointer),
              onPointerPanZoomStart: (_) {
                widget.focusNode.requestFocus();
                _trackpadScale = 1;
              },
              onPointerPanZoomUpdate: _trackpad,
              child: RepaintBoundary(
                child: LayoutBuilder(
                  builder: (context, constraints) {
                    _layout(constraints.biggest);
                    return CustomPaint(
                      painter: _SkyPainter(this, m, direction, scaler, months),
                      size: constraints.biggest,
                      isComplex: true,
                      willChange: _ticker.isActive,
                    );
                  },
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  @override
  void dispose() {
    _hoverTimer?.cancel();
    _ticker.dispose();
    _frame.dispose();
    _labels.dispose();
    super.dispose();
  }
}
