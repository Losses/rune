import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' show SemanticsAction;

import 'package:clock/clock.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart' show RenderRepaintBoundary;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app_main;
import '../providers/app_scale.dart';
import '../providers/history_scope.dart';
import '../providers/request_capabilities.dart';
import '../providers/responsive_providers.dart';
import '../screens/history/collection/history_artwork.dart';
import '../screens/history/cosmos/cosmos_camera.dart';
import '../screens/history/cosmos/cosmos_controller.dart';
import '../screens/history/cosmos/cosmos_controls.dart';
import '../screens/history/cosmos/cosmos_label_bounds.dart';
import '../screens/history/cosmos/cosmos_map.dart';
import '../screens/history/cosmos/cosmos_panel.dart';
import '../screens/history/cosmos/cosmos_route.dart';
import '../screens/history/cosmos/cosmos_sky.dart';
import '../screens/history/history_cosmos.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/widgets/cosmos_preview.dart';
import '../screens/history/widgets/cosmos_sidebar.dart';
import '../screens/history/widgets/history_interaction.dart';
import '../screens/history/widgets/history_metro.dart';
import '../utils/api/fetch_playlist_occurrences.dart';
import '../utils/api/history/cosmos_library.dart';
import '../utils/router/history.dart';
import '../utils/router/router_aware_flyout_controller.dart';
import '../utils/router/router_transition_parameter.dart';
import '../widgets/app_viewport.dart';
import '../widgets/router/no_effect_page_route.dart';
import '../widgets/router/router_animation.dart';
import '../widgets/router/rune_router_frame_implementation.dart';
import '../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart'
    show isCosmosHeroTransition;
import '../widgets/track_list/utils/internal_media_file.dart';
import '../widgets/playback_controller/static_menu_flyout.dart';

const _scope = HistoryPeriodScopeYear(year: 2026);
const _access = (
  metadata: true,
  resolve: true,
  steering: true,
  playlists: true,
  months: true,
  history: true,
  playback: true,
);

class _Grants extends Fake implements RequestCapabilities {
  _Grants({this.playback = true, this.playlists = true});
  final bool playback, playlists;
  static const _allowed = RequestCapabilityAvailable();

  @override
  String? get recordId => null;
  @override
  RequestCapability get cosmosInitRequest => _allowed;
  @override
  RequestCapability get fetchMediaFileByIdsRequest => _allowed;
  @override
  RequestCapability get historyArtworkRequest => _allowed;
  @override
  RequestCapability get cosmosNearbyRequest => _allowed;
  @override
  RequestCapability get fetchAllPlaylistsRequest =>
      playlists ? _allowed : const RequestCapabilityHidden();
  @override
  RequestCapability get fetchPlaylistOccurrencesRequest => _allowed;
  @override
  RequestCapability get cosmosMonthlyJourneyRequest => _allowed;
  @override
  RequestCapability get historyDeepPageRequest => _allowed;
  @override
  RequestCapability get resolveMixQueryRequest => _allowed;
  @override
  RequestCapability get playlistRevisionRequest => _allowed;
  @override
  RequestCapability get loadResolvedItemsRequest =>
      playback ? _allowed : const RequestCapabilityHidden();
}

CosmosInitResponse _signal({
  int count = 220,
  int lens = 0,
  bool analyzed = true,
}) {
  final data = ByteData(count * 20);
  for (var i = 0; i < count; i++) {
    final offset = i * 20;
    final a = i * 2.39996 + lens * .8;
    final r = .21 + .7 * math.sqrt(i / count);
    data
      ..setUint32(offset, i + 1, Endian.little)
      ..setFloat32(offset + 4, math.cos(a) * r, Endian.little)
      ..setFloat32(offset + 8, math.sin(i + lens) * .42, Endian.little)
      ..setFloat32(offset + 12, math.sin(a) * r, Endian.little)
      ..setUint8(offset + 16, analyzed ? i % 6 : 255)
      ..setUint8(offset + 17, analyzed ? 0 : 2)
      ..setUint16(offset + 18, i == 0 ? 23 : i % 11, Endian.little);
  }
  return CosmosInitResponse(
    packedSoa20b: data.buffer.asUint8List(),
    totalTracks: count,
    litTracks: count - count ~/ 11,
    brightestTrackKey: 'uuid-1',
    brightestFileId: 1,
    maxPlays: 23,
  );
}

CosmosMap _acrossMap() {
  final signal = _signal(count: 2);
  final bytes = ByteData.sublistView(signal.packedSoa20b as Uint8List);
  for (var i = 0; i < 2; i++) {
    bytes
      ..setFloat32(20 * i + 4, i == 0 ? -.89 : .89, Endian.little)
      ..setFloat32(20 * i + 8, 0, Endian.little)
      ..setFloat32(20 * i + 12, i == 0 ? -.46 : .46, Endian.little);
  }
  return CosmosMap.decode(signal);
}

InternalMediaFile _track(int id) => InternalMediaFile(
  id: id,
  track: 'uuid-$id',
  path: '',
  artist: 'Artist $id',
  album: 'Long album title with multiple words and 一张专辑',
  title: 'Track $id',
  duration: 120,
  coverArtPath: '',
  trackNumber: id,
);

class _Library extends CosmosLibrary {
  _Library({this.analyzed = true, this.count = 220});
  final bool analyzed;
  final int count;
  final calls = <int>[];
  final mapDates = <String>[];
  final monthDates = <String>[];
  Completer<List<CosmosMonthlyStop>>? pendingMonths;
  int previewCalls = 0;
  final pending = <int, Completer<CosmosInitResponse>>{};
  final metadata = <List<int>>[];
  final steering = <List<CosmosSteerWeight>>[];
  final seeds = <int>[];
  bool fail = false;
  bool failResolve = false;
  bool failMonths = false;
  Completer<Map<String, int>>? pendingResolve;
  final resolvedKeys = <String>[];
  int sessionCalls = 0;
  bool failSessions = false;
  bool emptySessions = false;
  Completer<PlaylistOccurrencePage>? pendingRoute;
  final pendingNeighbors = <int, Completer<List<int>>>{};

  @override
  Future<CosmosInitResponse> map(
    HistoryPeriodScope scope,
    String today,
    int lens, {
    bool previewOnly = false,
  }) async {
    calls.add(lens);
    mapDates.add(today);
    if (previewOnly) {
      previewCalls++;
      return _signal(count: 20).copyWith(totalTracks: 70000, litTracks: 8200);
    }
    if (fail) throw StateError('map unavailable');
    if (pending[lens] case final completer?) return completer.future;
    return _signal(count: count, lens: lens, analyzed: analyzed);
  }

  @override
  Future<List<InternalMediaFile>> tracks(List<int> ids) async {
    metadata.add(ids);
    return [for (final id in ids) _track(id)];
  }

  @override
  Future<Map<String, int>> resolve(Iterable<String> keys) async {
    resolvedKeys.addAll(keys);
    if (failResolve) throw StateError('lookup unavailable');
    if (pendingResolve case final pending?) return pending.future;
    return {for (final key in keys) key: int.parse(key.split('-').last)};
  }

  @override
  Future<List<Playlist>> playlists() async => const [
    Playlist(id: 25, name: 'Night Drive', group: 'Saved'),
    Playlist(id: 35, name: 'Train', group: 'Saved'),
  ];

  @override
  Future<PlaylistOccurrencePage> occurrences(
    int id,
    PlaylistOccurrenceCursor? cursor,
  ) async {
    if (pendingRoute case final blocked?) return blocked.future;
    if (cursor != null) return PlaylistOccurrencePage([_track(12)], null);
    return PlaylistOccurrencePage([
      _track(4),
      _track(3),
      _track(4),
      _track(9999),
    ], const PlaylistOccurrenceCursor(position: 4, occurrenceId: 'fourth'));
  }

  @override
  Future<List<int>> nearby(
    int seedFileId,
    List<CosmosSteerWeight> weights,
  ) async {
    seeds.add(seedFileId);
    if (pendingNeighbors[seedFileId] case final pending?) return pending.future;
    if (weights.isEmpty) return [];
    steering.add(weights);
    return [11, 12, 13, 14, 15];
  }

  @override
  Future<List<CosmosMonthlyStop>> months(
    HistoryPeriodScope scope,
    String today,
    int lens,
  ) async {
    monthDates.add(today);
    if (failMonths) throw StateError('months unavailable');
    if (pendingMonths case final pending?) return pending.future;
    return [
      for (var i = 1; i <= 3; i++)
        CosmosMonthlyStop(
          yearMonth: '2026-0$i',
          plays: 60 * i,
          fileId: i + 1,
          x: i * .2,
          y: lens * .1,
          z: 0,
        ),
    ];
  }

  @override
  Future<List<HistorySessionSummary>> sessions(
    HistoryPeriodScope scope,
    String today,
  ) async {
    sessionCalls++;
    if (failSessions) throw StateError('sessions unavailable');
    if (emptySessions) return [];
    return [
      HistorySessionSummary(
        sessionId: 'late',
        deviceId: 'device',
        localDate: '2026-01-31',
        startedAt: '2026-01-31T23:52:00-07:00',
        endedAt: '2026-01-31T23:58:00-07:00',
        plays: 3,
        listenedMs: 360000,
        skippedPlays: 0,
        segments: [
          for (final (minute, id) in [(52, 2), (54, 3), (56, 2)])
            HistorySessionSegment(
              trackKey: 'uuid-$id',
              title: 'Track $id',
              artist: 'Artist $id',
              startedAt: '2026-01-31T23:$minute:00-07:00',
              listenedMs: 120000,
              outcome: HistoryPlayOutcome.playedThrough,
            ),
        ],
      ),
    ];
  }

  @override
  Future<List<String>> day(
    HistoryPeriodScope scope,
    String today,
    String date,
  ) async => ['uuid-6', 'uuid-4', 'uuid-6'];
}

class _ManyPathsLibrary extends _Library {
  @override
  Future<List<Playlist>> playlists() async => [
    for (var i = 1; i <= 12; i++)
      Playlist(
        id: i,
        name: 'Choice $i · a long name that wraps onto a second line',
        group: 'Saved',
      ),
  ];
}

CosmosController _controller(_Library library, {CosmosMap? map}) {
  final sidebar = CosmosSidebarController();
  final controller = CosmosController(
    library: library,
    scope: _scope,
    today: '2026-12-15',
    map: map ?? CosmosMap.decode(_signal()),
    access: _access,
    sidebar: sidebar,
  );
  addTearDown(() {
    controller.dispose();
    sidebar.dispose();
  });
  return controller;
}

Finder _button(String text) => find.byWidgetPredicate(
  (widget) => widget is HistoryAction && widget.label.startsWith(text),
);

Finder _traitButton(String text) => find.descendant(
  of: find.byWidgetPredicate(
    (widget) =>
        widget is Tooltip && (widget.message?.startsWith(text) ?? false),
  ),
  matching: find.byType(ToggleButton),
);

Future<void> _page(
  WidgetTester tester, {
  required _Library library,
  HistoryScopeProvider? history,
  Size size = const Size(1280, 800),
  HistoryCosmosParameter? parameter,
  bool reduce = false,
  bool rtl = false,
  double scale = 1,
  AppScaleProvider? zoom,
  ValueNotifier<FluentThemeData>? themes,
  Locale locale = const Locale('en'),
  Widget? child,
}) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  final screen = ScreenSizeProvider.withWriter(
    null,
    (_) async {},
    persistenceEnabled: false,
  );
  final responsive = ResponsiveProvider(screen, () async => null);
  final scope = history ?? HistoryScopeProvider(initialScope: _scope);
  addTearDown(() {
    scope.dispose();
    responsive.dispose();
    screen.dispose();
    tester.view.resetPhysicalSize();
    tester.view.resetDevicePixelRatio();
  });
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: screen),
        ChangeNotifierProvider.value(value: responsive),
        ChangeNotifierProvider.value(value: scope),
        if (zoom != null) ChangeNotifierProvider.value(value: zoom),
      ],
      child: FluentApp(
        locale: locale,
        navigatorObservers: [FlyoutRouteObserver()],
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, content) => MediaQuery(
          data: MediaQuery.of(context).copyWith(
            textScaler: TextScaler.linear(scale),
            disableAnimations: reduce,
            highContrast: reduce,
          ),
          child: Directionality(
            textDirection: rtl ? TextDirection.rtl : TextDirection.ltr,
            child: themes == null
                ? zoom == null
                      ? content!
                      : AppViewport(child: content!)
                : ValueListenableBuilder(
                    valueListenable: themes,
                    child: content,
                    builder: (context, theme, child) =>
                        FluentTheme(data: theme, child: child!),
                  ),
          ),
        ),
        home:
            child ?? HistoryCosmosPage(library: library, parameter: parameter),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

CosmosSky _sky(WidgetTester tester) =>
    tester.widget<CosmosSky>(find.byType(CosmosSky));

void main() {
  setUpAll(() {
    app_main.cafeMode = false;
  });
  setUp(() => $history.reset(historyCosmosRoute));
  tearDown(() => $history.reset('/library'));

  test('label grid matches exact overlap checks and resets between frames', () {
    final grid = CosmosLabelBounds();
    final random = math.Random(254);
    Rect next() => Rect.fromLTWH(
      random.nextInt(1300) - 40.0,
      random.nextInt(900) - 40.0,
      random.nextDouble() * 52 + 8,
      random.nextDouble() * 20 + 8,
    );
    for (final count in [257, 4, 512]) {
      grid.clear();
      final occupied = <Rect>[const Rect.fromLTWH(1080, 0, 460, 800)];
      grid.add(occupied.first);
      for (var i = 0; i < count; i++) {
        final marker = next();
        occupied.add(marker);
        grid.add(marker);
        for (var j = 0; j < 8; j++) {
          final label = next();
          expect(grid.overlaps(label), occupied.any(label.overlaps));
        }
      }
    }
  });

  test(
    'perspective fit and near-plane clipping match the reference camera',
    () {
      final view = CosmosViewport(const Size(1280, 800), shift: 580);
      final camera = CosmosCamera();
      const points = <CosmosPosition>[
        (x: .22, y: .12, z: .3),
        (x: .88, y: -.4, z: -.5),
        (x: -.05, y: .6, z: .4),
        (x: -.9, y: -.54, z: -.47),
      ];
      expect(view.centerX, 350);
      expect(view.centerY, 467);
      expect(view.safeWidth, 660);
      expect(view.safeHeight, 550);
      expect(camera.project(view)((x: 0, y: 0, z: 3.5)), isNull);
      camera.fit(view, points, route: true);
      camera.advance(0, immediate: true);
      expect(camera.distance, lessThan(1.7862084566090246));
      expect(camera.distance, greaterThanOrEqualTo(.35));
      final project = camera.project(view);
      final safe = Rect.fromCenter(
        center: Offset(view.centerX, view.centerY),
        width: view.safeWidth,
        height: view.safeHeight,
      );
      for (final p in points) {
        final pt = project(p)!.point;
        expect(safe.contains(pt), isTrue, reason: '$pt outside $safe');
      }
    },
  );

  test('pairs and trajectories turn to reveal their dominant span', () {
    final view = CosmosViewport(const Size(1280, 800), shift: 84);
    const pair = <CosmosPosition>[
      (x: 0, y: 0, z: 0),
      (x: .25, y: .14, z: -.62),
    ];
    final camera = CosmosCamera();
    camera.fit(view, pair, route: true);
    camera.advance(0, immediate: true);
    expect(camera.yaw, closeTo(.93, 1e-9));
    expect(camera.distance, greaterThanOrEqualTo(.35));
    final routeYaw = camera.yaw;
    camera.fit(view, pair, preserveOffsets: true);
    camera.advance(0, immediate: true);
    expect(camera.yaw, closeTo(routeYaw, 1e-9));
    final pairCamera = CosmosCamera();
    pairCamera.fit(view, pair);
    pairCamera.advance(0, immediate: true);
    expect(pairCamera.yaw, closeTo(.93, 1e-9));
    expect(pairCamera.distance, closeTo(.6618925338018998, 1e-9));
    final first = pairCamera.project(view)(pair.first)!.point;
    final last = pairCamera.project(view)(pair.last)!.point;
    expect(first.dx, closeTo(782.8278349531611, 1e-7));
    expect(first.dy, closeTo(687, 1e-7));
    expect(last.dx, closeTo(413.17220762138584, 1e-7));
    expect(last.dy, closeTo(247.00005067635146, 1e-7));
  });

  test(
    'perspective fit keeps both beacons inside the narrowest Rune slots',
    () {
      final horizontal = (x: math.cos(.48), y: 0.0, z: math.sin(.48));
      final vertical = (
        x: -math.sin(.54) * math.sin(.48),
        y: math.cos(.54),
        z: math.sin(.54) * math.cos(.48),
      );
      for (final (size, axis) in [
        (const Size(120, 600), horizontal),
        (const Size(580, 130), vertical),
      ]) {
        for (final route in [true, false]) {
          final camera = CosmosCamera();
          final view = CosmosViewport(size);
          final points = [axis, axis * -1];
          camera.fit(view, points, route: route);
          camera.advance(0, immediate: true);
          final visible = (Offset.zero & size).deflate(route ? 19.99 : 25.99);
          for (final point in points) {
            expect(
              visible.contains(camera.project(view)(point)!.point),
              isTrue,
            );
          }
        }
      }
    },
  );

  test(
    'camera easing, pan, drag limits and wheel preserve the same physical scale',
    () {
      final camera = CosmosCamera();
      camera.drag(const Offset(80, 70));
      expect(camera.advance(.016), isTrue);
      final alpha = 1 - math.exp(-9.5 * .016);
      expect(camera.yaw, closeTo(.48 + 80 * .007 * alpha, 1e-12));
      expect(camera.pitch, closeTo(.54 + 70 * .007 * alpha, 1e-12));
      camera.drag(const Offset(100, 70), pan: true);
      camera.wheel(-120);
      final yaw = camera.yaw;
      camera.advance(0, immediate: true);
      expect(camera.focus.x, closeTo(-.30 * math.cos(yaw), 1e-12));
      expect(camera.focus.y, closeTo(.21, 1e-12));
      expect(camera.focus.z, closeTo(-.30 * math.sin(yaw), 1e-12));
      expect(camera.distance, closeTo(2.35 * math.exp(-120 * .0014), 1e-12));
      camera.drag(const Offset(0, 1000));
      camera.wheel(-10000);
      camera.advance(0, immediate: true);
      expect(camera.pitch, 1.22);
      expect(camera.distance, closeTo(2.35 * .45, 1e-12));
      camera.drag(const Offset(0, -2000));
      camera.wheel(10000);
      camera.advance(0, immediate: true);
      expect(camera.pitch, -1.22);
      expect(camera.distance, 4.8);
      const p = (x: -.32, y: .22, z: .78);
      final view = CosmosViewport(const Size(720, 400));
      camera.fit(view, [p]);
      for (var i = 0; i < 240; i++) {
        camera.advance(1 / 120);
      }
      expect(camera.advance(1 / 120), isFalse);
      expect((camera.focus - p).length, lessThan(1e-12));
      expect(camera.distance, .3);
      camera.zoom(2);
      camera.fit(view, [p], preserveOffsets: true);
      camera.advance(0, immediate: true);
      expect(camera.distance, .3);
      camera.fit(view, [p], resetOrientation: true);
      camera.advance(0, immediate: true);
      expect(camera.yaw, .48);
      expect(camera.pitch, .54);
      expect(camera.distance, .3);
    },
  );

  test(
    'natural route spline and amplified monthly centroids retain their stops',
    () {
      const stops = <CosmosPosition>[
        (x: -.05, y: 0, z: 0),
        (x: 0, y: 0, z: 0),
        (x: 0, y: 0, z: 0),
        (x: .05, y: 0, z: 0),
      ];
      final route = CosmosRoute(0, stops);
      expect(route.samples, hasLength(97));
      for (final (i, p) in stops.indexed) {
        expect(route.samples[i * 32], p);
      }
      expect(route.samples.every((p) => p.length.isFinite), isTrue);
      expect(CosmosRoute.monthly(stops).first.x, closeTo(-.26, 1e-12));
      final large = CosmosRoute.monthly([
        (x: 1, y: 1, z: 0),
        (x: 1, y: -1, z: 0),
      ]);
      expect(large.first.x, 1);
      expect(large.first.y, .96);
      expect(large.last.y, -.96);
    },
  );

  testWidgets('each click picks a star in the current projection', (
    tester,
  ) async {
    final library = _Library(count: 2, analyzed: false);
    await _page(tester, library: library, reduce: true);
    final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
    final bounds = tester.getRect(find.byType(CosmosSky));
    final at = bounds.topLeft + state.debugPose.project(1)!.point;
    await tester.tapAt(at);
    await tester.pumpAndSettle();
    expect(_sky(tester).selected, 1);
    final other = bounds.topLeft + state.debugPose.project(0)!.point;
    await tester.tapAt(other);
    await tester.pump();
    expect(_sky(tester).selected, 0);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'a secondary click picks under five pixels of travel and otherwise pans',
    (tester) async {
      await _page(
        tester,
        library: _Library(count: 2, analyzed: false),
        reduce: true,
      );
      final sky = find.byType(CosmosSky);
      final state = tester.state<CosmosSkyState>(sky);
      final at = tester.getTopLeft(sky) + state.debugPose.project(1)!.point;
      final right = await tester.createGesture(
        kind: PointerDeviceKind.mouse,
        buttons: kSecondaryMouseButton,
      );
      // Travel is cumulative. A drag returning to its start still pans.
      await right.down(at);
      await right.moveBy(const Offset(2.5, 0));
      await right.moveBy(const Offset(-2.5, 0));
      await right.up();
      await tester.pump();
      expect(_sky(tester).selected, 0);
      await right.down(at);
      await right.moveBy(const Offset(2, 0));
      await right.moveBy(const Offset(-2, 0));
      await right.up();
      await tester.pump();
      expect(_sky(tester).selected, 1);
      final picked = state.debugPose;
      await right.down(at);
      await right.up();
      await tester.pump();
      expect(state.debugPose.focus, picked.focus);
      expect(state.debugPose.distance, picked.distance);
      expect($history.isCurrentContextMenu, isFalse);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'high refresh input samples the first frame and trackpad scroll matches wheel direction',
    (tester) async {
      tester.view.display.refreshRate = 120;
      addTearDown(tester.view.display.resetRefreshRate);
      await _page(tester, library: _Library());
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final at = tester.getCenter(find.byType(CosmosSky));
      final initialYaw = state.debugPose.yaw;
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.down(at);
      await mouse.moveBy(const Offset(80, 0));
      await mouse.up();
      await tester.pump(const Duration(microseconds: 8333));
      expect(
        state.debugPose.yaw,
        closeTo(initialYaw + 80 * .007 * (1 - math.exp(-9.5 * .008333)), 1e-9),
      );
      await tester.pumpAndSettle();
      final initial = state.debugPose;
      final pad = await tester.createGesture(kind: PointerDeviceKind.trackpad);
      await pad.panZoomStart(at);
      await pad.panZoomUpdate(at, pan: const Offset(0, -80));
      await pad.panZoomEnd();
      await tester.pumpAndSettle();
      expect(
        state.debugPose.distance,
        closeTo(initial.distance * math.exp(.0014 * 80), 1e-9),
      );
      expect(state.debugPose.focus, initial.focus);
      final magnified = state.debugPose.distance;
      await pad.panZoomStart(at);
      await pad.panZoomUpdate(at, scale: 1.15);
      await pad.panZoomUpdate(at, scale: 1.25);
      await pad.panZoomEnd();
      await tester.pumpAndSettle();
      expect(
        state.debugPose.distance,
        closeTo((magnified / 1.25).clamp(.3, 4.8), 1e-9),
      );
      await tester.sendEventToBinding(
        PointerScaleEvent(position: at, scale: .8),
      );
      await tester.pumpAndSettle();
      expect(state.debugPose.distance, closeTo(magnified, 1e-9));
    },
  );

  testWidgets('a delayed ranking never frames the new star on its own', (
    tester,
  ) async {
    final library = _Library();
    await _page(tester, library: library);
    final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
    final before = state.debugPose;
    final ranking = library.pendingNeighbors[73] = Completer();
    _sky(tester).onSelect(72);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 150));
    expect(_sky(tester).selected, 72);
    expect(_sky(tester).nearby, isEmpty);
    expect(state.debugPose.distance, before.distance);
    expect(state.debugPose.focus, before.focus);
    ranking.complete([2, 3, 4]);
    await tester.pumpAndSettle();
    expect(_sky(tester).nearby, [1, 2, 3]);
    expect(state.debugPose.focus, isNot(before.focus));
  });

  testWidgets(
    'a ranking received while the phone drawer folds clears the final rail',
    (tester) async {
      final focus = FocusNode();
      addTearDown(focus.dispose);
      final map = _acrossMap();
      late StateSetter update;
      var open = true, pending = false;
      await _page(
        tester,
        library: _Library(),
        size: const Size(390, 760),
        child: StatefulBuilder(
          builder: (context, set) {
            update = set;
            return CosmosSky(
              map: map,
              lens: CosmosLens.semantic,
              selected: open ? 0 : 1,
              nearby: open || pending ? const [] : const [0],
              awaitingNeighbors: pending,
              stops: const [],
              stop: 0,
              drawerOpen: open,
              hudInset: open ? 0 : 80,
              railWidth: open ? 0 : 80,
              label: 'Map',
              title: 'Track',
              hoverTitle: (_) async => null,
              onSelect: (_) {},
              onSelectStop: (_) {},
              onMove: (_) {},
              onActivate: null,
              focusNode: focus,
            );
          },
        ),
      );
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final before = state.debugPose;
      update(() {
        open = false;
        pending = true;
      });
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));
      expect(state.debugPose.focus, before.focus);
      expect(state.debugPose.distance, before.distance);
      update(() => pending = false);
      await tester.pumpAndSettle();
      final pose = state.debugPose;
      expect(pose.shift, 80);
      for (final id in [0, 1]) {
        expect(pose.project(id)!.point.dx, inInclusiveRange(26, 390 - 80 - 26));
      }
    },
  );

  testWidgets(
    'a new selection moves the camera in the same frame as the highlight',
    (tester) async {
      tester.view.display.refreshRate = 60;
      addTearDown(tester.view.display.resetRefreshRate);
      await _page(tester, library: _Library());
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final before = state.debugPose;
      _sky(tester).onSelect(72);
      await tester.pump(const Duration(microseconds: 16667));
      expect(_sky(tester).selected, 72);
      final first = state.debugPose;
      await tester.pumpAndSettle();
      final end = state.debugPose;
      expect((end.focus - before.focus).length, greaterThan(.01));
      final alpha = 1 - math.exp(-9.5 * .016667);
      final expected = before.focus.toward(end.focus, alpha);
      expect((first.focus - expected).length, lessThan(1e-9));
      expect(
        first.distance,
        closeTo(
          before.distance + (end.distance - before.distance) * alpha,
          1e-9,
        ),
      );
    },
  );

  testWidgets(
    'mobile and desktop reserve the physical right side even in RTL',
    (tester) async {
      final focus = FocusNode();
      addTearDown(focus.dispose);
      final map = CosmosMap.decode(_signal(count: 1));
      var inset = 84.0;
      late StateSetter update;
      await _page(
        tester,
        library: _Library(),
        rtl: true,
        child: StatefulBuilder(
          builder: (context, set) {
            update = set;
            return CosmosSky(
              map: map,
              lens: CosmosLens.semantic,
              selected: 0,
              nearby: const [],
              stops: const [],
              stop: 0,
              hudInset: inset,
              railWidth: inset < 100 ? inset : 0,
              label: 'Map',
              title: 'Track',
              hoverTitle: (_) async => null,
              onSelect: (_) {},
              onSelectStop: (_) {},
              onMove: (_) {},
              onActivate: null,
              focusNode: focus,
            );
          },
        ),
      );
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      double x() => state.debugPose.project(0)!.point.dx;
      expect(x(), closeTo(598, 1e-7));
      expect(state.debugPose.distance, .3);
      update(() => inset = 580);
      await tester.pumpAndSettle();
      expect(x(), closeTo(350, 1e-7));
      tester.view.physicalSize = const Size(390, 760);
      update(() => inset = 80);
      await tester.pumpAndSettle();
      expect(x(), closeTo(155, 1e-7));
      update(() => inset = 0);
      await tester.pumpAndSettle();
      expect(x(), closeTo(195, 1e-7));
      expect(tester.takeException(), isNull);
    },
  );

  for (final reduced in [false, true]) {
    testWidgets(
      'a stop picked in the phone overlay clears both edges, reduced motion $reduced',
      (tester) async {
        final focus = FocusNode();
        addTearDown(focus.dispose);
        final map = _acrossMap();
        late StateSetter update;
        var open = true;
        await _page(
          tester,
          library: _Library(),
          reduce: reduced,
          size: const Size(390, 760),
          child: StatefulBuilder(
            builder: (context, set) {
              update = set;
              return CosmosSky(
                map: map,
                lens: CosmosLens.semantic,
                selected: open ? 0 : 1,
                nearby: const [],
                stops: const [CosmosStop(1), CosmosStop(2)],
                stop: open ? 0 : 1,
                pathId: 'across',
                drawerOpen: open,
                hudInset: open ? 0 : 80,
                railWidth: open ? 0 : 80,
                label: 'Route',
                title: 'Across',
                hoverTitle: (_) async => null,
                onSelect: (_) {},
                onSelectStop: (_) {},
                onMove: (_) {},
                onActivate: null,
                focusNode: focus,
              );
            },
          ),
        );
        final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
        for (final width in [390.0, 320.0, 272.0]) {
          tester.view.physicalSize = Size(width, 760);
          update(() => open = true);
          await tester.pumpAndSettle();
          update(() => open = false);
          await tester.pumpAndSettle();
          final pose = state.debugPose;
          expect(pose.shift, 80);
          for (final id in [0, 1]) {
            expect(
              pose.project(id)!.point.dx,
              inInclusiveRange(19.99, width - 99.99),
              reason: 'width $width',
            );
          }
          expect(pose.beacon!.point, pose.project(1)!.point);
        }
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'long route cursor and interrupted 520ms highlight, reduced motion $reduced',
      (tester) async {
        final focus = FocusNode();
        addTearDown(focus.dispose);
        final map = CosmosMap.decode(_signal(count: 512));
        final stops = List.generate(512, (i) => CosmosStop(i + 1));
        var stop = 0;
        var pathId = 'outbound';
        late StateSetter update;
        await _page(
          tester,
          library: _Library(),
          reduce: reduced,
          child: StatefulBuilder(
            builder: (context, set) {
              update = set;
              return CosmosSky(
                map: map,
                lens: CosmosLens.semantic,
                selected: stop,
                nearby: const [],
                stops: stops,
                stop: stop,
                pathId: pathId,
                label: 'Route',
                title: 'Track ${stop + 1}',
                hoverTitle: (_) async => null,
                onSelect: (_) {},
                onSelectStop: (i) => set(() => stop = i),
                onMove: (delta) => set(() => stop += delta),
                onActivate: null,
                focusNode: focus,
              );
            },
          ),
        );
        final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
        expect(state.debugPose.highlight, hasLength(49));
        update(() => stop = 511);
        await tester.pump();
        expect(state.debugPose.cursor, reduced ? 511 : 0);
        expect(state.debugPose.moving, !reduced);
        if (!reduced) {
          await tester.pump(const Duration(milliseconds: 260));
          final half = state.debugPose;
          expect(half.cursor, 255.5);
          expect(half.highlight!.first, half.beacon!.point);
          // Reverse while moving. The new trajectory departs from the point
          // the previous one reaches on this frame, including elapsed time.
          update(() => stop = 12);
          await tester.pump(const Duration(milliseconds: 130));
          expect(state.debugPose.cursor, closeTo(511 * .9375, 1e-8));
          await tester.pump(const Duration(milliseconds: 260));
          expect(state.debugPose.cursor, closeTo((511 * .9375 + 12) / 2, 1e-8));
          await tester.pump(const Duration(milliseconds: 260));
          expect(state.debugPose.cursor, 12);
          expect(state.debugPose.moving, isFalse);
          expect(state.debugPose.beacon, state.debugPose.project(12));
          update(() => stop = 321);
          await tester.pump();
          await tester.pump(const Duration(milliseconds: 180));
          expect(state.debugPose.moving, isTrue);
        }
        update(() {
          pathId = 'return';
          stop = 511;
        });
        await tester.pump();
        expect(state.debugPose.cursor, 511);
        expect(state.debugPose.moving, isFalse);
        expect(state.debugPose.highlight, isNull);
        await tester.pumpAndSettle();
        expect(state.debugPose.beacon, state.debugPose.project(511));
        expect(tester.binding.hasScheduledFrame, isFalse);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets('double-clicking the same star does not zoom', (tester) async {
    final picks = <int>[];
    final focus = FocusNode();
    addTearDown(focus.dispose);
    await _page(
      tester,
      library: _Library(),
      child: CosmosSky(
        map: CosmosMap.decode(_signal(count: 1)),
        lens: CosmosLens.semantic,
        selected: 0,
        nearby: const [],
        stops: const [],
        stop: 0,
        drawerOpen: false,
        hudInset: 0,
        railWidth: 0,
        label: 'Map',
        title: 'Track',
        hoverTitle: (_) async => null,
        onSelect: picks.add,
        onSelectStop: (_) {},
        onMove: (_) {},
        onActivate: null,
        focusNode: focus,
      ),
    );
    final sky = find.byType(CosmosSky);
    final state = tester.state<CosmosSkyState>(sky);
    final before = state.debugPose;
    final index = _sky(tester).selected;
    Offset position() =>
        tester.getTopLeft(sky) + state.debugPose.project(index)!.point;
    final at = position();
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.down(at);
    await mouse.up();
    await tester.pump(kDoubleTapTimeout ~/ 2);
    expect(picks, [index]);
    await mouse.down(at);
    await mouse.up();
    await tester.pumpAndSettle();
    expect(picks, [index, index]);
    expect(state.debugPose.distance, closeTo(before.distance, 1e-9));
    expect(state.debugPose.focus, before.focus);
  });

  testWidgets(
    'pointer orbit, two-finger pan, wheel and reset settle without a library query',
    (tester) async {
      // Exercise a full draw batch in the widget test's virtual clock.
      // The real isolate handoff above 8192 is covered by the map tests.
      final library = _Library(count: 8192);
      await _page(tester, library: library);
      final rect = tester.getRect(find.byType(CosmosSky));
      final yaw = _sky(tester).yaw!;
      final startYaw = yaw.value;
      final draggedYaw = startYaw + 80 * .007;
      final calls = library.metadata.length;
      final mapRequests = library.calls.length;
      final rankings = library.seeds.length;
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.down(rect.center);
      await mouse.moveBy(const Offset(80, 10));
      await mouse.up();
      await tester.pump(const Duration(milliseconds: 16));
      expect(yaw.value, greaterThan(startYaw));
      expect(yaw.value, lessThan(draggedYaw));
      await tester.pumpAndSettle();
      expect(yaw.value, closeTo(draggedYaw, 1e-9));
      final right = await tester.createGesture(
        kind: PointerDeviceKind.mouse,
        buttons: kSecondaryMouseButton,
      );
      await right.down(rect.center);
      await right.moveBy(const Offset(30, 10));
      await right.up();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await mouse.down(rect.center);
      await mouse.moveBy(const Offset(-30, -10));
      await mouse.up();
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      expect(yaw.value, closeTo(draggedYaw, 1e-9));
      await tester.sendEventToBinding(
        PointerScrollEvent(
          position: rect.center,
          scrollDelta: const Offset(0, -80),
        ),
      );
      await tester.pumpAndSettle();
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final beforePinch = state.debugPose;
      final a = await tester.startGesture(rect.center - const Offset(40, 0));
      final b = await tester.startGesture(rect.center + const Offset(40, 0));
      await a.moveBy(const Offset(-20, 15));
      await b.moveBy(const Offset(20, 15));
      await a.up();
      await b.up();
      await tester.pumpAndSettle();
      expect(yaw.value, closeTo(draggedYaw, 1e-9));
      final afterPinch = state.debugPose;
      expect(
        afterPinch.distance,
        closeTo((beforePinch.distance / 1.5).clamp(.3, 4.8), 1e-9),
      );
      expect(afterPinch.focus.x, closeTo(beforePinch.focus.x, 1e-9));
      expect(
        afterPinch.focus.y,
        closeTo(beforePinch.focus.y + 15 * .003, 1e-9),
      );
      expect(afterPinch.focus.z, closeTo(beforePinch.focus.z, 1e-9));
      await tester.tap(_button('Center on selected track'));
      await tester.pumpAndSettle();
      final sky = _sky(tester);
      final reference = CosmosCamera();
      reference.fit(CosmosViewport(rect.size, shift: sky.hudInset), [
        sky.map.position(sky.selected),
        sky.map.position(sky.nearby.first),
      ], resetOrientation: true);
      reference.advance(0, immediate: true);
      expect(yaw.value, reference.yaw);
      expect(library.metadata, hasLength(calls));
      expect(library.calls, hasLength(mapRequests));
      expect(library.seeds, hasLength(rankings));
      expect(tester.binding.hasScheduledFrame, isFalse);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'the open drawer shifts the optical center without resizing the canvas',
    (tester) async {
      tester.view.display.refreshRate = 60;
      addTearDown(tester.view.display.resetRefreshRate);
      await _page(tester, library: _Library());
      final rect = tester.getRect(find.byType(CosmosSky));
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final before = state.debugPose;
      expect(before.shift, 84);
      expect(tester.getCenter(_button('Nearby')).dx, 1280 - 32);
      expect(tester.getCenter(_button('Map lens')).dx, lessThan(190));
      await tester.sendKeyEvent(LogicalKeyboardKey.keyI);
      await tester.pump(const Duration(microseconds: 16667));
      expect(
        state.debugPose.shift,
        closeTo(84 + (400 - 84) * (1 - math.pow(1 - .016667 / .42, 3)), 1e-9),
      );
      await tester.pumpAndSettle();
      expect(state.debugPose.shift, 400);
      expect(find.text('Explore'), findsOneWidget);
      expect(state.debugPose.focus, before.focus);
      expect(state.debugPose.distance, before.distance);
      expect(tester.getRect(find.byType(CosmosSky)), rect);
      expect(_sky(tester).hudInset, 400);
      expect(_sky(tester).drawerOpen, isTrue);
      expect(_sky(tester).drill, isFalse);
      await tester.tap(_button('Routes'));
      await tester.pumpAndSettle();
      expect(tester.getRect(find.byType(CosmosSky)), rect);
      expect(_sky(tester).hudInset, 580);
      expect(_sky(tester).drill, isTrue);
      expect(find.byType(TextBox), findsNothing);
      expect(find.text('Night Drive'), findsOneWidget);
      expect(_sky(tester).stops, hasLength(3));
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 0);
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'packed map validates records, caps the draw batch and retains all IDs',
    () {
      final map = CosmosMap.decode(_signal(count: 20000));
      expect(map.length, 20000);
      expect(map.sample, hasLength(8192));
      expect(map.sample.toSet(), hasLength(map.sample.length));
      expect(map.indexOf(20000), 19999);
      expect(map.indexOf(20001), isNull);
      expect(map.nearby(19999), hasLength(7));
      expect(map.nearby(19999), isNot(contains(19999)));
      expect(map.worlds, hasLength(6));
      final listening = CosmosMap.decode(_signal(analyzed: false));
      expect(listening.analyzed, 0);
      expect(listening.world(0), isNull);
      expect(listening.nearby(0), isNotEmpty);
      final invalid = _signal(count: 3);
      invalid.packedSoa20b[20] = 1;
      expect(() => CosmosMap.decode(invalid), throwsFormatException);
      final badPoint = _signal(count: 1);
      ByteData.sublistView(
        badPoint.packedSoa20b as Uint8List,
      ).setFloat32(4, double.nan, Endian.little);
      expect(() => CosmosMap.decode(badPoint), throwsFormatException);
    },
  );

  test(
    'large map spatial index agrees with exact nearest-neighbor search',
    () async {
      for (final analyzed in [true, false]) {
        final response = _signal(count: 13100, analyzed: analyzed);
        final map = await CosmosMap.fromSignal(response);
        final reference = CosmosMap.decode(response, interactive: false);
        for (final index in [0, 30, 1452, 7000, 10345, 11778, 13099]) {
          expect(map.nearby(index), reference.nearby(index));
        }
      }
    },
  );

  test('late neighbors cannot re-rank a different selection', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start();
    library.pendingNeighbors[2] = Completer();
    c.select(1);
    c.select(15);
    await Future<void>.delayed(Duration.zero);
    final result = c.nearby;
    expect(result, hasLength(7));
    library.pendingNeighbors[2]!.complete(const [9]);
    await Future<void>.delayed(Duration.zero);
    expect(c.nearby, same(result));
    expect(c.track?.id, 16);
    c.select(0);
    expect(library.seeds, [1, 2, 16]);
  });

  test(
    'tuning replaces the camera pair only when the ranking arrives',
    () async {
      final library = _Library();
      final c = _controller(library);
      await c.start();
      final previous = c.nearby;
      final pending = library.pendingNeighbors[1] = Completer<List<int>>();
      c.tune(CosmosTrait.piano);
      expect(c.nearby, same(previous));
      expect(c.loadingTracks, isTrue);
      pending.complete([7, 12]);
      await Future<void>.delayed(Duration.zero);
      expect(c.nearby.map(c.map.id), [7, 12]);
      expect(c.loadingTracks, isFalse);
      library.pendingNeighbors[2] = Completer();
      c.select(1);
      expect(c.nearby, isEmpty);
      library.pendingNeighbors[2]!.complete([5]);
      await Future<void>.delayed(Duration.zero);
      expect(c.nearby.map(c.map.id), [5]);
    },
  );

  test('leaving a pending playlist cannot replace a later selection', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start();
    c.sidebar.openPanel(CosmosSidebarMode.routes);
    library.pendingRoute = Completer();
    final load = c.openPath('25');
    c.sidebar.collapseAll();
    c.select(20);
    library.pendingRoute!.complete(PlaylistOccurrencePage([_track(4)], null));
    await load;
    expect(c.stops, isEmpty);
    expect(c.selected, 20);
    expect(c.loadingPanel, isFalse);
    expect(c.pathId, isNull);
  });

  test(
    'hover metadata does not evict the selection or re-run steering',
    () async {
      final library = _Library();
      final c = _controller(library);
      await c.start();
      c.tune(CosmosTrait.piano);
      await Future<void>.delayed(Duration.zero);
      c.select(8);
      await Future<void>.delayed(Duration.zero);
      for (var id = 20; id <= 165; id++) {
        expect(await c.hoverTitle(id), 'Track $id');
      }
      expect(c.track?.id, 9);
      expect(library.steering, hasLength(2));
      expect(library.seeds, [1, 1, 9]);
      expect(c.nearby.map(c.map.id), [11, 12, 13, 14, 15]);
    },
  );

  test(
    'a lens change retains seven neighbors even when row indices shift',
    () async {
      final library = _Library();
      final c = _controller(library);
      await c.start();
      library.pending[1] = Completer();
      final change = c.changeLens(CosmosLens.instruments);
      c.select(20);
      await Future<void>.delayed(Duration.zero);
      final current = c.nearby.map(c.map.id).toList();
      final requests = library.metadata.length;
      expect(current, hasLength(7));
      final signal = _signal(lens: 1);
      final removed = List.generate(
        20,
        (i) => i,
      ).firstWhere((i) => !current.contains(i + 1));
      library.pending[1]!.complete(
        signal.copyWith(
          packedSoa20b: signal.packedSoa20b.toList()
            ..removeRange(removed * 20, (removed + 1) * 20),
          totalTracks: 219,
        ),
      );
      await change;
      expect(c.selected, 19);
      expect(c.track?.id, 21);
      expect(c.nearby.map(c.map.id), current);
      expect(library.metadata, hasLength(requests));
      c.select(12);
      await Future<void>.delayed(Duration.zero);
      expect(c.nearby, c.map.nearby(12));
    },
  );

  test(
    'late lens responses cannot overwrite a subsequent lens or selection',
    () async {
      final library = _Library();
      final c = _controller(library);
      await c.start(key: 'uuid-12', explicit: true);
      expect(c.track?.id, 12);
      library.pending[1] = Completer();
      final stale = c.changeLens(CosmosLens.instruments);
      await c.changeLens(CosmosLens.mood);
      c.select(20);
      library.pending[1]!.complete(_signal(lens: 1));
      await stale;
      // Labels now arrive after the asynchronous seed ranking.
      await Future<void>.delayed(Duration.zero);
      expect(c.lens, CosmosLens.mood);
      expect(c.selected, 20);
      expect(c.track?.id, 21);
      expect(library.metadata.every((ids) => ids.length <= 9), isTrue);
    },
  );

  testWidgets('a midweek resume refreshes the visible sky in place', (
    tester,
  ) async {
    var now = DateTime(2026, 12, 15, 21);
    final changes = StreamController<String>.broadcast(sync: true);
    addTearDown(changes.close);
    final history = withClock(
      Clock(() => now),
      () => HistoryScopeProvider(
        initialScope: const HistoryPeriodScopeWeek(isoWeekStart: '2026-12-14'),
        initialLibraryRecordId: 'library',
        historyChanges: changes.stream,
      ),
    );
    final library = _Library();
    await _page(tester, library: library, history: history, reduce: true);
    _sky(tester).onSelect(72);
    await tester.pumpAndSettle();
    final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
    final original = _sky(tester).map;
    final yaw = state.debugPose.yaw;
    changes.add('library');
    await tester.pumpAndSettle();
    expect(library.mapDates, ['2026-12-15']);
    final pending = library.pending[0] = Completer();
    now = DateTime(2026, 12, 16, 7);
    history.didChangeAppLifecycleState(AppLifecycleState.resumed);
    await tester.pump();
    expect(library.mapDates, ['2026-12-15', '2026-12-16']);
    expect(_sky(tester).map, same(original));
    pending.complete(_signal(count: 224));
    await tester.pumpAndSettle();
    expect(tester.state<CosmosSkyState>(find.byType(CosmosSky)), same(state));
    expect(_sky(tester).map.length, 224);
    expect(_sky(tester).selected, 72);
    expect(state.debugPose.yaw, closeTo(yaw, .000001));
    expect(tester.takeException(), isNull);
  });

  testWidgets('an empty sky can recover across two midnights during a load', (
    tester,
  ) async {
    var now = DateTime(2026, 12, 15);
    final history = withClock(
      Clock(() => now),
      () => HistoryScopeProvider(
        initialScope: const HistoryPeriodScopeWeek(isoWeekStart: '2026-12-14'),
      ),
    );
    final library = _Library(count: 0);
    await _page(tester, library: library, history: history, reduce: true);
    expect(find.byType(CosmosSky), findsNothing);
    final previous = library.pending[0] = Completer();
    now = DateTime(2026, 12, 16);
    history.didChangeAppLifecycleState(AppLifecycleState.resumed);
    await tester.pump();
    final latest = library.pending[0] = Completer();
    now = DateTime(2026, 12, 17);
    history.didChangeAppLifecycleState(AppLifecycleState.resumed);
    await tester.pump();
    expect(library.mapDates, ['2026-12-15', '2026-12-16', '2026-12-17']);
    latest.complete(_signal(count: 3));
    await tester.pumpAndSettle();
    expect(_sky(tester).map.length, 3);
    previous.complete(_signal(count: 0));
    await tester.pumpAndSettle();
    expect(_sky(tester).map.length, 3);
  });

  test('a late map cannot replace a newer calendar day', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start();
    final first = library.pending[0] = Completer();
    c.updateToday('2026-12-16');
    library.pending.clear();
    c.updateToday('2026-12-17');
    await Future<void>.delayed(Duration.zero);
    final latest = c.map;
    first.complete(_signal(count: 1));
    await Future<void>.delayed(Duration.zero);
    expect(c.map, same(latest));
    expect(c.today, '2026-12-17');
    expect(library.mapDates, ['2026-12-16', '2026-12-17']);
  });

  test('midnight keeps the old date until the new map is ready', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start(fileId: 12);
    await c.changeLens(CosmosLens.mood);
    final pending = library.pending[2] = Completer();
    c.updateToday('2026-12-16');
    expect(library.mapDates, ['2026-12-15', '2026-12-16']);
    expect(c.today, '2026-12-15');
    expect(c.track?.id, 12);
    c.sidebar.openPanel(CosmosSidebarMode.journeys);
    await Future<void>.delayed(Duration.zero);
    expect(library.monthDates, isNot(contains('2026-12-16')));
    pending.complete(_signal(lens: 2));
    await Future<void>.delayed(Duration.zero);
    expect(c.today, '2026-12-16');
    expect(c.lens, CosmosLens.mood);
    expect(c.sidebar.isPanelOpen, isTrue);
    expect(library.monthDates.last, '2026-12-16');
    expect(c.stops, hasLength(3));
  });

  test(
    'a failed midnight map reload is retryable in listening-only mode',
    () async {
      final library = _Library(analyzed: false)..fail = true;
      final c = _controller(
        library,
        map: CosmosMap.decode(_signal(analyzed: false)),
      );
      await c.start(fileId: 12);
      final original = c.map;
      c.updateToday('2026-12-16');
      await Future<void>.delayed(Duration.zero);
      expect(c.canRetryMap, isTrue);
      expect(c.today, '2026-12-15');
      expect(c.map, same(original));
      library.fail = false;
      await c.retryMap();
      expect(c.today, '2026-12-16');
      expect(c.track?.id, 12);
      expect(c.canRetryMap, isFalse);
    },
  );

  test('a new monthly representative refreshes a stale map once', () async {
    final library = _Library();
    final c = _controller(library, map: CosmosMap.decode(_signal(count: 1)));
    await c.start();
    c.sidebar.openPanel(CosmosSidebarMode.journeys);
    await Future<void>.delayed(Duration.zero);
    expect(c.stops.map((stop) => stop.fileId), [2, 3, 4]);
    expect(library.calls, [0]);
    expect(library.monthDates, ['2026-12-15']);
  });

  test('midnight reloads sessions and clears a vanished journey', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start();
    c.sidebar.openPanel(CosmosSidebarMode.journeys);
    c.showJourneys(sessions: true);
    await Future<void>.delayed(Duration.zero);
    expect(c.pathId, 'late');
    c.selectStop(1);
    c.updateToday('2026-12-16');
    await Future<void>.delayed(Duration.zero);
    expect(c.pathId, 'late');
    expect(c.stop, 1);
    library.failSessions = true;
    c.updateToday('2026-12-17');
    await Future<void>.delayed(Duration.zero);
    expect(c.sessions, isNull);
    expect(c.panelError, isNotNull);
    library.failSessions = false;
    library.emptySessions = true;
    await c.loadPanel();
    expect(c.pathId, 'months');
    expect(c.sessions, isEmpty);
    expect(c.panelError, isNull);
    expect(library.sessionCalls, 5);
  });

  test('the last user-selected month wins during a lens reload', () async {
    final library = _Library();
    final c = _controller(library);
    await c.start();
    c.sidebar.openPanel(CosmosSidebarMode.journeys);
    await Future<void>.delayed(Duration.zero);
    final reordered = [c.stops[1].month!, c.stops[0].month!, c.stops[2].month!];
    final pending = library.pendingMonths = Completer();
    final reload = c.changeLens(CosmosLens.instruments);
    await Future<void>.delayed(Duration.zero);
    expect(c.loadingPanel, isTrue);
    c.selectStop(1);
    pending.complete(reordered);
    await reload;
    expect(c.stops[c.stop].month!.yearMonth, '2026-02');
    expect(c.track?.id, 3);
  });

  test(
    'route steps retain duplicate tracks, skip unavailable IDs, and append in order',
    () async {
      final c = _controller(_Library());
      await c.start();
      c.sidebar.openPanel(CosmosSidebarMode.routes);
      await c.openPath('25');
      expect(c.stops.map((s) => s.fileId), [4, 3, 4]);
      c.select(20);
      expect(c.selected, 20);
      expect(c.pathId, '25');
      expect(c.stops.map((s) => s.fileId), [4, 3, 4]);
      c.move(1);
      c.move(1);
      expect(c.stop, 2);
      expect(c.selected, 3);
      expect(c.hasMore, isTrue);
      await c.openPath('25', append: true);
      expect(c.stops.map((s) => s.fileId), [4, 3, 4, 12]);
      expect(c.hasMore, isFalse);
      c.sidebar.collapseAll();
      expect(c.stops, hasLength(4));
      c.sidebar.openPanel(CosmosSidebarMode.journeys);
      await c.openPath('months');
      c.selectStop(2);
      await c.changeLens(CosmosLens.time);
      expect(c.stop, 2);
      expect(c.stops[2].month?.y, closeTo(.3, .0001));
    },
  );

  testWidgets('an empty local library displays the analysis hint', (
    tester,
  ) async {
    await _page(tester, library: _Library(count: 0));
    expect(find.byType(CosmosSky), findsNothing);
    expect(
      find.text('Play or analyze tracks to see them here.'),
      findsOneWidget,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'track map supports arrows, screen-reader adjustment, focus and lens keys',
    (tester) async {
      final library = _Library();
      await _page(
        tester,
        library: library,
        parameter: const HistoryCosmosParameter(focusTrackKey: 'uuid-5'),
      );
      expect(_sky(tester).selected, 4);
      final node = tester.getSemantics(find.bySemanticsLabel('Track map'));
      expect(
        node.getSemanticsData().hasAction(SemanticsAction.increase),
        isTrue,
      );
      expect(
        node.getSemanticsData().hasAction(SemanticsAction.decrease),
        isTrue,
      );
      node.owner!.performAction(node.id, SemanticsAction.increase);
      await tester.pumpAndSettle();
      expect(_sky(tester).selected, 5);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(_sky(tester).selected, 6);
      await tester.sendKeyEvent(LogicalKeyboardKey.digit3);
      await tester.pumpAndSettle();
      expect(_sky(tester).lens, CosmosLens.mood);
      expect(_sky(tester).selected, 6);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyI);
      await tester.pumpAndSettle();
      expect(find.text('Explore'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.text('STEER'), findsNothing);
      expect(find.text('All traits'), findsNothing);
      expect(find.byIcon(Symbols.add), findsNWidgets(CosmosTrait.values.length));
      expect(
        find.byIcon(Symbols.remove),
        findsNWidgets(CosmosTrait.values.length),
      );
      expect(
        find.byType(ToggleButton),
        findsNWidgets(CosmosTrait.values.length * 2),
      );
      expect(_traitButton('Piano, More'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyI);
      await tester.pumpAndSettle();
      expect(find.byIcon(Symbols.add), findsNothing);
      expect(_sky(tester).focusNode.hasPrimaryFocus, isTrue);
      final calls = library.metadata.length;
      await tester.drag(find.byType(CosmosSky), const Offset(75, -20));
      await tester.pumpAndSettle();
      expect(library.metadata, hasLength(calls));
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'the sky is transparent and open Fluent surfaces follow theme changes',
    (tester) async {
      final library = _Library();
      final key = GlobalKey();
      final themes = ValueNotifier(
        FluentThemeData(brightness: Brightness.dark),
      );
      addTearDown(themes.dispose);
      await _page(
        tester,
        library: library,
        themes: themes,
        child: RepaintBoundary(
          key: key,
          child: HistoryCosmosPage(library: library),
        ),
      );
      final sky = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(_sky(tester).focusNode.hasPrimaryFocus, isTrue);
      Future<void> checkAlpha() async {
        final boundary = tester.renderObject<RenderRepaintBoundary>(
          find.byKey(key),
        );
        final transparent = await tester.runAsync(() async {
          final image = await boundary.toImage(pixelRatio: .5);
          final bytes = (await image.toByteData())!;
          final stride = image.width * 4;
          image.dispose();
          // A focused map must not paint a frame over the native material.
          // Some orbit lines and stars can still touch the edge.
          var clearEdge = 0;
          for (int i = 3; i < bytes.lengthInBytes; i += stride) {
            if (bytes.getUint8(i) == 0) clearEdge++;
          }
          var clear = 0;
          for (int i = 3; i < bytes.lengthInBytes; i += 4) {
            if (bytes.getUint8(i) == 0) clear++;
          }
          return (
            surface: clear * 4 / bytes.lengthInBytes,
            edge: clearEdge * stride / bytes.lengthInBytes,
          );
        });
        // Cosmos renders a dedicated dark deep-space backdrop behind the sky.
        final backdrop = find.byWidgetPredicate(
          (w) => w is ColoredBox && w.color == kCosmosBackdropColor,
        );
        expect(backdrop, findsWidgets);
        expect(transparent!.edge, lessThan(.2));
      }

      await checkAlpha();
      await tester.tap(_button('Map lens'));
      await tester.pumpAndSettle();
      final menu = find.byType(StaticMenuFlyout);
      expect(FluentTheme.of(tester.element(menu)).brightness, Brightness.dark);
      themes.value = FluentThemeData(
        brightness: Brightness.light,
        accentColor: Colors.teal,
      );
      await tester.pumpAndSettle();
      // Root overlay menus follow the outer app theme; Cosmos sky and sidebar
      // keep the dark variant over the deep-space backdrop in Light Mode.
      expect(FluentTheme.of(tester.element(menu)).brightness, Brightness.light);
      expect(
        FluentTheme.of(
          tester.element(find.byType(FlyoutListTile).first),
        ).accentColor,
        Colors.teal,
      );
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      await checkAlpha();
      await tester.tap(_button('Nearby'));
      await tester.pumpAndSettle();
      expect(
        FluentTheme.of(tester.element(find.text('Piano'))).brightness,
        Brightness.dark,
      );
      themes.value = FluentThemeData(brightness: Brightness.dark);
      await tester.pumpAndSettle();
      expect(
        FluentTheme.of(tester.element(find.text('Piano'))).brightness,
        Brightness.dark,
      );
      expect(tester.state<CosmosSkyState>(find.byType(CosmosSky)), same(sky));
      expect(library.calls, [0]);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('short accessible map keeps its selection clear of the heading', (
    tester,
  ) async {
    await _page(
      tester,
      library: _Library(),
      // Zune also reserves room for the title, pivots and playback disc.
      size: const Size(210, 392),
      scale: 1.3,
      reduce: true,
    );
    final title = tester.getRect(find.text('Track 1'));
    final map = tester.getRect(find.byType(CosmosSky));
    expect(title.bottom, lessThanOrEqualTo(map.top));
    expect(map.height, greaterThan(100));
    final controls = _button('Map controls');
    final target = tester.getSize(controls);
    expect(target.shortestSide, greaterThanOrEqualTo(historyActionExtent));
    final circle = tester
        .widgetList<DecoratedBox>(
          find.descendant(of: controls, matching: find.byType(DecoratedBox)),
        )
        .map((box) => box.decoration)
        .whereType<BoxDecoration>()
        .singleWhere((decoration) => decoration.shape == BoxShape.circle);
    expect(circle.color?.a, 1);
    expect(tester.takeException(), isNull);
  });

  testWidgets('mobile route choices end on a whole row above the stops', (
    tester,
  ) async {
    await _page(
      tester,
      library: _ManyPathsLibrary(),
      size: const Size(390, 765),
      reduce: true,
    );
    await tester.tap(_button('Routes'));
    await tester.pumpAndSettle();
    final first = _button('Choice 1 ·');
    final row = tester.getSize(first).height;
    final choices = Scrollable.of(tester.element(first)).position;
    expect(choices.maxScrollExtent, greaterThan(0));
    expect(choices.viewportDimension % row, closeTo(0, .001));
    final stops = Scrollable.of(tester.element(_button('1, Track 4'))).position;
    expect(stops, isNot(same(choices)));
    choices.jumpTo(choices.maxScrollExtent);
    await tester.pumpAndSettle();
    await tester.tap(_button('Choice 12 ·'));
    await tester.pumpAndSettle();
    expect(_sky(tester).pathId, '12');
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'lens menu exposes dismiss and outside taps only close the flyout',
    (tester) async {
      await _page(tester, library: _Library());
      await tester.tap(_button('Map lens'));
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsOneWidget);
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      await tester.tapAt(const Offset(40, 50));
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsNothing);
      expect(find.byType(CosmosSky), findsOneWidget);
      expect(_sky(tester).lens, CosmosLens.semantic);
    },
  );

  testWidgets(
    'Rune lens flyout opens by keyboard and closes before switching',
    (tester) async {
      final library = _Library();
      await _page(tester, library: library);
      HistoryAction? focused() => tester
          .binding
          .focusManager
          .primaryFocus
          ?.context
          ?.findAncestorWidgetOfExactType<HistoryAction>();
      final trigger = tester.widget<HistoryAction>(_button('Map lens'));
      for (var i = 0; i < 20 && focused()?.label != trigger.label; i++) {
        await tester.sendKeyEvent(LogicalKeyboardKey.tab);
        await tester.pumpAndSettle();
      }
      expect(focused()?.label, trigger.label);
      expect(find.byType(StaticMenuFlyout), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(_sky(tester).lens, CosmosLens.instruments);
      expect(find.byType(StaticMenuFlyout), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Nearby edits individual directions and Routes steps through occurrences',
    (tester) async {
      final library = _Library();
      await _page(tester, library: library);
      await tester.tap(_button('Nearby'));
      await tester.pumpAndSettle();
      expect(find.text('STEER'), findsNothing);
      expect(_sky(tester).hudInset, 580);
      for (final value in [1, -1, 0]) {
        final key = _traitButton(value == 1 ? 'Piano, More' : 'Piano, Less');
        await tester.tap(key);
        await tester.pumpAndSettle();
        final button = tester.widget<ToggleButton>(key);
        expect(button.checked, value != 0);
        if (value == 1) {
          final bg = button.style?.checkedButtonStyle?.backgroundColor?.resolve(
            const <WidgetState>{},
          );
          expect(bg, isNotNull);
        }
        if (value == 0) {
          expect(library.steering, hasLength(2));
        } else {
          expect(library.steering.last.single.weight, value);
        }
        expect(find.text('Clear all'), findsNothing);
      }
      await tester.tap(_traitButton('Piano, More'));
      await tester.pumpAndSettle();
      await tester.tap(_traitButton('Ambient, Less'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<ToggleButton>(_traitButton('Piano, More')).checked,
        isTrue,
      );
      expect(
        tester.widget<ToggleButton>(_traitButton('Ambient, Less')).checked,
        isTrue,
      );
      expect(find.text('More Piano, Less Ambient'), findsNothing);
      expect(find.text('Clear all'), findsNothing);
      await tester.tap(_traitButton('Piano, More'));
      await tester.pumpAndSettle();
      await tester.tap(_traitButton('Ambient, Less'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<ToggleButton>(_traitButton('Piano, More')).checked,
        isFalse,
      );
      expect(
        tester.widget<ToggleButton>(_traitButton('Ambient, Less')).checked,
        isFalse,
      );
      expect(find.text('All traits'), findsNothing);
      await tester.tap(_button('Back to Explore'));
      await tester.pumpAndSettle();
      await tester.tap(_button('Routes'));
      await tester.pumpAndSettle();
      expect(library.calls, [0]);
      expect(find.text('Train'), findsOneWidget);
      await tester.tap(find.text('Night Drive'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stops, hasLength(3));
      await tester.tap(_button('Next stop'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      await tester.tap(_button('Load more stops'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stops, hasLength(4));
      expect(tester.takeException(), isNull);
    },
  );

  for (final width in [320.0, 390.0]) {
    testWidgets('the grip resumes a stop, a category restarts at $width', (
      tester,
    ) async {
      await _page(tester, library: _Library(), size: Size(width, 600));
      Future<void> tap(String label) async {
        await tester.tap(_button(label));
        await tester.pumpAndSettle();
      }

      await tap('Routes');
      expect(_sky(tester).pathId, '25');
      await tap('Close panel');
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await tap('Next stop');
      expect(_sky(tester).stop, 1);
      await tap('Cosmos views');
      expect(_sky(tester).stop, 1);
      await tap('Close panel');
      await tap('Routes');
      expect(_sky(tester).stop, 0);
      expect(_sky(tester).pathId, '25');
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets('Nearby traits stay inline and back leaves the panel directly', (
    tester,
  ) async {
    await _page(tester, library: _Library(), size: const Size(320, 370));
    await tester.tap(_button('Nearby'));
    await tester.pumpAndSettle();
    // Pointer open keeps focus on the non-visual panel scope instead of
    // forcing a focus ring onto the back button.
    final backNode = tester
        .widget<HistoryAction>(_button('Back to Explore'))
        .focusNode!;
    expect(backNode.hasPrimaryFocus, isFalse);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(backNode.hasPrimaryFocus, isTrue);
    await tester.ensureVisible(_traitButton('Epic, Less'));
    await tester.pumpAndSettle();
    await tester.tap(_traitButton('Epic, Less'));
    await tester.pumpAndSettle();
    expect(
      tester.widget<ToggleButton>(_traitButton('Epic, Less')).checked,
      isTrue,
    );
    final sidebar = tester
        .widget<CosmosSidebar>(find.byType(CosmosSidebar))
        .controller;
    expect(sidebar.level, 1);
    sidebar.stepBack();
    await tester.pumpAndSettle();
    expect(sidebar.level, 0);
    expect(sidebar.isPanelOpen, isFalse);
    expect(tester.takeException(), isNull);
  });

  for (final monthly in [false, true]) {
    testWidgets(
      'a background star keeps the route and gets a beacon, monthly $monthly',
      (tester) async {
        await _page(
          tester,
          library: _Library(count: 40),
          reduce: true,
          parameter: HistoryCosmosParameter(
            initialMode: monthly ? 'journeys' : 'routes',
          ),
        );
        final sky = find.byType(CosmosSky);
        final state = tester.state<CosmosSkyState>(sky);
        state.zoom(monthly ? .55 : .85);
        await tester.pumpAndSettle();
        final before = state.debugPose;
        final size = tester.getSize(sky);
        final visible = Rect.fromLTRB(
          40,
          170,
          size.width - _sky(tester).hudInset - 40,
          size.height - 120,
        );
        // For a month the selected file itself is a background star, separate
        // from the marker at the month's weighted centroid.
        final index = monthly
            ? _sky(tester).selected
            : List.generate(40, (i) => i).firstWhere((i) {
                final p = before.project(i)?.point;
                return p != null &&
                    visible.contains(p) &&
                    [2, 3].every(
                      (j) => (p - before.project(j)!.point).distance > 50,
                    );
              });
        final point = before.project(index)!.point;
        final boundary = tester.renderObject<RenderRepaintBoundary>(
          find.descendant(of: sky, matching: find.byType(RepaintBoundary)),
        );
        Future<int?> ringPixels() => tester.runAsync(() async {
          final image = await boundary.toImage();
          final bytes = (await image.toByteData())!;
          final stride = image.width * 4;
          image.dispose();
          var count = 0;
          for (var y = -10; y <= 10; y++) {
            for (var x = -10; x <= 10; x++) {
              final offset =
                  (point.dy.round() + y) * stride +
                  (point.dx.round() + x) * 4 +
                  3;
              if (x * x + y * y >= 36 && bytes.getUint8(offset) > 96) count++;
            }
          }
          return count;
        });
        final initial = await ringPixels();
        await tester.tapAt(tester.getTopLeft(sky) + point);
        await tester.pumpAndSettle();
        expect(_sky(tester).selected, index);
        expect(_sky(tester).pathId, monthly ? 'months' : '25');
        expect(_sky(tester).stop, 0);
        expect(_sky(tester).inspecting, isTrue);
        expect(state.debugPose.distance, before.distance);
        expect(await ringPixels(), greaterThan(initial! + 15));
        _sky(tester).onSelectStop(0);
        await tester.pumpAndSettle();
        expect(_sky(tester).inspecting, isFalse);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'playback grants preserve the camera and playlist revocation drops late pages',
    (tester) async {
      final changes = StreamController<RequestCapabilities>();
      addTearDown(changes.close);
      final library = _Library();
      await _page(
        tester,
        library: library,
        child: ChangeNotifierProvider(
          create: (_) => RequestCapabilitiesProvider(
            changes: changes.stream,
            initial: _Grants(),
          ),
          child: HistoryCosmosPage(
            library: library,
            parameter: const HistoryCosmosParameter(initialMode: 'routes'),
          ),
        ),
      );
      final sky = find.byType(CosmosSky);
      final state = tester.state<CosmosSkyState>(sky);
      final controller = tester
          .widget<CosmosPanel>(find.byType(CosmosPanel))
          .controller;
      await controller.changeLens(CosmosLens.time);
      controller.selectStop(2);
      await tester.pumpAndSettle();
      state.zoom(1.25);
      await tester.pumpAndSettle();
      final distance = state.debugPose.distance;
      final requests = library.seeds.length;
      changes.add(_Grants(playback: false));
      await tester.pumpAndSettle();
      expect(tester.state<CosmosSkyState>(sky), same(state));
      expect(controller.access.playback, isFalse);
      expect(_sky(tester).lens, CosmosLens.time);
      expect(_sky(tester).stop, 2);
      expect(state.debugPose.distance, distance);
      expect(library.seeds, hasLength(requests));
      final page = library.pendingRoute = Completer();
      final pending = controller.openPath('25', append: true);
      changes.add(_Grants(playlists: false));
      await tester.pumpAndSettle();
      expect(controller.stops, isEmpty);
      expect(controller.playlists, isNull);
      expect(controller.sidebar.level, 1);
      page.complete(PlaylistOccurrencePage([_track(15)], null));
      await pending;
      expect(controller.stops, isEmpty);
      library.pendingRoute = null;
      changes.add(_Grants());
      await tester.pumpAndSettle();
      expect(_sky(tester).stops.map((s) => s.fileId), [4, 3, 4]);
      expect(_sky(tester).lens, CosmosLens.time);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a failed monthly lens refresh retries in place without duplicate stops',
    (tester) async {
      final library = _Library();
      await _page(
        tester,
        library: library,
        parameter: const HistoryCosmosParameter(initialMode: 'journeys'),
      );
      _sky(tester).onMove(1);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      library.failMonths = true;
      await tester.sendKeyEvent(LogicalKeyboardKey.digit3);
      await tester.pumpAndSettle();
      expect(_sky(tester).stops, isEmpty);
      expect(find.text('Retry'), findsOneWidget);
      library.failMonths = false;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      final sky = _sky(tester);
      expect(sky.stop, 1);
      expect(sky.stops.map((s) => s.fileId), [2, 3, 4]);
      expect(sky.stops.every((s) => s.month!.y == .2), isTrue);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a failed playlist continuation still retries only the missing page',
    (tester) async {
      final library = _Library();
      await _page(
        tester,
        library: library,
        parameter: const HistoryCosmosParameter(initialMode: 'routes'),
      );
      final pending = library.pendingRoute = Completer();
      await tester.tap(_button('Load more stops'));
      await tester.pump();
      pending.completeError(StateError('temporarily unavailable'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stops.map((s) => s.fileId), [4, 3, 4]);
      library.pendingRoute = null;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stops.map((s) => s.fileId), [4, 3, 4, 12]);
      expect(_button('Load more stops'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a mobile Nearby drawer retries the original key over a covered map',
    (tester) async {
      final library = _Library()..failResolve = true;
      await _page(
        tester,
        size: const Size(320, 600),
        library: library,
        parameter: const HistoryCosmosParameter(
          initialMode: 'nearby',
          focusTrackKey: 'uuid-12',
        ),
      );
      expect(library.metadata, isEmpty);
      library.failResolve = false;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(library.resolvedKeys, ['uuid-12', 'uuid-12']);
      expect(_sky(tester).selected, 11);
      expect(find.text('Retry'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('a deep-linked route does not wait for the player track lookup', (
    tester,
  ) async {
    final library = _Library()..pendingResolve = Completer();
    await _page(
      tester,
      library: library,
      parameter: const HistoryCosmosParameter(
        initialMode: 'routes',
        focusTrackKey: 'uuid-12',
      ),
    );
    expect(find.text('Night Drive'), findsOneWidget);
    expect(_sky(tester).pathId, '25');
    library.pendingResolve!.complete({'uuid-12': 12});
    await tester.pumpAndSettle();
    expect(_sky(tester).selected, 3);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'RTL map and drawer arrows follow reading order and leave rows alone',
    (tester) async {
      await _page(
        tester,
        library: _Library(),
        rtl: true,
        parameter: const HistoryCosmosParameter(initialMode: 'routes'),
      );
      final sky = _sky(tester);
      expect(sky.stop, 0);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      final row = Focus.of(tester.element(find.text('Night Drive')));
      row.requestFocus();
      await tester.pumpAndSettle();
      expect(row.hasPrimaryFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      sky.focusNode.requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 0);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'date focus reconstructs a chronological journey; listening-only mode hides lenses',
    (tester) async {
      final library = _Library(analyzed: false);
      await _page(
        tester,
        library: library,
        reduce: true,
        parameter: const HistoryCosmosParameter(focusDate: '2026-12-01'),
      );
      expect(_sky(tester).stops.map((s) => s.fileId), [6, 4, 6]);
      expect(library.sessionCalls, 0);
      final sidebar = tester
          .widget<CosmosSidebar>(find.byType(CosmosSidebar))
          .controller;
      sidebar.collapseAll();
      sidebar.selectMode(CosmosSidebarMode.journeys);
      await tester.pumpAndSettle();
      expect(_button('By month'), findsNothing);
      expect(_button('By session'), findsNothing);
      expect(_sky(tester).pathId, 'months');
      expect(_sky(tester).hudInset, 580);
      expect(library.sessionCalls, 1);
      await tester.tap(find.textContaining('23:52'));
      await tester.pumpAndSettle();
      expect(_sky(tester).stops.map((s) => s.fileId), [2, 3, 2]);
      await tester.tap(_button('February 2026'));
      await tester.pumpAndSettle();
      expect(_sky(tester).pathId, 'months');
      expect(_sky(tester).stop, 1);
      expect(_button('Map lens'), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.digit3);
      await tester.pumpAndSettle();
      expect(library.calls, [0]);
      expect(library.previewCalls, 0);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('map load errors can retry without leaving the page', (
    tester,
  ) async {
    final library = _Library()..fail = true;
    await _page(tester, library: library);
    expect(find.byType(CosmosSky), findsNothing);
    library.fail = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.byType(CosmosSky), findsOneWidget);
  });

  testWidgets('retry resolves the original Cosmos deep link on the same map', (
    tester,
  ) async {
    final library = _Library()..failResolve = true;
    await _page(
      tester,
      library: library,
      parameter: const HistoryCosmosParameter(focusTrackKey: 'uuid-12'),
    );
    final retry = _button("Couldn't load listening history.");
    expect(retry, findsOneWidget);
    expect(
      tester.getSemantics(retry).getSemanticsData().label,
      contains('Retry'),
    );
    expect(library.metadata, isEmpty);
    library.failResolve = false;
    await tester.tap(retry);
    await tester.pumpAndSettle();
    expect(library.resolvedKeys, ['uuid-12', 'uuid-12']);
    expect(library.calls, [0]);
    expect(_sky(tester).selected, 11);
    expect(retry, findsNothing);
    expect(tester.takeException(), isNull);
  });

  test('a late deep link retry cannot undo a manual star selection', () async {
    final library = _Library()..failResolve = true;
    final c = _controller(library);
    await c.start(key: 'uuid-12', explicit: true);
    expect(c.canRetryMap, isTrue);
    expect(c.missing, isFalse);
    library.failResolve = false;
    library.pendingResolve = Completer();
    final retry = c.retryMap();
    c.select(20);
    library.pendingResolve!.complete({'uuid-12': 12});
    await retry;
    expect(c.selected, 20);
    expect(c.canRetryMap, isFalse);
  });

  test(
    'an unmapped deep link is distinct from a failed Cosmos lookup',
    () async {
      final c = _controller(_Library());
      await c.start(key: 'uuid-9999', explicit: true);
      expect(c.missing, isTrue);
      expect(c.canRetryMap, isFalse);
    },
  );

  for (final size in const [Size(120, 600), Size(580, 130)]) {
    testWidgets('compact flyout scrolls a focused lens into view at $size', (
      tester,
    ) async {
      await _page(
        tester,
        library: _Library(),
        size: size,
        reduce: true,
        scale: 2,
      );
      await tester.tap(_button('Map controls'));
      await tester.pumpAndSettle();
      final tiles = find.byType(FlyoutListTile);
      final rows = tester.widgetList<FlyoutListTile>(tiles).toList();
      final index = rows.indexWhere(
        (row) => row.semanticLabel == 'Instruments',
      );
      expect(index, greaterThan(0));
      for (var i = 0; i < rows.length; i++) {
        final size = tester.getSize(tiles.at(i));
        expect(size.shortestSide, greaterThanOrEqualTo(historyActionExtent));
      }
      for (var i = 0; i < index; i++) {
        await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
        await tester.pumpAndSettle();
      }
      expect(find.text('Instruments').hitTestable(), findsOneWidget);
      final focused = tester.getSemantics(find.bySemanticsLabel('Instruments'));
      expect(
        focused,
        isSemantics(
          label: 'Instruments',
          isButton: true,
          isFocused: true,
          isSelected: false,
          hasTapAction: true,
        ),
      );
      // A neighbouring row can scroll partly out of a 130-pixel viewport.
      // The focused action must retain a full target after clipping.
      expect(
        focused.rect.shortestSide,
        greaterThanOrEqualTo(historyActionExtent),
      );
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsNothing);
      expect(_sky(tester).lens, CosmosLens.instruments);
      expect(tester.takeException(), isNull);
    });

    testWidgets('compact flyout reaches Routes at $size', (tester) async {
      await _page(tester, library: _Library(), size: size, reduce: true);
      await tester.tap(_button('Map controls'));
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsOneWidget);
      await tester.tap(find.text('Routes'));
      await tester.pumpAndSettle();
      expect(find.byType(StaticMenuFlyout), findsNothing);
      final sidebar = tester
          .widget<CosmosSidebar>(find.byType(CosmosSidebar))
          .controller;
      expect(sidebar.mode, CosmosSidebarMode.routes);
      expect(sidebar.isPanelOpen, isTrue);
      expect(_sky(tester).focusNode.canRequestFocus, isFalse);
      await tester.tap(_button('Close panel'));
      await tester.pumpAndSettle();
      expect(sidebar.isPanelOpen, isFalse);
      expect(_sky(tester).focusNode.hasPrimaryFocus, isTrue);
      expect(tester.takeException(), isNull);
    });
  }

  for (final size in const [
    Size(120, 600),
    Size(160, 600),
    Size(320, 600),
    Size(390, 850),
    Size(540, 280),
    Size(580, 130),
    Size(740, 400),
    Size(1024, 520),
    Size(1920, 1080),
  ]) {
    testWidgets(
      'responsive Cosmos at $size with large type and reduced motion',
      (tester) async {
        final library = _Library();
        await _page(
          tester,
          library: library,
          size: size,
          scale: 2,
          reduce: true,
          locale: const Locale.fromSubtags(
            languageCode: 'zh',
            scriptCode: 'Hans',
          ),
          rtl: size.width == 740,
        );
        expect(find.byType(CosmosSky), findsOneWidget);
        expect(tester.takeException(), isNull);
        final sidebar = tester
            .widget<CosmosSidebar>(find.byType(CosmosSidebar))
            .controller;
        for (final mode in CosmosSidebarMode.values) {
          sidebar.openPanel(mode);
          await tester.pumpAndSettle();
          expect(tester.takeException(), isNull);
          if (mode == CosmosSidebarMode.routes) {
            await tester.ensureVisible(find.text('Night Drive'));
            await tester.pumpAndSettle();
            await tester.tap(find.text('Night Drive'));
            await tester.pumpAndSettle();
            expect(_sky(tester).pathId, '25');
            expect(tester.takeException(), isNull);
          }
        }
        sidebar.collapseAll();
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'preview enters at the scaled viewport edge without a scroll gesture',
    (tester) async {
      final library = _Library();
      final zoom = AppScaleProvider(write: (_) async {});
      addTearDown(zoom.dispose);
      await zoom.setPercentage(200);
      await _page(
        tester,
        library: library,
        zoom: zoom,
        size: const Size(1280, 460),
        child: SingleChildScrollView(
          child: Column(
            children: [
              const SizedBox(height: 330),
              SizedBox(
                width: 380,
                height: 270,
                child: HistoryCosmosPreview(
                  scope: _scope,
                  tracks: const [],
                  library: library,
                ),
              ),
            ],
          ),
        ),
      );
      expect(tester.getTopLeft(find.byType(HistoryCosmosPreview)).dy, 660);
      expect(library.previewCalls, 0);
      tester.view.physicalSize = const Size(1280, 800);
      await tester.pumpAndSettle();
      expect(library.previewCalls, 1);
      for (final percentage in AppScaleProvider.supportedPercentages) {
        await zoom.setPercentage(percentage);
        await tester.pumpAndSettle();
        expect(library.previewCalls, 1);
      }
    },
  );

  testWidgets(
    'an open Cosmos menu stays reachable or closes on a viewport change',
    (tester) async {
      final zoom = AppScaleProvider(write: (_) async {});
      addTearDown(zoom.dispose);
      await _page(tester, library: _Library(), zoom: zoom);
      for (final percentage in AppScaleProvider.supportedPercentages) {
        await tester.tap(_button('Map lens'));
        await tester.pumpAndSettle();
        expect(find.byType(StaticMenuFlyout), findsOneWidget);
        await zoom.setPercentage(percentage);
        await tester.pumpAndSettle();
        if (find.byType(StaticMenuFlyout).evaluate().isNotEmpty) {
          expect(find.text('Mood').hitTestable(), findsOneWidget);
          await tester.tapAt(const Offset(12, 12));
          await tester.pumpAndSettle();
        }
        expect(tester.takeException(), isNull);
        expect(find.byType(StaticMenuFlyout), findsNothing);
        expect(find.byType(CosmosSky), findsOneWidget);
      }
    },
  );

  testWidgets(
    'overview preview requests only once on approach to the viewport',
    (tester) async {
      final library = _Library();
      await _page(
        tester,
        library: library,
        child: SingleChildScrollView(
          child: Column(
            children: [
              const SizedBox(height: 1200),
              SizedBox(
                width: 380,
                height: 270,
                child: HistoryCosmosPreview(
                  scope: _scope,
                  tracks: const [],
                  library: library,
                ),
              ),
            ],
          ),
        ),
      );
      expect(library.calls, isEmpty);
      await tester.drag(
        find.byType(SingleChildScrollView),
        const Offset(0, -870),
      );
      await tester.pumpAndSettle();
      expect(library.calls, [0]);
      expect(library.previewCalls, 1);
      expect(
        find.textContaining('8,200/70,000', findRichText: true),
        findsOneWidget,
      );
      await tester.drag(
        find.byType(SingleChildScrollView),
        const Offset(0, -400),
      );
      await tester.pumpAndSettle();
      await tester.drag(
        find.byType(SingleChildScrollView),
        const Offset(0, 1200),
      );
      await tester.pumpAndSettle();
      await tester.drag(
        find.byType(SingleChildScrollView),
        const Offset(0, -900),
      );
      await tester.pumpAndSettle();
      expect(library.calls, [0]);
      expect(library.previewCalls, 1);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'monthly lens refresh error preserves target month across shifted retry indices',
    (tester) async {
      final library = _ShiftedMonthsLibrary();
      await _page(
        tester,
        library: library,
        parameter: const HistoryCosmosParameter(initialMode: 'journeys'),
      );
      // Select 2026-02 (index 1).
      _sky(tester).onMove(1);
      await tester.pumpAndSettle();
      expect(_sky(tester).stop, 1);
      expect(_sky(tester).stops[1].month?.yearMonth, '2026-02');
      // Fail lens switch to lens 2, then retry with shifted month order where 2026-02 is index 0.
      library.failMonths = true;
      await tester.sendKeyEvent(LogicalKeyboardKey.digit3);
      await tester.pumpAndSettle();
      library.failMonths = false;
      library.shifted = true;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      final sky = _sky(tester);
      expect(sky.stop, 0);
      expect(sky.stops[sky.stop].month?.yearMonth, '2026-02');
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'same-day partial monthly lens reload failure clears stale stops and retries cleanly',
    () async {
      final library = _ShiftedMonthsLibrary();
      final initialMap = await CosmosMap.fromSignal(
        await library.map(_scope, '2026-12-14', CosmosLens.semantic.index),
      );
      final sidebar = CosmosSidebarController(
        initialMode: CosmosSidebarMode.journeys,
      );
      final controller = CosmosController(
        library: library,
        scope: _scope,
        today: '2026-12-14',
        map: initialMap,
        access: (
          metadata: true,
          resolve: true,
          steering: true,
          playlists: true,
          months: true,
          history: true,
          playback: true,
        ),
        sidebar: sidebar,
      );
      addTearDown(controller.dispose);
      addTearDown(sidebar.dispose);

      await controller.openPath('months', preview: true);
      expect(controller.stops, hasLength(3));
      expect(controller.monthStops, hasLength(3));
      controller.selectStop(1);
      expect(controller.stop, 1);
      expect(controller.stops[1].month?.yearMonth, '2026-02');

      // Same-day lens reload: library.map succeeds, library.months fails.
      library.failMonths = true;
      await controller.changeLens(CosmosLens.mood);
      expect(controller.lens, CosmosLens.mood);
      expect(controller.today, '2026-12-14');
      expect(controller.stops, isEmpty);
      expect(controller.monthStops, isEmpty);
      expect(controller.stop, 0);
      expect(controller.panelError, isNotNull);
      expect(controller.loadingPanel, isFalse);

      // Retry preserves the target month on the new lens.
      library.failMonths = false;
      await controller.openPath('months', preserveStep: true);
      expect(controller.panelError, isNull);
      expect(controller.stops, hasLength(3));
      expect(controller.monthStops, hasLength(3));
      expect(controller.stops[controller.stop].month?.yearMonth, '2026-02');
      expect(controller.stops.every((s) => s.month!.y == .2), isTrue);
    },
  );

  testWidgets(
    'loaded overview preview omits brightest track label when brightest key is absent',
    (tester) async {
      final library = _Library();
      await _page(
        tester,
        library: library,
        child: SizedBox(
          width: 380,
          height: 270,
          child: HistoryCosmosPreview(
            scope: _scope,
            todayLocalDate: '2026-12-14',
            tracks: const [
              HistoryTrackChartEntry(
                trackKey: 'deleted-track',
                title: 'Deleted Top Track',
                artist: 'Ghost Artist',
                album: 'Ghost Album',
                plays: 99,
                listenedMs: 600000,
                rank: 1,
                rankDelta: 0,
                isNewEver: false,
              ),
            ],
            library: library,
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(library.previewCalls, 1);
      expect(find.textContaining('Deleted Top Track'), findsNothing);
    },
  );

  testWidgets(
    'overview preview forwards todayLocalDate and reloads when it changes',
    (tester) async {
      final library = _Library();
      var today = '2026-12-14';
      late StateSetter rebuild;
      await _page(
        tester,
        library: library,
        child: StatefulBuilder(
          builder: (context, setState) {
            rebuild = setState;
            return SizedBox(
              width: 380,
              height: 270,
              child: HistoryCosmosPreview(
                scope: _scope,
                todayLocalDate: today,
                tracks: const [],
                library: library,
              ),
            );
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(library.mapDates, ['2026-12-14']);
      rebuild(() => today = '2026-12-15');
      await tester.pumpAndSettle();
      expect(library.mapDates, ['2026-12-14', '2026-12-15']);
    },
  );

  test('CosmosCameraPose.lerp interpolates all camera fields smoothly', () {
    const a = CosmosCameraPose(
      yaw: 0.2,
      pitch: 0.4,
      distance: 2.35,
      focus: (x: 0.0, y: 0.0, z: 0.0),
      shift: 0.0,
    );
    const b = CosmosCameraPose(
      yaw: 0.6,
      pitch: 0.8,
      distance: 1.35,
      focus: (x: 0.4, y: -0.2, z: 0.6),
      shift: 84.0,
    );
    expect(CosmosCameraPose.lerp(a, b, 0.0), a);
    expect(CosmosCameraPose.lerp(a, b, 1.0), b);
    final mid = CosmosCameraPose.lerp(a, b, 0.5);
    expect(mid.yaw, closeTo(0.4, 1e-9));
    expect(mid.pitch, closeTo(0.6, 1e-9));
    expect(mid.distance, closeTo(1.85, 1e-9));
    expect(mid.focus.x, closeTo(0.2, 1e-9));
    expect(mid.focus.y, closeTo(-0.1, 1e-9));
    expect(mid.focus.z, closeTo(0.3, 1e-9));
    expect(mid.shift, closeTo(42.0, 1e-9));
  });

  testWidgets(
    'CosmosCamera.computeInitialPose matches CosmosPreviewData and CosmosSky initial pose',
    (tester) async {
      final response = _signal(count: 24);
      final map = await CosmosMap.fromSignal(response);
      final preview = CosmosPreviewData.decode(response);
      const size = Size(1280, 720);
      const hudInset = 84.0;
      const topInset = 48.0;
      const bottomInset = 72.0;

      final mapBrightest = map.brightest;
      final mapNearby = map.nearby(mapBrightest);
      final mapHighlights = [
        map.position(mapBrightest),
        if (mapNearby.isNotEmpty) map.position(mapNearby.first),
      ];
      final fromPreview = CosmosCamera.computeInitialPose(
        preview.initialHighlights,
        size,
        hudInset: hudInset,
        topInset: topInset,
        bottomInset: bottomInset,
      );
      final fromMap = CosmosCamera.computeInitialPose(
        mapHighlights,
        size,
        hudInset: hudInset,
        topInset: topInset,
        bottomInset: bottomInset,
      );
      expect(fromPreview, fromMap);

      final focusNode = FocusNode();
      final poseNotifier = ValueNotifier<CosmosCameraPose?>(null);
      addTearDown(focusNode.dispose);
      addTearDown(poseNotifier.dispose);

      await _page(
        tester,
        library: _Library(),
        child: SizedBox(
          width: size.width,
          height: size.height,
          child: CosmosSky(
            map: map,
            lens: CosmosLens.semantic,
            selected: mapBrightest,
            nearby: mapNearby,
            stops: const [],
            stop: 0,
            hudInset: hudInset,
            railWidth: hudInset,
            topInset: topInset,
            bottomInset: bottomInset,
            poseNotifier: poseNotifier,
            label: 'Map',
            title: 'Track',
            hoverTitle: (_) async => null,
            onSelect: (_) {},
            onSelectStop: (_) {},
            onMove: (_) {},
            onActivate: null,
            focusNode: focusNode,
          ),
        ),
      );
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final skyPose = state.debugPose;
      expect(skyPose.yaw, closeTo(fromPreview.yaw, 1e-9));
      expect(skyPose.pitch, closeTo(fromPreview.pitch, 1e-9));
      expect(skyPose.distance, closeTo(fromPreview.distance, 1e-9));
      expect(skyPose.focus.x, closeTo(fromPreview.focus.x, 1e-9));
      expect(skyPose.focus.y, closeTo(fromPreview.focus.y, 1e-9));
      expect(skyPose.focus.z, closeTo(fromPreview.focus.z, 1e-9));
      expect(skyPose.shift, closeTo(fromPreview.shift, 1e-9));
      final notified = poseNotifier.value!;
      expect(notified.yaw, closeTo(fromPreview.yaw, 1e-9));
      expect(notified.pitch, closeTo(fromPreview.pitch, 1e-9));
      expect(notified.distance, closeTo(fromPreview.distance, 1e-9));
      expect(notified.focus.x, closeTo(fromPreview.focus.x, 1e-9));
      expect(notified.focus.y, closeTo(fromPreview.focus.y, 1e-9));
      expect(notified.focus.z, closeTo(fromPreview.focus.z, 1e-9));
      expect(notified.shift, closeTo(fromPreview.shift, 1e-9));
    },
  );

  testWidgets(
    'Hero shuttle extracts real surfaces and matches live projected star #0 on push and pop',
    (tester) async {
      const size = Size(1280, 800);
      final library = _Library();
      final response = await library.map(
        _scope,
        '2026-04-12',
        0,
      );
      final preview = CosmosPreviewData.decode(response);
      final map = await CosmosMap.fromSignal(response);
      final targetPose = CosmosCamera.computeInitialPose(
        preview.initialHighlights,
        size,
      );

      final focusNode = FocusNode();
      final poseNotifier = ValueNotifier<CosmosCameraPose?>(null);
      addTearDown(focusNode.dispose);
      addTearDown(poseNotifier.dispose);

      // Push: verify star #0 projected (x, y) through CosmosCamera(targetPose)
      // matches live CosmosSky projection (< 0.01px) and pose matches (< 1e-6).
      await _page(
        tester,
        library: library,
        child: SizedBox(
          width: size.width,
          height: size.height,
          child: CosmosSky(
            map: map,
            lens: CosmosLens.semantic,
            selected: map.brightest,
            nearby: map.nearby(map.brightest),
            stops: const [],
            stop: 0,
            poseNotifier: poseNotifier,
            label: 'Map',
            title: 'Track',
            hoverTitle: (_) async => null,
            onSelect: (_) {},
            onSelectStop: (_) {},
            onMove: (_) {},
            onActivate: null,
            focusNode: focusNode,
          ),
        ),
      );
      final state = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final skyPose = state.debugPose;
      expect(skyPose.yaw, closeTo(targetPose.yaw, 1e-6));
      expect(skyPose.pitch, closeTo(targetPose.pitch, 1e-6));
      expect(skyPose.distance, closeTo(targetPose.distance, 1e-6));
      expect(skyPose.focus.x, closeTo(targetPose.focus.x, 1e-6));
      expect(skyPose.focus.y, closeTo(targetPose.focus.y, 1e-6));
      expect(skyPose.focus.z, closeTo(targetPose.focus.z, 1e-6));

      final shuttleCamera = CosmosCamera()..applyPose(targetPose);
      final shuttleProj = shuttleCamera.project(
        CosmosViewport(size, shift: targetPose.shift),
      );
      final star0 = map.position(0);
      final expectedPt = shuttleProj(star0)!.point;
      final actualPt = skyPose.project(0)!.point;
      expect(actualPt.dx, closeTo(expectedPt.dx, 0.01));
      expect(actualPt.dy, closeTo(expectedPt.dy, 0.01));

      // Pop: after dragging CosmosSky to a custom camera pose, poseNotifier
      // carries the exact mutated pose so reverse Hero starts at 0.00px diff.
      await tester.drag(find.byType(CosmosSky), const Offset(90, -45));
      await tester.pumpAndSettle();
      final draggedPose = state.debugPose;
      final popPose = poseNotifier.value!;
      expect(popPose.yaw, closeTo(draggedPose.yaw, 1e-6));
      expect(popPose.pitch, closeTo(draggedPose.pitch, 1e-6));
      expect(popPose.distance, closeTo(draggedPose.distance, 1e-6));
      expect(popPose.focus.x, closeTo(draggedPose.focus.x, 1e-6));
      expect(popPose.focus.y, closeTo(draggedPose.focus.y, 1e-6));
      expect(popPose.focus.z, closeTo(draggedPose.focus.z, 1e-6));
      expect(popPose.shift, closeTo(draggedPose.shift, 1e-6));
      expect((popPose.yaw - targetPose.yaw).abs(), greaterThan(0.1));

      // Verify cosmosHeroFlightShuttle extracts real CosmosHeroSurface (not fallback)
      // and maps t=0.0 -> tile pose, t=1.0 -> stage pose in BOTH push and pop!
      final controller = AnimationController(
        vsync: tester,
        duration: const Duration(milliseconds: 300),
      );
      addTearDown(controller.dispose);
      final tileKey = GlobalKey();
      final stageKey = GlobalKey();
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: Stack(
            children: [
              Hero(
                key: tileKey,
                tag: kCosmosHeroTag,
                child: CosmosHeroSurface(
                  data: preview,
                  ink: Colors.white,
                  accent: Colors.blue,
                  pose: kCosmosPreviewPose,
                ),
              ),
              Hero(
                key: stageKey,
                tag: kCosmosHeroTag,
                child: CosmosHeroSurface(
                  data: preview,
                  ink: Colors.white,
                  accent: Colors.blue,
                  pose: popPose,
                ),
              ),
            ],
          ),
        ),
      );

      void expectPoseClose(CosmosCameraPose actual, CosmosCameraPose expected) {
        expect(actual.yaw, closeTo(expected.yaw, 1e-6));
        expect(actual.pitch, closeTo(expected.pitch, 1e-6));
        expect(actual.distance, closeTo(expected.distance, 1e-6));
        expect(actual.focus.x, closeTo(expected.focus.x, 1e-6));
        expect(actual.focus.y, closeTo(expected.focus.y, 1e-6));
        expect(actual.focus.z, closeTo(expected.focus.z, 1e-6));
        expect(actual.shift, closeTo(expected.shift, 1e-6));
      }

      // Push: fromHero = tile, toHero = stage (0.0 -> 1.0).
      final pushShuttle = cosmosHeroFlightShuttle(
        tileKey.currentContext!,
        controller,
        HeroFlightDirection.push,
        tileKey.currentContext!,
        stageKey.currentContext!,
      );
      expect(pushShuttle, isA<AnimatedBuilder>());
      controller.value = 0.0;
      final pushAt0 = (pushShuttle as AnimatedBuilder).builder(
        tileKey.currentContext!,
        null,
      );
      expect(pushAt0, isA<ClipRect>());
      expect(debugCosmosShuttleOpacity(pushAt0), 1.0);
      expectPoseClose(debugCosmosShuttlePose(pushAt0)!, kCosmosPreviewPose);
      controller.value = 1.0;
      final pushAt1 = pushShuttle.builder(stageKey.currentContext!, null);
      expect(pushAt1, isA<ClipRect>());
      expect(debugCosmosShuttleOpacity(pushAt1), 1.0);
      expectPoseClose(debugCosmosShuttlePose(pushAt1)!, popPose);

      // Pop: Flutter swaps heroes (fromHero = stage, toHero = tile, 1.0 -> 0.0).
      // t = 1.0 MUST be the live Cosmos stage pose (NOT backwards tile pose!).
      final popShuttle = cosmosHeroFlightShuttle(
        stageKey.currentContext!,
        controller,
        HeroFlightDirection.pop,
        stageKey.currentContext!,
        tileKey.currentContext!,
      );
      expect(popShuttle, isA<AnimatedBuilder>());
      controller.value = 1.0;
      final popAt1 = (popShuttle as AnimatedBuilder).builder(
        stageKey.currentContext!,
        null,
      );
      expect(popAt1, isA<ClipRect>());
      expect(debugCosmosShuttleOpacity(popAt1), 1.0);
      expectPoseClose(debugCosmosShuttlePose(popAt1)!, popPose);
      controller.value = 0.0;
      final popAt0 = popShuttle.builder(tileKey.currentContext!, null);
      expect(popAt0, isA<ClipRect>());
      expect(debugCosmosShuttleOpacity(popAt0), 1.0);
      expectPoseClose(debugCosmosShuttlePose(popAt0)!, kCosmosPreviewPose);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'MEASURE Cosmos Hero push and pop lifecycle frame-by-frame discontinuities',
    (tester) async {
      Future<void> runScenario(
        String label, {
        required Size viewportSize,
        required bool dragBeforePop,
        required bool immediatePopAfterDrag,
      }) async {
        final library = _DiscontinuityLibrary();
        final history = HistoryScopeProvider(initialScope: _scope);
        final today = history.todayLocalDate;
        final response = await library.map(_scope, today, 0);
        final fullMap = await CosmosMap.fromSignal(response);
        history.cacheCosmosPreview(_scope, today, response);
        history.cacheCosmosMap(_scope, today, fullMap);

        final brightest = fullMap.brightest;
        final near = fullMap.nearby(brightest);
        final starIndices = [
          brightest,
          if (near.isNotEmpty) near.first else 1,
          if (near.length > 1) near[1] else 2,
        ];
        final starPositions = [
          for (final idx in starIndices) fullMap.position(idx),
        ];

        final navKey = GlobalKey<NavigatorState>();
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = viewportSize;
        final screen = ScreenSizeProvider.withWriter(
          null,
          (_) async {},
          persistenceEnabled: false,
        );
        final responsive = ResponsiveProvider(screen, () async => null);
        final heroController = HeroController();

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider.value(value: screen),
              ChangeNotifierProvider.value(value: responsive),
              ChangeNotifierProvider.value(value: history),
            ],
            child: FluentApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Navigator(
                key: navKey,
                observers: [heroController, FlyoutRouteObserver()],
                onGenerateRoute: (settings) {
                  if (settings.name == historyCosmosRoute) {
                    return RuneContentPageRoute<void>(
                      settings: settings,
                      builder: (_) => HistoryCosmosPage(library: library),
                      transitionDuration: const Duration(milliseconds: 680),
                      reverseTransitionDuration: const Duration(
                        milliseconds: 520,
                      ),
                    );
                  }
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => Align(
                      alignment: Alignment.topLeft,
                      child: Padding(
                        padding: const EdgeInsets.only(left: 40, top: 60),
                        child: SizedBox(
                          width: 380,
                          height: 270,
                          child: HistoryCosmosPreview(
                            scope: _scope,
                            todayLocalDate: today,
                            tracks: const [],
                            library: library,
                          ),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        Map<String, Object> snapshot(
          String tag,
          double t,
          Rect rect,
          CosmosCameraPose pose, {
          double staticShift = 0,
        }) {
          final view = CosmosViewport(rect.size, shift: pose.shift);
          final cam = CosmosCamera()..applyPose(pose);
          final proj = cam.project(view);
          final stars = <Offset>[];
          for (final p in starPositions) {
            final projected = proj(p);
            if (projected == null) {
              stars.add(const Offset(double.nan, double.nan));
            } else {
              final pt = projected.point;
              stars.add(
                Offset(
                  rect.left + pt.dx - staticShift * 0.28,
                  rect.top + pt.dy,
                ),
              );
            }
          }
          return {
            'tag': tag,
            't': t,
            'rect': rect,
            'pose': pose,
            'focal': view.focal,
            'cx': view.centerX,
            'cy': view.centerY,
            'stars': stars,
          };
        }

        void logSample(Map<String, Object> s) {
          final r = s['rect'] as Rect;
          final p = s['pose'] as CosmosCameraPose;
          final stars = s['stars'] as List<Offset>;
          final st = stars
              .map(
                (o) =>
                    '(${o.dx.toStringAsFixed(2)},${o.dy.toStringAsFixed(2)})',
              )
              .join(' ');
          // ignore: avoid_print
          print(
            '[$label] ${(s['tag'] as String).padRight(20)} '
            't=${(s['t'] as double).toStringAsFixed(3)} '
            'rect=(${r.left.toStringAsFixed(1)},${r.top.toStringAsFixed(1)},${r.width.toStringAsFixed(1)},${r.height.toStringAsFixed(1)}) '
            'yaw=${p.yaw.toStringAsFixed(5)} pitch=${p.pitch.toStringAsFixed(5)} '
            'dist=${p.distance.toStringAsFixed(5)} '
            'focus=(${p.focus.x.toStringAsFixed(5)},${p.focus.y.toStringAsFixed(5)},${p.focus.z.toStringAsFixed(5)}) '
            'shift=${p.shift.toStringAsFixed(2)} '
            'focal=${(s['focal'] as double).toStringAsFixed(2)} '
            'c=(${(s['cx'] as double).toStringAsFixed(2)},${(s['cy'] as double).toStringAsFixed(2)}) '
            'stars=[$st]',
          );
        }

        (double poseDelta, double starDelta, double rectDelta) deltaOf(
          Map<String, Object> a,
          Map<String, Object> b,
        ) {
          final pa = a['pose'] as CosmosCameraPose;
          final pb = b['pose'] as CosmosCameraPose;
          final ra = a['rect'] as Rect;
          final rb = b['rect'] as Rect;
          final sa = a['stars'] as List<Offset>;
          final sb = b['stars'] as List<Offset>;
          final poseD = [
            (pa.yaw - pb.yaw).abs(),
            (pa.pitch - pb.pitch).abs(),
            (pa.distance - pb.distance).abs(),
            (pa.focus.x - pb.focus.x).abs(),
            (pa.focus.y - pb.focus.y).abs(),
            (pa.focus.z - pb.focus.z).abs(),
            (pa.shift - pb.shift).abs(),
          ].reduce(math.max);
          var starD = 0.0;
          for (var i = 0; i < sa.length; i++) {
            starD = math.max(starD, (sa[i] - sb[i]).distance);
          }
          final rectD = [
            (ra.left - rb.left).abs(),
            (ra.top - rb.top).abs(),
            (ra.width - rb.width).abs(),
            (ra.height - rb.height).abs(),
          ].reduce(math.max);
          return (poseD, starD, rectD);
        }

        Map<String, Object>? findShuttleSample(String tag, double t) {
          final clipFinder = find.byWidgetPredicate(
            (w) =>
                w is ClipRRect &&
                w.child is ColoredBox &&
                (w.child! as ColoredBox).color == kCosmosBackdropColor &&
                debugCosmosShuttlePose(w) != null,
          );
          if (clipFinder.evaluate().isEmpty) return null;
          final clipWidget = tester.widget(clipFinder.first);
          final pose = debugCosmosShuttlePose(clipWidget)!;
          final rect = tester.getRect(clipFinder.first);
          return snapshot(tag, t, rect, pose);
        }

        void logSeam(String name, Map<String, Object> a, Map<String, Object> b) {
          final (pd, sd, rd) = deltaOf(a, b);
          // ignore: avoid_print
          print(
            '[$label] SEAM $name: poseDelta=${pd.toStringAsExponential(3)} '
            'starDelta=${sd.toStringAsFixed(3)}px rectDelta=${rd.toStringAsFixed(3)}px',
          );
        }

        // Tile before
        final tileHeroFinder = find.byWidgetPredicate(
          (w) => w is Hero && w.tag == kCosmosHeroTag,
        );
        final tileRectBefore = tester.getRect(tileHeroFinder.first);
        final tileBefore = snapshot(
          'tile_before',
          0.0,
          tileRectBefore,
          kCosmosPreviewPose,
        );
        logSample(tileBefore);

        // Hold async nearby so we can separate Seam 2a (landing) from Seam 2b (nearby settled).
        final nearbyCompleter = Completer<List<int>>();
        library.pendingNeighbors[fullMap.id(fullMap.brightest)] =
            nearbyCompleter;

        // Push
        unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
        await tester.pump();
        final pushSamples = <Map<String, Object>>[];
        for (var ms = 0; ms <= 680; ms += 34) {
          if (ms > 0) await tester.pump(const Duration(milliseconds: 34));
          final sample = findShuttleSample('push_shuttle', ms / 680.0);
          if (sample != null) {
            pushSamples.add(sample);
            logSample(sample);
          }
        }
        await tester.pumpAndSettle();

        // Sky live initial (before async nearby resolves)
        final skyFinder = find.byType(CosmosSky);
        final skyState = tester.state<CosmosSkyState>(skyFinder);
        final skyRectInit = tester.getRect(skyFinder);
        final dpInit = skyState.debugPose;
        final skyInit = snapshot(
          'sky_live_initial',
          1.0,
          skyRectInit,
          CosmosCameraPose(
            yaw: dpInit.yaw,
            pitch: dpInit.pitch,
            distance: dpInit.distance,
            focus: dpInit.focus,
            shift: dpInit.shift,
          ),
        );
        logSample(skyInit);

        // Resolve async nearby with a DIFFERENT neighbor set!
        nearbyCompleter.complete([180, 181, 182, 183, 184]);
        await tester.pumpAndSettle();
        final skyRectSettled = tester.getRect(skyFinder);
        final dpSettled = skyState.debugPose;
        final skySettled = snapshot(
          'sky_live_settled',
          1.0,
          skyRectSettled,
          CosmosCameraPose(
            yaw: dpSettled.yaw,
            pitch: dpSettled.pitch,
            distance: dpSettled.distance,
            focus: dpSettled.focus,
            shift: dpSettled.shift,
          ),
        );
        logSample(skySettled);

        if (dragBeforePop) {
          final center = tester.getCenter(skyFinder);
          final g = await tester.createGesture(kind: PointerDeviceKind.mouse);
          await g.down(center);
          await g.moveBy(const Offset(110, -55));
          await g.up();
          await tester.sendEventToBinding(
            PointerScrollEvent(
              position: center,
              scrollDelta: const Offset(0, -180),
            ),
          );
          if (immediatePopAfterDrag) {
            await tester.pump(const Duration(milliseconds: 16));
          } else {
            await tester.pumpAndSettle();
          }
        }

        final dpBeforePop = skyState.debugPose;
        final skyBeforePop = snapshot(
          'sky_live_before_pop',
          1.0,
          tester.getRect(skyFinder),
          CosmosCameraPose(
            yaw: dpBeforePop.yaw,
            pitch: dpBeforePop.pitch,
            distance: dpBeforePop.distance,
            focus: dpBeforePop.focus,
            shift: dpBeforePop.shift,
          ),
        );
        logSample(skyBeforePop);

        // Pop
        navKey.currentState!.pop();
        await tester.pump();
        final popSamples = <Map<String, Object>>[];
        for (var ms = 0; ms <= 520; ms += 26) {
          if (ms > 0) await tester.pump(const Duration(milliseconds: 26));
          final sample = findShuttleSample('pop_shuttle', 1.0 - ms / 520.0);
          if (sample != null) {
            popSamples.add(sample);
            logSample(sample);
          }
        }
        await tester.pumpAndSettle();

        final tileAfter = snapshot(
          'tile_after',
          0.0,
          tester.getRect(tileHeroFinder.first),
          kCosmosPreviewPose,
        );
        logSample(tileAfter);

        if (pushSamples.isNotEmpty) {
          logSeam('1 (tile->push[0])', tileBefore, pushSamples.first);
          logSeam('2a (push[end]->skyInit)', pushSamples.last, skyInit);
          final (pd2a, sd2a, rd2a) = deltaOf(pushSamples.last, skyInit);
          expect(pd2a, lessThan(1e-4), reason: '[$label] Seam 2a pose jump');
          expect(sd2a, lessThan(0.5), reason: '[$label] Seam 2a star jump');
          expect(rd2a, lessThan(0.5), reason: '[$label] Seam 2a rect jump');
        }
        logSeam('2b (skyInit->skySettled)', skyInit, skySettled);
        final (pd2b, sd2b, rd2b) = deltaOf(skyInit, skySettled);
        expect(pd2b, lessThan(1e-4), reason: '[$label] Seam 2b pose jump');
        expect(sd2b, lessThan(0.5), reason: '[$label] Seam 2b star jump');
        expect(rd2b, lessThan(0.5), reason: '[$label] Seam 2b rect jump');
        if (popSamples.isNotEmpty) {
          logSeam('3 (skyBeforePop->pop[0])', skyBeforePop, popSamples.first);
          logSeam('4 (pop[end]->tileAfter)', popSamples.last, tileAfter);
          if ((popSamples.first['t'] as double) >= 0.999) {
            final (pd3, sd3, rd3) = deltaOf(skyBeforePop, popSamples.first);
            expect(pd3, lessThan(1e-4), reason: '[$label] Seam 3 pose jump');
            expect(sd3, lessThan(0.5), reason: '[$label] Seam 3 star jump');
            expect(rd3, lessThan(0.5), reason: '[$label] Seam 3 rect jump');
          }
          final (_, sd4, rd4) = deltaOf(popSamples.last, tileAfter);
          expect(sd4, lessThan(0.5), reason: '[$label] Seam 4 star jump');
          expect(rd4, lessThan(0.5), reason: '[$label] Seam 4 rect jump');
        }

        // Teardown
        await tester.pumpWidget(const SizedBox.shrink());
        heroController.dispose();
        history.dispose();
        responsive.dispose();
        screen.dispose();
      }

      await runScenario(
        'DESKTOP_UNTOUCHED',
        viewportSize: const Size(1280, 800),
        dragBeforePop: false,
        immediatePopAfterDrag: false,
      );
      await runScenario(
        'DESKTOP_DRAGGED_SETTLED',
        viewportSize: const Size(1280, 800),
        dragBeforePop: true,
        immediatePopAfterDrag: false,
      );
      await runScenario(
        'DESKTOP_DRAGGED_IMMEDIATE',
        viewportSize: const Size(1280, 800),
        dragBeforePop: true,
        immediatePopAfterDrag: true,
      );
      await runScenario(
        'SHORT_TITLE_SPACE',
        viewportSize: const Size(600, 180),
        dragBeforePop: false,
        immediatePopAfterDrag: false,
      );
      await runScenario(
        'SHORT_TITLE_SPACE_ACTIVE',
        viewportSize: const Size(800, 260),
        dragBeforePop: false,
        immediatePopAfterDrag: false,
      );
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'CosmosSidebar entrance slides monotonically inward without twitching',
    (tester) async {
      Future<void> verifyMonotonicEntrance(
        String label, {
        required bool cachedMap,
        int mapDelayMs = 0,
        HistoryCosmosParameter? parameter,
      }) async {
        final library = _DelayedMapLibrary(delayMs: mapDelayMs);
        final history = HistoryScopeProvider(initialScope: _scope);
        final today = history.todayLocalDate;
        final response = await _Library().map(_scope, today, 0);
        final fullMap = await CosmosMap.fromSignal(response);
        if (cachedMap) {
          history.cacheCosmosPreview(_scope, today, response);
          history.cacheCosmosMap(_scope, today, fullMap);
        }

        final navKey = GlobalKey<NavigatorState>();
        const viewportSize = Size(1280, 800);
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = viewportSize;
        final screen = ScreenSizeProvider.withWriter(
          null,
          (_) async {},
          persistenceEnabled: false,
        );
        final responsive = ResponsiveProvider(screen, () async => null);
        final heroController = HeroController();

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider.value(value: screen),
              ChangeNotifierProvider.value(value: responsive),
              ChangeNotifierProvider.value(value: history),
            ],
            child: FluentApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Navigator(
                key: navKey,
                observers: [heroController, FlyoutRouteObserver()],
                onGenerateRoute: (settings) {
                  if (settings.name == historyCosmosRoute) {
                    return RuneContentPageRoute<void>(
                      settings: settings,
                      builder: (_) => HistoryCosmosPage(
                        library: library,
                        parameter: parameter,
                      ),
                      transitionDuration: HistoryMetro.cosmosPushDuration,
                      reverseTransitionDuration: HistoryMetro.cosmosPopDuration,
                    );
                  }
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => Align(
                      alignment: Alignment.topLeft,
                      child: Padding(
                        padding: const EdgeInsets.only(left: 40, top: 60),
                        child: SizedBox(
                          width: 380,
                          height: 270,
                          child: HistoryCosmosPreview(
                            scope: _scope,
                            todayLocalDate: today,
                            tracks: const [],
                            library: library,
                          ),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
        await tester.pump();

        final leftSamples = <({int ms, double left})>[];
        for (var ms = 0; ms <= 800; ms += 16) {
          if (ms > 0) await tester.pump(const Duration(milliseconds: 16));
          final sidebarFinder = find.byType(CosmosSidebar);
          if (sidebarFinder.evaluate().isEmpty) continue;
          final rect = tester.getRect(sidebarFinder.first);
          leftSamples.add((ms: ms, left: rect.left));
        }

        await tester.pumpAndSettle();
        final finalLeft = tester.getRect(find.byType(CosmosSidebar).first).left;

        expect(
          leftSamples,
          isNotEmpty,
          reason: '[$label] Expected CosmosSidebar to appear during entrance',
        );
        var maxReversal = 0.0;
        var prev = leftSamples.first;
        for (var i = 1; i < leftSamples.length; i++) {
          final curr = leftSamples[i];
          final delta = curr.left - prev.left;
          if (delta > maxReversal) maxReversal = delta;
          expect(
            curr.left,
            lessThanOrEqualTo(prev.left + 0.01),
            reason:
                '[$label] Sidebar twitched right between '
                '${prev.ms}ms (${prev.left.toStringAsFixed(2)}) and '
                '${curr.ms}ms (${curr.left.toStringAsFixed(2)}), '
                'dx=+${delta.toStringAsFixed(2)}',
          );
          prev = curr;
        }
        expect(
          leftSamples.last.left,
          closeTo(finalLeft, 0.5),
          reason: '[$label] Sidebar did not settle at final resting left',
        );
        // ignore: avoid_print
        print(
          '[$label] sidebar entrance samples=${leftSamples.length} '
          'start=${leftSamples.first.left.toStringAsFixed(1)}@${leftSamples.first.ms}ms '
          'end=${leftSamples.last.left.toStringAsFixed(1)}@${leftSamples.last.ms}ms '
          'final=${finalLeft.toStringAsFixed(1)} '
          'maxRightwardDelta=${maxReversal.toStringAsFixed(4)}px',
        );

        await tester.pumpWidget(const SizedBox.shrink());
        heroController.dispose();
        history.dispose();
        responsive.dispose();
        screen.dispose();
      }

      await verifyMonotonicEntrance('CACHED_MAP', cachedMap: true);
      await verifyMonotonicEntrance(
        'DELAYED_MAP_150MS',
        cachedMap: false,
        mapDelayMs: 150,
      );
      await verifyMonotonicEntrance(
        'CACHED_MAP_INITIAL_NEARBY',
        cachedMap: true,
        parameter: const HistoryCosmosParameter(initialMode: 'nearby'),
      );
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'highlighted Cosmos enter and exit crossfade smoothly to the target track',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      // Pick a track whose x position differs substantially from brightest.
      final brightestPos = fullMap.position(fullMap.brightest);
      var targetFileId = fullMap.id(fullMap.brightest);
      var maxDx = 0.0;
      for (var i = 0; i < fullMap.length; i++) {
        final dx = (fullMap.position(i).x - brightestPos.x).abs();
        if (dx > maxDx) {
          maxDx = dx;
          targetFileId = fullMap.id(i);
        }
      }
      expect(maxDx, greaterThan(0.5));

      final navKey = GlobalKey<NavigatorState>();
      const viewportSize = Size(1280, 800);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = viewportSize;
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(
                      library: library,
                      parameter: HistoryCosmosParameter(
                        focusFileId: targetFileId,
                      ),
                    ),
                    transitionDuration: const Duration(milliseconds: 680),
                    reverseTransitionDuration: const Duration(
                      milliseconds: 520,
                    ),
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => Align(
                    alignment: Alignment.topLeft,
                    child: Padding(
                      padding: const EdgeInsets.only(left: 40, top: 60),
                      child: SizedBox(
                        width: 380,
                        height: 270,
                        child: HistoryCosmosPreview(
                          scope: _scope,
                          todayLocalDate: today,
                          tracks: const [],
                          library: library,
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      ({CosmosCameraPose pose, double opacity, double? highlightBlend})?
      findShuttle() {
        for (final element in find.byType(AnimatedBuilder).evaluate()) {
          final widget = element.widget;
          if (widget is! AnimatedBuilder) continue;
          try {
            final built = widget.builder(element, widget.child);
            final pose = debugCosmosShuttlePose(built);
            if (pose != null) {
              return (
                pose: pose,
                opacity: debugCosmosShuttleOpacity(built) ?? 1.0,
                highlightBlend: debugCosmosShuttleHighlightBlend(built),
              );
            }
          } catch (_) {
            // Skip builders that require ancestor context not needed here.
          }
        }
        return null;
      }

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();

      final pushSamples =
          <({int ms, double opacity, double? highlightBlend, double focusX})>[];
      CosmosCameraPose? lastShuttlePose;
      CosmosSkyState? stateDuringPush;
      for (var ms = 0; ms <= 680; ms += 34) {
        if (ms > 0) await tester.pump(const Duration(milliseconds: 34));
        final skyFinder = find.byType(CosmosSky);
        if (skyFinder.evaluate().length == 1) {
          final currentState = tester.state<CosmosSkyState>(skyFinder);
          stateDuringPush ??= currentState;
          expect(
            identical(currentState, stateDuringPush),
            isTrue,
            reason: 'CosmosSkyState instance changed during push flight',
          );
        }
        final shuttle = findShuttle();
        if (shuttle != null) {
          lastShuttlePose = shuttle.pose;
          expect(
            shuttle.opacity,
            1.0,
            reason: 'Single-instance Hero shuttle must remain opaque on push',
          );
          pushSamples.add((
            ms: ms,
            opacity: shuttle.opacity,
            highlightBlend: shuttle.highlightBlend,
            focusX: shuttle.pose.focus.x,
          ));
        }
      }

      // Just after the shuttle finishes and is removed.
      await tester.pump(const Duration(milliseconds: 34));
      final skyState = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final skyFocusX = skyState.debugPose.focus.x;

      expect(stateDuringPush, isNotNull);
      expect(
        identical(stateDuringPush, skyState),
        isTrue,
        reason:
            'CosmosSkyState during push Hero flight must be the exact same '
            'instance as after landing',
      );
      expect(lastShuttlePose, isNotNull);
      expect(
        (lastShuttlePose!.focus.x - skyFocusX).abs(),
        lessThan(0.01),
        reason:
            'Shuttle must land on the highlighted track pose '
            '(shuttle=${lastShuttlePose.focus.x}, sky=$skyFocusX)',
      );
      // highlightBlend must stay 0.0 during push flight so star highlights do
      // not jump before _c.start() completes, then ramp smoothly after landing.
      final pushBlends = pushSamples
          .where((s) => s.highlightBlend != null)
          .map((s) => s.highlightBlend!);
      expect(pushBlends, isNotEmpty);
      expect(
        pushBlends.every((b) => b == 0.0),
        isTrue,
        reason:
            'Push highlightBlend must stay 0.0 during push flight; '
            'samples=$pushSamples',
      );

      // Verify exit keeps the exact same opaque CosmosSkyState instance.
      await tester.pumpAndSettle();
      final stateBeforePop = tester.state<CosmosSkyState>(
        find.byType(CosmosSky),
      );
      expect(identical(stateBeforePop, skyState), isTrue);
      navKey.currentState!.pop();
      await tester.pump();

      final popSamples = <({int ms, double opacity, double? highlightBlend})>[];
      for (var ms = 0; ms <= 520; ms += 26) {
        if (ms > 0) await tester.pump(const Duration(milliseconds: 26));
        final skyFinder = find.byType(CosmosSky);
        if (skyFinder.evaluate().length == 1) {
          final currentState = tester.state<CosmosSkyState>(skyFinder);
          expect(
            identical(currentState, stateBeforePop),
            isTrue,
            reason:
                'CosmosSkyState during pop Hero flight must be the exact same '
                'instance as before pop',
          );
        }
        final shuttle = findShuttle();
        if (shuttle != null) {
          expect(
            shuttle.opacity,
            1.0,
            reason: 'Single-instance Hero shuttle must remain opaque on pop',
          );
          popSamples.add((
            ms: ms,
            opacity: shuttle.opacity,
            highlightBlend: shuttle.highlightBlend,
          ));
        }
      }
      expect(popSamples, isNotEmpty);
      expect(
        popSamples.any(
          (s) =>
              s.highlightBlend != null &&
              s.highlightBlend! > 0.01 &&
              s.highlightBlend! < 0.99,
        ),
        isTrue,
        reason: 'Pop highlightBlend must interpolate smoothly (1 -> 0)',
      );

      // ignore: avoid_print
      print(
        '[DIAG SINGLE-INSTANCE] targetFileId=$targetFileId '
        'samePush=${identical(stateDuringPush, skyState)} '
        'samePop=${identical(stateBeforePop, skyState)} '
        'shuttleEndFocusX=${lastShuttlePose.focus.x.toStringAsFixed(4)} '
        'skyFocusX=${skyFocusX.toStringAsFixed(4)} '
        'pushBlends=${pushBlends.length} '
        'popSamples=${popSamples.length}',
      );

      await tester.pumpAndSettle();
      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'CosmosIdentity entrance moves monotonically when async metadata arrives',
    (tester) async {
      final library = _DelayedMetadataLibrary(delayMs: 350);
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await _Library().map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      const viewportSize = Size(1280, 800);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = viewportSize;
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: const Duration(milliseconds: 680),
                    reverseTransitionDuration: const Duration(
                      milliseconds: 520,
                    ),
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => const SizedBox.shrink(),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();

      final samples = <({int ms, double top, double height})>[];
      for (var ms = 0; ms <= 720; ms += 16) {
        if (ms > 0) await tester.pump(const Duration(milliseconds: 16));
        final finder = find.byType(CosmosIdentity);
        if (finder.evaluate().isEmpty) continue;
        final rect = tester.getRect(finder.first);
        samples.add((ms: ms, top: rect.top, height: rect.height));
      }

      expect(samples, isNotEmpty);
      var maxUpwardJump = 0.0;
      for (var i = 1; i < samples.length; i++) {
        final dy = samples[i].top - samples[i - 1].top;
        if (dy < -maxUpwardJump) maxUpwardJump = -dy;
        expect(
          dy,
          greaterThanOrEqualTo(-0.01),
          reason:
              'CosmosIdentity jumped upward between '
              '${samples[i - 1].ms}ms (${samples[i - 1].top.toStringAsFixed(2)}, '
              'h=${samples[i - 1].height.toStringAsFixed(1)}) and '
              '${samples[i].ms}ms (${samples[i].top.toStringAsFixed(2)}, '
              'h=${samples[i].height.toStringAsFixed(1)}), '
              'dy=${dy.toStringAsFixed(2)}',
        );
      }

      // ignore: avoid_print
      print(
        '[DIAG 2 IDENTITY] samples=${samples.length} '
        'hStart=${samples.first.height.toStringAsFixed(1)} '
        'hEnd=${samples.last.height.toStringAsFixed(1)} '
        'topStart=${samples.first.top.toStringAsFixed(2)} '
        'topEnd=${samples.last.top.toStringAsFixed(2)} '
        'maxUpwardJump=${maxUpwardJump.toStringAsFixed(4)}px',
      );

      await tester.pumpAndSettle();
      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'focusTrackKey-only enter tracks async resolve mid-flight without jump',
    (tester) async {
      final library = _Library()..pendingResolve = Completer<Map<String, int>>();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await _Library().map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      const targetFileId = 42;
      const targetTrackKey = 'uuid-42';
      final navKey = GlobalKey<NavigatorState>();
      const viewportSize = Size(1280, 800);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = viewportSize;
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(
                      library: library,
                      parameter: const HistoryCosmosParameter(
                        focusTrackKey: targetTrackKey,
                      ),
                    ),
                    transitionDuration: const Duration(milliseconds: 680),
                    reverseTransitionDuration: const Duration(
                      milliseconds: 520,
                    ),
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => Align(
                    alignment: Alignment.topLeft,
                    child: Padding(
                      padding: const EdgeInsets.only(left: 40, top: 60),
                      child: SizedBox(
                        width: 380,
                        height: 270,
                        child: HistoryCosmosPreview(
                          scope: _scope,
                          todayLocalDate: today,
                          tracks: const [],
                          library: library,
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      ({CosmosCameraPose pose, double opacity, double? highlightBlend})?
      findShuttle() {
        for (final element in find.byType(AnimatedBuilder).evaluate()) {
          final widget = element.widget;
          if (widget is! AnimatedBuilder) continue;
          try {
            final built = widget.builder(element, widget.child);
            final pose = debugCosmosShuttlePose(built);
            if (pose != null) {
              return (
                pose: pose,
                opacity: debugCosmosShuttleOpacity(built) ?? 1.0,
                highlightBlend: debugCosmosShuttleHighlightBlend(built),
              );
            }
          } catch (_) {
            // Skip builders that require ancestor context not needed here.
          }
        }
        return null;
      }

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();

      final frames =
          <({
            int ms,
            double shuttleFocusX,
            double skyFocusX,
            double opacity,
            double? highlightBlend,
          })>[];
      CosmosCameraPose? lastShuttlePose;
      var maxStep = 0.0;
      for (var ms = 0; ms <= 680; ms += 34) {
        if (ms > 0) await tester.pump(const Duration(milliseconds: 34));
        if (ms == 68 && !library.pendingResolve!.isCompleted) {
          library.pendingResolve!.complete({targetTrackKey: targetFileId});
        }
        final shuttle = findShuttle();
        final skyFinder = find.byType(CosmosSky);
        final skyFocusX = skyFinder.evaluate().isEmpty
            ? double.nan
            : tester.state<CosmosSkyState>(skyFinder).debugPose.focus.x;
        if (shuttle != null) {
          expect(shuttle.opacity, 1.0);
          if (lastShuttlePose != null) {
            final step = (shuttle.pose.focus.x - lastShuttlePose.focus.x).abs();
            if (step > maxStep) maxStep = step;
          }
          lastShuttlePose = shuttle.pose;
          frames.add((
            ms: ms,
            shuttleFocusX: shuttle.pose.focus.x,
            skyFocusX: skyFocusX,
            opacity: shuttle.opacity,
            highlightBlend: shuttle.highlightBlend,
          ));
        }
      }

      await tester.pump(const Duration(milliseconds: 34));
      final skyState = tester.state<CosmosSkyState>(find.byType(CosmosSky));
      final finalSkyFocusX = skyState.debugPose.focus.x;
      final brightestFocusX = CosmosCamera.computeInitialPose(
        [
          fullMap.position(fullMap.brightest),
          if (fullMap.nearby(fullMap.brightest).isNotEmpty)
            fullMap.position(fullMap.nearby(fullMap.brightest).first),
        ],
        viewportSize,
      ).focus.x;

      expect(library.resolvedKeys, contains(targetTrackKey));
      expect(lastShuttlePose, isNotNull);
      // Confirm the resolved track actually differs from brightest.
      expect(
        (finalSkyFocusX - brightestFocusX).abs(),
        greaterThan(0.05),
        reason: 'Test target must move camera away from brightest star',
      );
      // Shuttle must converge smoothly to the live resolved sky pose.
      expect(
        (lastShuttlePose!.focus.x - finalSkyFocusX).abs(),
        lessThan(0.02),
        reason:
            'Shuttle must land on resolved track pose '
            '(shuttle=${lastShuttlePose.focus.x}, sky=$finalSkyFocusX)',
      );
      // Confirm no discontinuous jump on any frame (including resolve frame).
      expect(
        maxStep,
        lessThan(0.15),
        reason: 'Shuttle focusX jumped discontinuously: maxStep=$maxStep',
      );
      final pushBlends = frames
          .where((f) => f.highlightBlend != null)
          .map((f) => f.highlightBlend!);
      expect(pushBlends, isNotEmpty);
      expect(
        pushBlends.every((b) => b == 0.0),
        isTrue,
        reason: 'Push highlightBlend must stay 0.0 during push flight',
      );

      // ignore: avoid_print
      print(
        '[DIAG FOCUS_KEY] target=$targetTrackKey '
        'brightestFocusX=${brightestFocusX.toStringAsFixed(4)} '
        'shuttleEndFocusX=${lastShuttlePose.focus.x.toStringAsFixed(4)} '
        'skyEndFocusX=${finalSkyFocusX.toStringAsFixed(4)} '
        'diff=${(lastShuttlePose.focus.x - finalSkyFocusX).abs().toStringAsFixed(4)} '
        'maxStep=${maxStep.toStringAsFixed(4)} '
        'pushBlends=${pushBlends.length}',
      );
      // ignore: avoid_print
      for (final f in frames) {
        // ignore: avoid_print
        print(
          '  ms=${f.ms.toString().padLeft(3)} '
          'shuttleX=${f.shuttleFocusX.toStringAsFixed(4)} '
          'skyX=${f.skyFocusX.isNaN ? 'nan' : f.skyFocusX.toStringAsFixed(4)} '
          'opacity=${f.opacity.toStringAsFixed(3)}',
        );
      }

      await tester.pumpAndSettle();
      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'Highlight connecting lines draw on after Hero push and retract cleanly on pop',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      const viewportSize = Size(1280, 800);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = viewportSize;
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();
      Route<void>? pushedRoute;

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  final route = RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: const Duration(milliseconds: 680),
                    reverseTransitionDuration: const Duration(
                      milliseconds: 520,
                    ),
                  );
                  pushedRoute = route;
                  return route;
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => Align(
                    alignment: Alignment.topLeft,
                    child: Padding(
                      padding: const EdgeInsets.only(left: 40, top: 60),
                      child: SizedBox(
                        width: 380,
                        height: 270,
                        child: HistoryCosmosPreview(
                          scope: _scope,
                          todayLocalDate: today,
                          tracks: const [],
                          library: library,
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      double? currentLineReveal() {
        final sky = find.byType(CosmosSky);
        if (sky.evaluate().isEmpty) return null;
        return tester.state<CosmosSkyState>(sky).debugLineReveal;
      }

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();
      final routeAnimation = (pushedRoute as ModalRoute<void>).animation!;

      Color? outerBackdropColor() {
        final page = find.byType(HistoryCosmosPage);
        final colored = find.descendant(
          of: page,
          matching: find.byType(ColoredBox),
        );
        if (colored.evaluate().isEmpty) return null;
        return tester.widget<ColoredBox>(colored.first).color;
      }

      // Push flight: lineReveal must stay 0.0 while outer backdrop fades
      // smoothly from 0 -> 1 with kCosmosBackdropColor RGB (no binary snap).
      final pushFrames = <({int ms, double t, String status, double reveal})>[];
      var pushAlpha = 0.0;
      var pushIntermediateBackdrop = 0;
      var elapsed = 0;
      while (routeAnimation.status != AnimationStatus.completed) {
        final backdrop = outerBackdropColor();
        if (backdrop != null) {
          expect(
            backdrop.a,
            greaterThanOrEqualTo(pushAlpha - 1e-6),
            reason:
                'Outer cosmos backdrop alpha must increase monotonically '
                'during Hero push at ${elapsed}ms '
                '(t=${routeAnimation.value.toStringAsFixed(3)})',
          );
          if (backdrop.a > 0.0 && backdrop.a < 1.0) {
            pushIntermediateBackdrop++;
          }
          pushAlpha = backdrop.a;
        }
        final reveal = currentLineReveal();
        if (reveal != null) {
          expect(
            reveal,
            0.0,
            reason:
                'Highlight lines leaked during Hero push at ${elapsed}ms '
                '(t=${routeAnimation.value.toStringAsFixed(3)})',
          );
          pushFrames.add((
            ms: elapsed,
            t: routeAnimation.value,
            status: routeAnimation.status.name,
            reveal: reveal,
          ));
        }
        await tester.pump(const Duration(milliseconds: 40));
        elapsed += 40;
      }
      expect(
        pushIntermediateBackdrop,
        greaterThan(0),
        reason: 'Expected smooth intermediate backdrop fade frames during push',
      );
      expect(
        outerBackdropColor(),
        kCosmosBackdropColor,
        reason: 'Outer cosmos backdrop must become solid once push settles',
      );

      // Post-Hero draw-on: lineReveal must increase monotonically from 0 -> 1.
      final drawFrames = <({int afterMs, double reveal})>[];
      var lastReveal = 0.0;
      for (var afterMs = 0; afterMs <= 560; afterMs += 40) {
        final reveal = currentLineReveal()!;
        expect(
          reveal,
          greaterThanOrEqualTo(lastReveal),
          reason: 'lineReveal must increase monotonically during draw-on',
        );
        drawFrames.add((afterMs: afterMs, reveal: reveal));
        lastReveal = reveal;
        await tester.pump(const Duration(milliseconds: 40));
      }
      expect(currentLineReveal(), 1.0);
      expect(
        drawFrames.any((f) => f.reveal > 0.0 && f.reveal < 1.0),
        isTrue,
        reason: 'Expected intermediate draw-on frames between 0.0 and 1.0',
      );

      // Pop flight: lineReveal must retract monotonically from 1 -> 0 over
      // rawT 1.0 -> 0.62 and remain 0.0 for the rest of the shrink-back flight,
      // while the outer backdrop fades smoothly from 1 -> 0.
      navKey.currentState!.pop();
      await tester.pump();
      final popFrames = <({int ms, double t, double reveal})>[];
      var popIntermediateBackdrop = 0;
      var lastPopAlpha = 1.0;
      var lastPopReveal = 1.0;
      var popMs = 0;
      while (routeAnimation.status != AnimationStatus.dismissed &&
          popMs <= 600) {
        final backdrop = outerBackdropColor();
        if (backdrop != null) {
          expect(
            backdrop.a,
            lessThanOrEqualTo(lastPopAlpha + 1e-6),
            reason:
                'Outer cosmos backdrop alpha must decrease monotonically '
                'during Hero pop at ${popMs}ms '
                '(t=${routeAnimation.value.toStringAsFixed(3)})',
          );
          if (backdrop.a > 0.0 && backdrop.a < 1.0) {
            popIntermediateBackdrop++;
          }
          lastPopAlpha = backdrop.a;
        }
        final reveal = currentLineReveal();
        if (reveal != null) {
          expect(
            reveal,
            lessThanOrEqualTo(lastPopReveal + 1e-9),
            reason: 'lineReveal must retract monotonically during pop',
          );
          if (routeAnimation.value <= 0.62) {
            expect(
              reveal,
              0.0,
              reason:
                  'Highlight lines must be 0.0 after initial pop retract '
                  '(t=${routeAnimation.value.toStringAsFixed(3)})',
            );
          }
          popFrames.add((
            ms: popMs,
            t: routeAnimation.value,
            reveal: reveal,
          ));
          lastPopReveal = reveal;
        }
        await tester.pump(const Duration(milliseconds: 32));
        popMs += 32;
      }
      expect(
        popIntermediateBackdrop,
        greaterThan(0),
        reason: 'Expected smooth intermediate backdrop fade frames during pop',
      );
      expect(
        popFrames.any((f) => f.reveal > 0.0 && f.reveal < 1.0),
        isTrue,
        reason: 'Expected intermediate retract frames between 1.0 and 0.0',
      );

      // ignore: avoid_print
      print('[LINE_REVEAL] PUSH FLIGHT (${pushFrames.length} frames):');
      for (final f in pushFrames) {
        // ignore: avoid_print
        print(
          '  push ms=${f.ms.toString().padLeft(3)} '
          't=${f.t.toStringAsFixed(3)} '
          'status=${f.status} '
          'reveal=${f.reveal.toStringAsFixed(4)}',
        );
      }
      // ignore: avoid_print
      print('[LINE_REVEAL] POST-HERO DRAW-ON (${drawFrames.length} frames):');
      for (final f in drawFrames) {
        // ignore: avoid_print
        print(
          '  draw +${f.afterMs.toString().padLeft(3)}ms '
          'reveal=${f.reveal.toStringAsFixed(4)}',
        );
      }
      // ignore: avoid_print
      print('[LINE_REVEAL] POP RETRACT (${popFrames.length} frames):');
      for (final f in popFrames) {
        // ignore: avoid_print
        print(
          '  pop  ms=${f.ms.toString().padLeft(3)} '
          't=${f.t.toStringAsFixed(3)} '
          'reveal=${f.reveal.toStringAsFixed(4)}',
        );
      }

      await tester.pumpAndSettle();
      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'HUD stays hidden until Hero covers viewport and CosmosControls has no nested HistoryEntrance',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      Route<void>? pushedRoute;
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  final route = RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: const Duration(milliseconds: 680),
                    reverseTransitionDuration: const Duration(
                      milliseconds: 520,
                    ),
                  );
                  pushedRoute = route;
                  return route;
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => Align(
                    alignment: Alignment.topLeft,
                    child: Padding(
                      padding: const EdgeInsets.only(left: 40, top: 60),
                      child: SizedBox(
                        width: 380,
                        height: 270,
                        child: HistoryCosmosPreview(
                          scope: _scope,
                          todayLocalDate: today,
                          tracks: const [],
                          library: library,
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();
      final routeAnimation = (pushedRoute as ModalRoute<void>).animation!;

      double? ancestorOpacity(Finder finder) {
        if (finder.evaluate().isEmpty) return null;
        final opacityFinder = find.ancestor(
          of: finder.first,
          matching: find.byType(Opacity),
        );
        if (opacityFinder.evaluate().isEmpty) return null;
        return tester.widget<Opacity>(opacityFinder.first).opacity;
      }

      while (routeAnimation.value < 0.80) {
        final identityOpacity = ancestorOpacity(find.byType(CosmosIdentity));
        if (identityOpacity != null) {
          expect(
            identityOpacity,
            0.0,
            reason:
                'CosmosIdentity leaked at t=${routeAnimation.value.toStringAsFixed(3)}',
          );
        }
        final controlsOpacity = ancestorOpacity(find.byType(CosmosControls));
        if (controlsOpacity != null) {
          expect(
            controlsOpacity,
            0.0,
            reason:
                'CosmosControls leaked at t=${routeAnimation.value.toStringAsFixed(3)}',
          );
        }
        await tester.pump(const Duration(milliseconds: 40));
      }

      await tester.pumpAndSettle();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 1.0);
      expect(
        find.descendant(
          of: find.byType(CosmosControls),
          matching: find.byType(HistoryEntrance),
        ),
        findsNothing,
        reason: 'CosmosControls must not wrap items in nested HistoryEntrance',
      );

      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  test('Metro/Win8 motion constants and curves match specification', () {
    expect(HistoryMetro.ease, const Cubic(.1, .9, .2, 1));
    expect(HistoryMetro.exit, const Cubic(.9, .1, 1, .2));
    expect(HistoryMetro.cosmosPushDuration, const Duration(milliseconds: 367));
    expect(HistoryMetro.cosmosPopDuration, const Duration(milliseconds: 300));
    expect(
      HistoryMetro.cosmosEntranceTotalDuration,
      const Duration(milliseconds: 333),
    );
    expect(
      HistoryMetro.cosmosLineRevealDuration,
      const Duration(milliseconds: 300),
    );
    // Decelerate is fast out, slow in (above linear at midpoint).
    expect(HistoryMetro.ease.transform(0.25), greaterThan(0.5));
    // Accelerate is slow out, fast in (below linear at midpoint).
    expect(HistoryMetro.exit.transform(0.25), lessThan(0.15));
  });

  test('CosmosCameraPose.lerp interpolates yaw via shortest angular delta', () {
    final wrapForward = CosmosCameraPose.lerp(
      const CosmosCameraPose(yaw: 0.1, pitch: 0.5, distance: 2.0, focus: (x: 0, y: 0, z: 0)),
      const CosmosCameraPose(yaw: 2 * math.pi - 0.1, pitch: 0.5, distance: 2.0, focus: (x: 0, y: 0, z: 0)),
      0.5,
    );
    expect(CosmosCameraPose.shortestAngleDelta(0.1, 2 * math.pi - 0.1), closeTo(-0.2, 1e-9));
    expect(CosmosCameraPose.shortestAngleDelta(0.0, wrapForward.yaw).abs(), lessThan(1e-9));

    final multiTurn = CosmosCameraPose.lerp(
      const CosmosCameraPose(yaw: 0.0, pitch: 0.4, distance: 2.0, focus: (x: 0, y: 0, z: 0)),
      const CosmosCameraPose(yaw: 4 * math.pi + 0.3, pitch: 0.4, distance: 2.0, focus: (x: 0, y: 0, z: 0)),
      0.5,
    );
    expect(multiTurn.yaw, closeTo(0.15, 1e-9));
  });

  testWidgets(
    'Post-Hero overlayOpacity reveals continuously without a binary cliff',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      Route<void>? pushedRoute;
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  final route = RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: HistoryMetro.cosmosPushDuration,
                    reverseTransitionDuration: HistoryMetro.cosmosPopDuration,
                  );
                  pushedRoute = route;
                  return route;
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => SizedBox(
                    width: 380,
                    height: 270,
                    child: HistoryCosmosPreview(
                      scope: _scope,
                      todayLocalDate: today,
                      tracks: const [],
                      library: library,
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pump();
      final routeAnimation = (pushedRoute as ModalRoute<void>).animation!;

      double? currentOverlayOpacity() {
        final sky = find.byType(CosmosSky);
        if (sky.evaluate().isEmpty) return null;
        return tester.state<CosmosSkyState>(sky).debugOverlayOpacity;
      }

      // During Hero flight, overlayOpacity must stay 0.0.
      while (routeAnimation.status != AnimationStatus.completed) {
        final opacity = currentOverlayOpacity();
        if (opacity != null) {
          expect(opacity, 0.0);
        }
        await tester.pump(const Duration(milliseconds: 40));
      }

      // After Hero completes, overlayOpacity must ramp smoothly from 0 -> 1.
      final samples = <double>[];
      var last = 0.0;
      for (var ms = 0; ms <= 400; ms += 32) {
        final opacity = currentOverlayOpacity()!;
        expect(opacity, greaterThanOrEqualTo(last - 1e-9));
        samples.add(opacity);
        last = opacity;
        await tester.pump(const Duration(milliseconds: 32));
      }
      expect(samples.last, 1.0);
      expect(samples.any((v) => v > 0.0 && v < 1.0), isTrue);

      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  testWidgets(
    'Sibling horizontal slide paints opaque kCosmosBackdropColor from frame 0',
    (tester) async {
      final parameter = RouterTransitionParameter(
        '/history/artists',
        historyCosmosRoute,
      );
      late final PageRouteBuilder<void> route;
      route = PageRouteBuilder<void>(
        settings: RouteSettings(name: historyCosmosRoute, arguments: parameter),
        transitionDuration: Duration.zero,
        reverseTransitionDuration: Duration.zero,
        pageBuilder: (context, _, _) => RouterAnimation(
          const SizedBox(key: Key('sibling-cosmos')),
          route: route,
          opaqueBackdropColor: kCosmosBackdropColor,
        ),
      );

      await tester.pumpWidget(
        FluentApp(
          home: Navigator(
            onGenerateRoute: (_) => route,
          ),
        ),
      );
      // Frame 0 of the sibling slide.
      final boxes = find.descendant(
        of: find.byType(RouterAnimation),
        matching: find.byType(ColoredBox),
      );
      expect(boxes, findsWidgets);
      expect(
        tester.widget<ColoredBox>(boxes.first).color,
        kCosmosBackdropColor,
      );

      // Mid-slide frame remains fully opaque.
      await tester.pump(const Duration(milliseconds: 100));
      expect(
        tester.widget<ColoredBox>(boxes.first).color,
        kCosmosBackdropColor,
      );

      await tester.pumpAndSettle();
      expect(
        tester.widget<ColoredBox>(boxes.first).color,
        kCosmosBackdropColor,
      );
    },
  );

  testWidgets(
    'Persisted camera state survives route pop and re-enter after orbiting',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: HistoryMetro.cosmosPushDuration,
                    reverseTransitionDuration: HistoryMetro.cosmosPopDuration,
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => SizedBox(
                    width: 380,
                    height: 270,
                    child: HistoryCosmosPreview(
                      scope: _scope,
                      todayLocalDate: today,
                      tracks: const [],
                      library: library,
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Enter Cosmos.
      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pumpAndSettle();

      // Orbit the camera significantly by dragging the stage.
      final skyFinder = find.byType(CosmosSky);
      final initialState = tester.state<CosmosSkyState>(skyFinder).currentCameraState;
      await tester.drag(skyFinder, const Offset(140, -40));
      await tester.pumpAndSettle();

      final orbitedState = tester.state<CosmosSkyState>(skyFinder).currentCameraState;
      expect(orbitedState.userAdjusted, isTrue);
      expect(
        (orbitedState.pose.yaw - initialState.pose.yaw).abs(),
        greaterThan(0.2),
      );

      // Verify persisted session holds the rotated pose.
      final saved = history.savedCosmosSession(_scope, today);
      expect(saved, isNotNull);
      expect(saved!.cameraState, isNotNull);
      expect(saved.cameraState!.userAdjusted, isTrue);
      expect(saved.cameraState!.pose.yaw, closeTo(orbitedState.pose.yaw, 1e-3));

      // Pop back to Overview and re-enter Cosmos.
      navKey.currentState!.pop();
      await tester.pumpAndSettle();
      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pumpAndSettle();

      final restoredState = tester.state<CosmosSkyState>(find.byType(CosmosSky)).currentCameraState;
      expect(restoredState.userAdjusted, isTrue);
      expect(restoredState.pose.yaw, closeTo(orbitedState.pose.yaw, 1e-3));
      expect(restoredState.pose.pitch, closeTo(orbitedState.pose.pitch, 1e-3));

      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  test(
    'HistoryScopeProvider rejects stale generation Cosmos session writes and reads',
    () {
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final gen0 = history.libraryGeneration;
      final state = CosmosSessionState(
        selectedFileId: 42,
        lens: CosmosLens.mood,
      );
      history.saveCosmosSession(_scope, today, state, generation: gen0);
      expect(
        history.savedCosmosSession(_scope, today, generation: gen0),
        same(state),
      );

      history.resetForLibraryChange();
      final gen1 = history.libraryGeneration;
      expect(gen1, greaterThan(gen0));
      expect(history.savedCosmosSession(_scope, today), isNull);

      // Stale generation write after reset must be ignored.
      history.saveCosmosSession(_scope, today, state, generation: gen0);
      expect(history.savedCosmosSession(_scope, today), isNull);
      expect(
        history.savedCosmosSession(_scope, today, generation: gen0),
        isNull,
      );

      // Current generation write succeeds.
      final freshState = CosmosSessionState(selectedFileId: 99);
      history.saveCosmosSession(_scope, today, freshState, generation: gen1);
      expect(
        history.savedCosmosSession(_scope, today, generation: gen1),
        same(freshState),
      );
      history.dispose();
    },
  );

  testWidgets(
    'Hero flight shuttle does not clobber persisted camera state during pop',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final navKey = GlobalKey<NavigatorState>();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: HistoryMetro.cosmosPushDuration,
                    reverseTransitionDuration: HistoryMetro.cosmosPopDuration,
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => SizedBox(
                    width: 380,
                    height: 270,
                    child: HistoryCosmosPreview(
                      scope: _scope,
                      todayLocalDate: today,
                      tracks: const [],
                      library: library,
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pumpAndSettle();

      final skyFinder = find.byType(CosmosSky);
      await tester.drag(skyFinder, const Offset(160, -35));
      await tester.pumpAndSettle();

      final savedBeforePop =
          history.savedCosmosSession(_scope, today)!.cameraState!;
      expect(savedBeforePop.userAdjusted, isTrue);

      // Start pop and verify mid-flight shuttle never overwrites saved pose.
      navKey.currentState!.pop();
      await tester.pump(const Duration(milliseconds: 100));
      final savedMidPop =
          history.savedCosmosSession(_scope, today)!.cameraState!;
      expect(savedMidPop.pose.yaw, closeTo(savedBeforePop.pose.yaw, 1e-4));
      expect(savedMidPop.pose.pitch, closeTo(savedBeforePop.pose.pitch, 1e-4));

      await tester.pumpAndSettle();
      final savedAfterPop =
          history.savedCosmosSession(_scope, today)!.cameraState!;
      expect(savedAfterPop.pose.yaw, closeTo(savedBeforePop.pose.yaw, 1e-4));
      expect(savedAfterPop.pose.pitch, closeTo(savedBeforePop.pose.pitch, 1e-4));

      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  test(
    'Ref-counted beginCosmosHeroPop/endCosmosHeroPop handles overlapping tokens',
    () {
      final tokenA = Object();
      final tokenB = Object();
      addTearDown(() {
        RuneRouterFrameImplementation.endCosmosHeroPop(tokenA);
        RuneRouterFrameImplementation.endCosmosHeroPop(tokenB);
      });
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isFalse,
      );
      RuneRouterFrameImplementation.beginCosmosHeroPop(tokenA);
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isTrue,
      );
      RuneRouterFrameImplementation.beginCosmosHeroPop(tokenB);
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isTrue,
      );
      // Ending tokenA must not clear chrome while tokenB is still active.
      RuneRouterFrameImplementation.endCosmosHeroPop(tokenA);
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isTrue,
      );
      // Releasing an already-released token is a safe no-op.
      RuneRouterFrameImplementation.endCosmosHeroPop(tokenA);
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isTrue,
      );
      RuneRouterFrameImplementation.endCosmosHeroPop(tokenB);
      expect(
        RuneRouterFrameImplementation.cosmosHeroPopInProgress.value,
        isFalse,
      );
    },
  );

  testWidgets(
    'CosmosSessionState restores lens across route re-entry',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);
      history.saveCosmosSession(
        _scope,
        today,
        CosmosSessionState(lens: CosmosLens.mood),
        generation: history.libraryGeneration,
      );

      final navKey = GlobalKey<NavigatorState>();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      final heroController = HeroController();

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              key: navKey,
              observers: [heroController, FlyoutRouteObserver()],
              onGenerateRoute: (settings) {
                if (settings.name == historyCosmosRoute) {
                  return RuneContentPageRoute<void>(
                    settings: settings,
                    builder: (_) => HistoryCosmosPage(library: library),
                    transitionDuration: Duration.zero,
                    reverseTransitionDuration: Duration.zero,
                  );
                }
                return RuneContentPageRoute<void>(
                  settings: settings,
                  builder: (_) => const SizedBox.shrink(),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      unawaited(navKey.currentState!.pushNamed(historyCosmosRoute));
      await tester.pumpAndSettle();

      expect(
        tester.widget<CosmosSky>(find.byType(CosmosSky)).lens,
        CosmosLens.mood,
      );

      await tester.pumpWidget(const SizedBox.shrink());
      heroController.dispose();
      history.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    },
  );

  test(
    'CosmosCameraPose.shortestAngleDelta and CosmosCamera.restoreState guard NaN/infinity',
    () {
      expect(CosmosCameraPose.shortestAngleDelta(double.nan, 1.0), 0.0);
      expect(CosmosCameraPose.shortestAngleDelta(1.0, double.infinity), 0.0);
      expect(
        CosmosCameraPose.shortestAngleDelta(
          double.negativeInfinity,
          double.nan,
        ),
        0.0,
      );

      final camera = CosmosCamera();
      final baseline = camera.saveState();
      camera.restoreState(
        const CosmosSavedCameraState(
          pose: CosmosCameraPose(
            yaw: double.nan,
            pitch: 0.4,
            distance: 2.0,
          ),
        ),
      );
      expect(camera.saveState(), baseline);

      camera.restoreState(
        const CosmosSavedCameraState(
          pose: CosmosCameraPose(
            yaw: 0.5,
            pitch: double.infinity,
            distance: 2.0,
          ),
        ),
      );
      expect(camera.saveState(), baseline);

      camera.restoreState(
        const CosmosSavedCameraState(
          pose: CosmosCameraPose(yaw: 0.5, pitch: 0.4, distance: 2.0),
          zoomRatio: double.nan,
        ),
      );
      expect(camera.saveState(), baseline);
      expect(camera.yaw.isFinite, isTrue);
      expect(camera.pitch.isFinite, isTrue);
      expect(camera.distance.isFinite, isTrue);
    },
  );

  testWidgets(
    'Interrupted push-to-pop and pop-to-push keep backdrop and overlay opacity continuous',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final controller = AnimationController(
        vsync: tester,
        duration: HistoryMetro.cosmosPushDuration,
      );
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      final route = _ControlledRoute<void>(
        settings: const RouteSettings(name: historyCosmosRoute),
        controlledAnimation: controller,
        builder: (_) => HistoryCosmosPage(
          library: library,
          isHeroTransition: true,
        ),
      );

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              onGenerateRoute: (_) => route,
            ),
          ),
        ),
      );

      double readBackdropAlpha() {
        final boxes = tester.widgetList<ColoredBox>(
          find.descendant(
            of: find.byType(HistoryCosmosPage),
            matching: find.byType(ColoredBox),
          ),
        );
        return boxes
            .firstWhere((b) => b.color.toARGB32() & 0x00FFFFFF ==
                kCosmosBackdropColor.toARGB32() & 0x00FFFFFF)
            .color
            .a;
      }

      double readOverlayOpacity() =>
          tester.widget<CosmosSky>(find.byType(CosmosSky)).overlayOpacity;

      // Push -> pop mid-flight: backdrop alpha must not jump at reversal.
      unawaited(controller.forward(from: 0.0));
      await tester.pump();
      controller.value = 0.52;
      await tester.pump();
      final alphaForward = readBackdropAlpha();

      unawaited(controller.reverse(from: 0.52));
      await tester.pump();
      final alphaReversed = readBackdropAlpha();
      expect((alphaReversed - alphaForward).abs(), lessThan(1e-6));

      // Settle at completed so _hasEntered == true, then pop -> push mid-flight.
      controller.value = 1.0;
      await tester.pump();
      await tester.pumpAndSettle();
      expect(readBackdropAlpha(), closeTo(1.0, 1e-6));
      expect(readOverlayOpacity(), closeTo(1.0, 1e-6));

      // Reverse partway through the popExit window (t: 1.0 -> 0.72).
      unawaited(controller.reverse(from: 1.0));
      await tester.pump();
      controller.value = 0.72;
      await tester.pump();
      final popOverlayBefore = readOverlayOpacity();
      final popAlphaBefore = readBackdropAlpha();
      expect(popOverlayBefore, lessThan(0.95));

      // Flip back to forward at the exact same t = 0.72: zero single-frame snap.
      unawaited(controller.forward(from: 0.72));
      await tester.pump();
      final popOverlayAfter = readOverlayOpacity();
      final popAlphaAfter = readBackdropAlpha();
      expect((popOverlayAfter - popOverlayBefore).abs(), lessThan(1e-6));
      expect((popAlphaAfter - popAlphaBefore).abs(), lessThan(1e-6));

      // Cleanly unmount so timers/tickers settle.
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'Async _restoreAndStart preserves saved lens, pathId, and stop while in flight',
    (tester) async {
      final library = _Library();
      final moodCompleter = Completer<CosmosInitResponse>();
      final routeCompleter = Completer<PlaylistOccurrencePage>();
      library.pending[CosmosLens.mood.index] = moodCompleter;
      library.pendingRoute = routeCompleter;

      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);
      history.saveCosmosSession(
        _scope,
        today,
        CosmosSessionState(
          lens: CosmosLens.mood,
          pathId: '25',
          stop: 1,
          sidebarOpen: true,
          sidebarModeName: 'routes',
          sidebarShowingHome: false,
        ),
        generation: history.libraryGeneration,
      );

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: HistoryCosmosPage(
              library: library,
              isHeroTransition: false,
            ),
          ),
        ),
      );

      // While async restore is blocked on mood map load, saved state must stay intact.
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      final duringLensLoad = history.savedCosmosSession(_scope, today)!;
      expect(duringLensLoad.lens, CosmosLens.mood);
      expect(duringLensLoad.pathId, '25');
      expect(duringLensLoad.stop, 1);

      moodCompleter.complete(_signal(count: 220, lens: CosmosLens.mood.index));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      // Still blocked on route load: saved pathId and stop must not be clobbered.
      final duringRouteLoad = history.savedCosmosSession(_scope, today)!;
      expect(duringRouteLoad.lens, CosmosLens.mood);
      expect(duringRouteLoad.pathId, '25');
      expect(duringRouteLoad.stop, 1);

      routeCompleter.complete(
        PlaylistOccurrencePage([_track(4), _track(3), _track(4)], null),
      );
      await tester.pumpAndSettle();

      final sky = tester.widget<CosmosSky>(find.byType(CosmosSky));
      expect(sky.lens, CosmosLens.mood);
      expect(sky.pathId, '25');
      expect(sky.stop, 1);

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'Non-Cosmos RouterAnimation sibling slide keeps transparent backdrop and stable tree',
    (tester) async {
      final parameter = RouterTransitionParameter(
        '/history/artists',
        '/history/tracks',
      );
      late final PageRouteBuilder<void> route;
      route = PageRouteBuilder<void>(
        settings: RouteSettings(name: '/history/tracks', arguments: parameter),
        transitionDuration: Duration.zero,
        reverseTransitionDuration: Duration.zero,
        pageBuilder: (context, _, _) => RouterAnimation(
          const SizedBox(key: Key('non-cosmos-sibling')),
          route: route,
        ),
      );

      await tester.pumpWidget(
        FluentApp(
          home: Navigator(
            onGenerateRoute: (_) => route,
          ),
        ),
      );

      final boxFinder = find.descendant(
        of: find.byType(RouterAnimation),
        matching: find.byType(ColoredBox),
      );
      expect(boxFinder, findsOneWidget);
      final elementAtStart = tester.element(boxFinder);
      expect(tester.widget<ColoredBox>(boxFinder).color, Colors.transparent);

      await tester.pump(const Duration(milliseconds: 100));
      expect(tester.element(boxFinder), same(elementAtStart));
      expect(tester.widget<ColoredBox>(boxFinder).color, Colors.transparent);

      await tester.pumpAndSettle();
      expect(tester.element(boxFinder), same(elementAtStart));
      expect(tester.widget<ColoredBox>(boxFinder).color, Colors.transparent);
    },
  );

  test(
    'CosmosCamera.restoreState preserves exact distance across advance for boundary zoom ratios',
    () {
      for (final (distance, zoomRatio) in [
        (4.8, 0.45),
        (0.3, 2.8),
      ]) {
        final camera = CosmosCamera();
        camera.restoreState(
          CosmosSavedCameraState(
            pose: CosmosCameraPose(yaw: 0.7, pitch: 0.2, distance: distance),
            zoomRatio: zoomRatio,
            userAdjusted: true,
          ),
        );
        expect(camera.distance, closeTo(distance, 1e-12));
        expect(camera.advance(0.5), isFalse);
        expect(camera.distance, closeTo(distance, 1e-12));
      }
    },
  );

  testWidgets(
    'Persisted pathId and stop restore even when sidebarOpen is false',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);
      history.saveCosmosSession(
        _scope,
        today,
        CosmosSessionState(
          pathId: '25',
          stop: 1,
          sidebarOpen: false,
          sidebarModeName: 'routes',
          sidebarShowingHome: false,
        ),
        generation: history.libraryGeneration,
      );

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: HistoryCosmosPage(
              library: library,
              isHeroTransition: false,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final sky = tester.widget<CosmosSky>(find.byType(CosmosSky));
      expect(sky.pathId, '25');
      expect(sky.stop, 1);
      expect(sky.drawerOpen, isFalse);

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  test('shortestAngleDelta returns finite 0.0 for extreme finite doubles', () {
    final delta = CosmosCameraPose.shortestAngleDelta(-1e308, 1e308);
    expect(delta.isFinite, isTrue);
    expect(delta, 0.0);
    final reverseDelta = CosmosCameraPose.shortestAngleDelta(1e308, -1e308);
    expect(reverseDelta.isFinite, isTrue);
    expect(reverseDelta, 0.0);
  });

  testWidgets(
    'HistoryCosmosPreview preserves overlay element identity across secondaryAnimation 0.0 -> 0.25 -> 0.45 -> 0.0',
    (tester) async {
      final scope = HistoryScopeProvider(initialScope: _scope);
      final library = _Library();
      final navKey = GlobalKey<NavigatorState>();
      final pushCtrl = AnimationController(
        vsync: const TestVSync(),
        duration: const Duration(milliseconds: 300),
      );
      addTearDown(scope.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider<HistoryScopeProvider>.value(
          value: scope,
          child: FluentApp(
            navigatorKey: navKey,
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: SizedBox(
              width: 400,
              height: 300,
              child: HistoryCosmosPreview(
                scope: _scope,
                tracks: const [],
                litTracks: 42,
                library: library,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final overlayOpacityFinder = find.byWidgetPredicate(
        (widget) =>
            widget is Opacity &&
            widget.child is ConstrainedBox &&
            find
                .descendant(
                  of: find.byWidget(widget),
                  matching: find.textContaining('8,200', findRichText: true),
                )
                .evaluate()
                .isNotEmpty,
      );
      expect(overlayOpacityFinder, findsOneWidget);
      final overlayTextFinder = find.descendant(
        of: overlayOpacityFinder,
        matching: find.byType(ConstrainedBox),
      );
      final elementAtZero = tester.element(overlayTextFinder.first);
      expect(tester.widget<Opacity>(overlayOpacityFinder.first).opacity, 1.0);

      navKey.currentState!.push(
        _ControlledRoute<void>(
          controlledAnimation: pushCtrl,
          builder: (_) => const SizedBox.expand(),
        ),
      );
      await tester.pump();

      pushCtrl.value = 0.25;
      await tester.pump();
      expect(
        identical(tester.element(overlayTextFinder.first), elementAtZero),
        isTrue,
      );
      expect(tester.widget<Opacity>(overlayOpacityFinder.first).opacity, 1.0);

      pushCtrl.value = 0.45;
      await tester.pump();
      expect(
        identical(tester.element(overlayTextFinder.first), elementAtZero),
        isTrue,
      );
      expect(
        tester.widget<Opacity>(overlayOpacityFinder.first).opacity,
        lessThan(1.0),
      );

      pushCtrl.value = 0.0;
      await tester.pump();
      expect(
        identical(tester.element(overlayTextFinder.first), elementAtZero),
        isTrue,
      );
      expect(tester.widget<Opacity>(overlayOpacityFinder.first).opacity, 1.0);

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'early sidebar toggle while _c.start() is pending aborts restore overwrite and persists on dispose',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      final startPending = Completer<List<int>>();
      library.pendingNeighbors[fullMap.id(fullMap.brightest)] = startPending;

      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);
      history.saveCosmosSession(
        _scope,
        today,
        CosmosSessionState(
          lens: CosmosLens.mood,
          pathId: '25',
          stop: 1,
          sidebarOpen: true,
          sidebarModeName: 'routes',
          sidebarShowingHome: false,
        ),
        generation: history.libraryGeneration,
      );

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: HistoryCosmosPage(
              library: library,
              isHeroTransition: false,
            ),
          ),
        ),
      );

      await tester.pump();
      // User toggles the sidebar closed while _c.start() is still awaiting nearby().
      await tester.sendKeyEvent(LogicalKeyboardKey.keyI);
      await tester.pump();

      final afterToggle = history.savedCosmosSession(_scope, today)!;
      expect(afterToggle.sidebarOpen, isFalse);

      // Completing start() must not overwrite the user's lens or stop.
      startPending.complete(const [1, 2, 3]);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      final afterStart = history.savedCosmosSession(_scope, today)!;
      expect(afterStart.sidebarOpen, isFalse);
      expect(afterStart.lens, CosmosLens.semantic);
      expect(afterStart.stop, 0);

      // Disposing persists the user's state.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();

      final afterDispose = history.savedCosmosSession(_scope, today)!;
      expect(afterDispose.sidebarOpen, isFalse);
      expect(afterDispose.lens, CosmosLens.semantic);
      expect(afterDispose.stop, 0);
    },
  );

  test(
    'isCosmosHeroTransition and NoEffectRouteTransitionMixin.canTransitionTo match only Overview -> Cosmos',
    () {
      expect(
        isCosmosHeroTransition(
          RouteSettings(
            name: historyCosmosRoute,
            arguments: RouterTransitionParameter(
              historyRoute,
              historyCosmosRoute,
            ),
          ),
          null,
        ),
        isTrue,
      );
      expect(
        isCosmosHeroTransition(
          RouteSettings(
            name: historyCosmosRoute,
            arguments: RouterTransitionParameter(
              '/albums',
              historyCosmosRoute,
            ),
          ),
          null,
        ),
        isFalse,
      );
      expect(
        isCosmosHeroTransition(
          RouteSettings(
            name: historyRoute,
            arguments: RouterTransitionParameter(
              historyRoute,
              historyCosmosRoute,
            ),
          ),
          null,
        ),
        isFalse,
      );
      expect(
        isCosmosHeroTransition(
          const RouteSettings(name: historyCosmosRoute),
          null,
        ),
        isTrue,
      );

      final overviewRoute = RuneContentPageRoute<void>(
        settings: const RouteSettings(name: historyRoute),
        builder: (_) => const SizedBox.shrink(),
      );
      final cosmosRoute = RuneContentPageRoute<void>(
        settings: const RouteSettings(name: historyCosmosRoute),
        builder: (_) => const SizedBox.shrink(),
      );
      final otherRoute = RuneContentPageRoute<void>(
        settings: const RouteSettings(name: '/albums'),
        builder: (_) => const SizedBox.shrink(),
      );

      expect(overviewRoute.canTransitionTo(cosmosRoute), isTrue);
      expect(overviewRoute.canTransitionTo(otherRoute), isFalse);
      expect(otherRoute.canTransitionTo(cosmosRoute), isFalse);
      expect(cosmosRoute.canTransitionTo(overviewRoute), isFalse);
    },
  );

  testWidgets(
    'RouterAnimation defaults to Curves.easeOutQuint and 300ms while supporting opaqueBackdropColor',
    (tester) async {
      const defaultWidget = RouterAnimation(SizedBox.shrink());
      expect(defaultWidget.curve, Curves.easeOutQuint);
      expect(defaultWidget.opaqueBackdropColor, isNull);

      const cosmosWidget = RouterAnimation(
        SizedBox.shrink(),
        opaqueBackdropColor: kCosmosBackdropColor,
        curve: HistoryMetro.ease,
      );
      expect(cosmosWidget.curve, HistoryMetro.ease);
      expect(cosmosWidget.opaqueBackdropColor, kCosmosBackdropColor);

      await tester.pumpWidget(
        FluentApp(
          onGenerateRoute: (_) => RuneContentPageRoute<void>(
            settings: RouteSettings(
              name: '/albums',
              arguments: RouterTransitionParameter(
                '/artists',
                '/albums',
              ),
            ),
            builder: (context) => const RouterAnimation(
              Text('default'),
            ),
          ),
        ),
      );

      final slideFinder = find.byType(SlideTransition);
      expect(slideFinder, findsOneWidget);
      final initialSlide = tester.widget<SlideTransition>(slideFinder);
      final initialDx = initialSlide.position.value.dx;
      expect(initialDx.abs(), closeTo(0.1, 1e-6));

      await tester.pump(const Duration(milliseconds: 150));
      final midDx = tester.widget<SlideTransition>(slideFinder).position.value.dx;
      expect(
        midDx.abs(),
        closeTo(0.1 * (1 - Curves.easeOutQuint.transform(0.5)), 1e-4),
      );

      await tester.pump(const Duration(milliseconds: 150));
      final endDx = tester.widget<SlideTransition>(slideFinder).position.value.dx;
      expect(endDx, closeTo(0.0, 1e-6));
    },
  );

  test(
    'HistoryArtworkCache serves resolved paths synchronously via hasResolved and peek',
    () async {
      final cache = HistoryArtworkCache(
        1,
        fetch: ({required entities, required coverArtUuids}) async {
          return HistoryArtworkResponse(
            items: [
              for (final entity in entities)
                HistoryArtworkItem(
                  entity: entity,
                  path: '/tmp/${entity.key}.png',
                ),
            ],
            coverPaths: {
              for (final uuid in coverArtUuids) uuid: '/tmp/$uuid.png',
            },
          );
        },
      );

      expect(cache.hasResolved('uuid-1'), isFalse);
      expect(cache.peek('uuid-1'), isNull);

      final future = cache.resolve('uuid-1');
      expect(cache.hasResolved('uuid-1'), isFalse);

      final resolved = await future;
      expect(resolved, '/tmp/uuid-1.png');
      expect(cache.hasResolved('uuid-1'), isTrue);
      expect(cache.peek('uuid-1'), '/tmp/uuid-1.png');

      final entityFuture = cache.resolve(
        'track-42',
        kind: HistoryEntityKindSignal.track,
      );
      expect(
        cache.hasResolved('track-42', kind: HistoryEntityKindSignal.track),
        isFalse,
      );
      expect(
        await entityFuture,
        '/tmp/track-42.png',
      );
      expect(
        cache.hasResolved('track-42', kind: HistoryEntityKindSignal.track),
        isTrue,
      );
      expect(
        cache.peek('track-42', kind: HistoryEntityKindSignal.track),
        '/tmp/track-42.png',
      );
    },
  );

  testWidgets(
    'Stage holds lineReveal and highlightBlend at 0 until start completes, then ramps smoothly',
    (tester) async {
      final map = CosmosMap.decode(_signal(count: 24), interactive: true);
      final gate = Completer<void>();
      final library = _GatedNearbyLibrary(gate);
      final scopeProvider = HistoryScopeProvider();
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(scopeProvider.dispose);
      addTearDown(responsive.dispose);
      addTearDown(screen.dispose);

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: MultiProvider(
            providers: [
              ChangeNotifierProvider<ScreenSizeProvider>.value(value: screen),
              ChangeNotifierProvider<HistoryScopeProvider>.value(
                value: scopeProvider,
              ),
              ChangeNotifierProvider<ResponsiveProvider>.value(
                value: responsive,
              ),
              Provider<RequestCapabilities>.value(value: _Grants()),
            ],
            child: HistoryCosmosPage(
              library: library,
              isHeroTransition: true,
            ),
          ),
        ),
      );
      scopeProvider.cacheCosmosMap(_scope, scopeProvider.todayLocalDate, map);
      await tester.pump();

      final skyFinder = find.byType(CosmosSky);
      expect(skyFinder, findsOneWidget);
      {
        final state = tester.state<CosmosSkyState>(skyFinder);
        expect(state.debugLineReveal, 0.0);
        expect(state.debugHighlightBlend, 0.0);
      }

      gate.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 150));
      expect(skyFinder, findsOneWidget);
      {
        final state = tester.state<CosmosSkyState>(skyFinder);
        expect(state.debugLineReveal, greaterThan(0.0));
        expect(state.debugLineReveal, lessThan(1.0));
      }

      await tester.pump(const Duration(milliseconds: 300));
      expect(skyFinder, findsOneWidget);
      {
        final state = tester.state<CosmosSkyState>(skyFinder);
        expect(state.debugLineReveal, closeTo(1.0, 1e-6));
        expect(state.debugHighlightBlend, closeTo(1.0, 1e-6));
      }
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'cosmosHeroFlightShuttle preserves parallaxShift with liveBridge and uses ClipRect',
    (tester) async {
      final animation = AnimationController(
        vsync: tester,
        duration: const Duration(milliseconds: 300),
      );
      addTearDown(animation.dispose);
      final shift = ValueNotifier<double>(42.0);
      addTearDown(shift.dispose);
      final map = CosmosMap.decode(_signal(count: 16), interactive: true);
      final focusNode = FocusNode();
      addTearDown(focusNode.dispose);

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: Stack(
            children: [
              Hero(
                tag: kCosmosHeroTag,
                child: CosmosHeroSurface(
                  data: CosmosPreviewData.fromMap(map),
                  ink: Colors.white,
                  accent: Colors.blue,
                  pose: kCosmosPreviewPose,
                  parallaxShift: shift,
                ),
              ),
              Hero(
                tag: 'stage_bridge_holder',
                child: CosmosSkyHeroBridge(
                  buildFlightSky: ({
                    required CosmosCameraPose flightPose,
                    required double highlightBlend,
                    required double lineReveal,
                    required double overlayOpacity,
                    required double railWidth,
                    required double parallaxShift,
                  }) => CosmosSky(
                    map: map,
                    lens: CosmosLens.semantic,
                    selected: 0,
                    nearby: const [],
                    stops: const [],
                    stop: 0,
                    label: 'test',
                    title: 'test',
                    hoverTitle: (_) async => null,
                    onSelect: (_) {},
                    onSelectStop: (_) {},
                    onMove: (_) {},
                    onActivate: null,
                    focusNode: focusNode,
                    flightPose: flightPose,
                    highlightBlend: highlightBlend,
                    lineReveal: lineReveal,
                    overlayOpacity: overlayOpacity,
                    railWidthOverride: railWidth,
                    parallaxShift: parallaxShift,
                  ),
                  poseResolver: () => kCosmosStagePose,
                  railWidth: 48.0,
                  lineRevealResolver: () => 1.0,
                  overlayOpacityResolver: () => 1.0,
                  highlightBlendResolver: () => 1.0,
                  theme: FluentThemeData.dark(),
                  textDirection: TextDirection.ltr,
                  child: const SizedBox.shrink(),
                ),
              ),
            ],
          ),
        ),
      );

      final fromHeroContext = tester.element(find.byType(Hero).first);
      final toHeroContext = tester.element(find.byType(Hero).last);

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: Builder(
            builder: (context) => cosmosHeroFlightShuttle(
              context,
              animation,
              HeroFlightDirection.push,
              fromHeroContext,
              toHeroContext,
            ),
          ),
        ),
      );

      final animatedBuilder = tester.widget<AnimatedBuilder>(
        find.byType(AnimatedBuilder).last,
      );
      final builtAtZero = animatedBuilder.builder(
        tester.element(find.byType(AnimatedBuilder).last),
        null,
      );
      expect(builtAtZero, isA<ClipRect>());
      expect(builtAtZero, isNot(isA<ClipRRect>()));
      expect(debugCosmosShuttleParallaxShift(builtAtZero), closeTo(42.0, 1e-6));
      expect(debugCosmosShuttleHighlightBlend(builtAtZero), closeTo(0.0, 1e-6));
    },
  );

  testWidgets(
    'CosmosIdentity, CosmosControls, and CosmosSidebar stay at opacity 0.0 during Hero pop',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final controller = AnimationController(
        vsync: const TestVSync(),
        duration: HistoryMetro.cosmosPushDuration,
        reverseDuration: HistoryMetro.cosmosPopDuration,
      );
      var routeOwnsController = false;
      addTearDown(() {
        if (!routeOwnsController) {
          controller.dispose();
        }
      });

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              onGenerateRoute: (settings) {
                routeOwnsController = true;
                return _ControlledRoute<void>(
                  settings: settings,
                  controlledAnimation: controller,
                  builder: (_) => HistoryCosmosPage(
                    library: library,
                    isHeroTransition: true,
                  ),
                );
              },
            ),
          ),
        ),
      );

      double ancestorOpacity(Finder finder) {
        final opacityFinder = find.ancestor(
          of: finder.first,
          matching: find.byType(Opacity),
        );
        return tester.widget<Opacity>(opacityFinder.first).opacity;
      }

      // Push to completed and let the entrance reveal settle at 1.0.
      controller.value = 1.0;
      await tester.pump();
      await tester.pumpAndSettle();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosSidebar)), 1.0);

      // Start Hero pop (AnimationStatus.reverse) and verify zero peek-out.
      unawaited(controller.reverse(from: 1.0));
      for (final t in [0.9, 0.75, 0.5]) {
        controller.value = t;
        await tester.pump();
        expect(
          ancestorOpacity(find.byType(CosmosIdentity)),
          0.0,
          reason: 'CosmosIdentity peeked out during Hero pop at t=$t',
        );
        expect(
          ancestorOpacity(find.byType(CosmosControls)),
          0.0,
          reason: 'CosmosControls peeked out during Hero pop at t=$t',
        );
        expect(
          ancestorOpacity(find.byType(CosmosSidebar)),
          0.0,
          reason: 'CosmosSidebar peeked out during Hero pop at t=$t',
        );
      }

      // Verify dismissed state (t = 0.0) also stays at 0.0.
      controller.value = 0.0;
      await tester.pump();
      expect(
        ancestorOpacity(find.byType(CosmosIdentity)),
        0.0,
        reason: 'CosmosIdentity peeked out at dismissed state',
      );
      expect(
        ancestorOpacity(find.byType(CosmosControls)),
        0.0,
        reason: 'CosmosControls peeked out at dismissed state',
      );
      expect(
        ancestorOpacity(find.byType(CosmosSidebar)),
        0.0,
        reason: 'CosmosSidebar peeked out at dismissed state',
      );

      // Interrupt pop by pushing back in while t > 0.62 (0.85 -> forward).
      // Identity, controls, and sidebar must remain 0.0 during forward and
      // smoothly return to 1.0 after completed settles.
      controller.value = 1.0;
      await tester.pump();
      await tester.pumpAndSettle();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosSidebar)), 1.0);

      unawaited(controller.reverse(from: 1.0));
      controller.value = 0.85;
      await tester.pump();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 0.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 0.0);
      expect(ancestorOpacity(find.byType(CosmosSidebar)), 0.0);

      unawaited(controller.forward(from: 0.85));
      await tester.pump();
      expect(
        ancestorOpacity(find.byType(CosmosIdentity)),
        0.0,
        reason: 'CosmosIdentity snapped on pop-interrupted-by-push at t=0.85',
      );
      expect(
        ancestorOpacity(find.byType(CosmosControls)),
        0.0,
        reason: 'CosmosControls snapped on pop-interrupted-by-push at t=0.85',
      );
      expect(
        ancestorOpacity(find.byType(CosmosSidebar)),
        0.0,
        reason: 'CosmosSidebar snapped on pop-interrupted-by-push at t=0.85',
      );

      controller.value = 0.95;
      await tester.pump();
      expect(
        ancestorOpacity(find.byType(CosmosIdentity)),
        0.0,
        reason: 'CosmosIdentity snapped during forward recovery at t=0.95',
      );
      expect(
        ancestorOpacity(find.byType(CosmosControls)),
        0.0,
        reason: 'CosmosControls snapped during forward recovery at t=0.95',
      );
      expect(
        ancestorOpacity(find.byType(CosmosSidebar)),
        0.0,
        reason: 'CosmosSidebar snapped during forward recovery at t=0.95',
      );

      unawaited(controller.forward(from: 0.95));
      await tester.pumpAndSettle();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 1.0);
      expect(ancestorOpacity(find.byType(CosmosSidebar)), 1.0);

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'CosmosIdentity, CosmosControls, and CosmosSidebar stay at 0.0 when push is interrupted by pop',
    (tester) async {
      final library = _Library();
      final history = HistoryScopeProvider(initialScope: _scope);
      final today = history.todayLocalDate;
      final response = await library.map(_scope, today, 0);
      final fullMap = await CosmosMap.fromSignal(response);
      history.cacheCosmosPreview(_scope, today, response);
      history.cacheCosmosMap(_scope, today, fullMap);

      final controller = AnimationController(
        vsync: const TestVSync(),
        duration: HistoryMetro.cosmosPushDuration,
        reverseDuration: HistoryMetro.cosmosPopDuration,
      );
      var routeOwnsController = false;
      addTearDown(() {
        if (!routeOwnsController) {
          controller.dispose();
        }
      });

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      final screen = ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      );
      final responsive = ResponsiveProvider(screen, () async => null);
      addTearDown(() {
        history.dispose();
        responsive.dispose();
        screen.dispose();
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: screen),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: history),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Navigator(
              onGenerateRoute: (settings) {
                routeOwnsController = true;
                return _ControlledRoute<void>(
                  settings: settings,
                  controlledAnimation: controller,
                  builder: (_) => HistoryCosmosPage(
                    library: library,
                    isHeroTransition: true,
                  ),
                );
              },
            ),
          ),
        ),
      );

      double ancestorOpacity(Finder finder) {
        final opacityFinder = find.ancestor(
          of: finder.first,
          matching: find.byType(Opacity),
        );
        return tester.widget<Opacity>(opacityFinder.first).opacity;
      }

      // Push partway (_hasEntered remains false), then interrupt with pop.
      unawaited(controller.forward(from: 0.0));
      controller.value = 0.5;
      await tester.pump();
      expect(ancestorOpacity(find.byType(CosmosIdentity)), 0.0);
      expect(ancestorOpacity(find.byType(CosmosControls)), 0.0);
      expect(ancestorOpacity(find.byType(CosmosSidebar)), 0.0);

      unawaited(controller.reverse(from: 0.5));
      for (final t in [0.4, 0.2, 0.0]) {
        controller.value = t;
        await tester.pump();
        expect(
          ancestorOpacity(find.byType(CosmosIdentity)),
          0.0,
          reason: 'CosmosIdentity peeked out during interrupted push at t=$t',
        );
        expect(
          ancestorOpacity(find.byType(CosmosControls)),
          0.0,
          reason: 'CosmosControls peeked out during interrupted push at t=$t',
        );
        expect(
          ancestorOpacity(find.byType(CosmosSidebar)),
          0.0,
          reason: 'CosmosSidebar peeked out during interrupted push at t=$t',
        );
      }

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'unanalyzed stops are kept in the panel, dimmed with tooltip, and skipped by navigation',
    (tester) async {
      final signal = _signal(count: 5);
      final bytes = ByteData.sublistView(signal.packedSoa20b as Uint8List);
      // Mark tracks 1, 3, 5 as unanalyzed (flags bit 1 set, sector 255).
      for (final i in [0, 2, 4]) {
        bytes
          ..setUint8(i * 20 + 16, 255)
          ..setUint8(i * 20 + 17, 2);
      }
      final map = CosmosMap.decode(signal);
      final library = _UnanalyzedRouteLibrary();
      final controller = _controller(library, map: map);
      controller.sidebar.openPanel(CosmosSidebarMode.routes);
      await controller.loadPanel();
      await controller.openPath('1', preview: true);

      expect(controller.stops.length, 5);
      expect(controller.analyzedStopIndices, [1, 3]);
      // Start lands on first analyzed stop (index 1, track 2).
      expect(controller.stop, 1);
      expect(controller.hasPreviousStop, isFalse);
      expect(controller.hasNextStop, isTrue);

      // Selecting an unanalyzed stop is ignored.
      controller.selectStop(0);
      expect(controller.stop, 1);
      controller.selectStop(2);
      expect(controller.stop, 1);

      // Stepping forward skips unanalyzed index 2 and lands on index 3.
      controller.move(1);
      expect(controller.stop, 3);
      expect(controller.hasPreviousStop, isTrue);
      expect(controller.hasNextStop, isFalse);

      // Stepping back skips unanalyzed index 2 and returns to index 1.
      controller.move(-1);
      expect(controller.stop, 1);

      // Verify panel renders unanalyzed rows with tooltip and without HistoryAction.
      await _page(
        tester,
        library: library,
        child: SizedBox(
          width: 480,
          height: 600,
          child: CosmosPanel(
            controller: controller,
            overlay: false,
            drillDown: false,
          ),
        ),
      );
      await tester.pump();
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is Tooltip &&
              w.message ==
                  'Analyze your library to unlock sound lenses and trait filters.',
        ),
        findsNWidgets(3),
      );
    },
  );

  testWidgets(
    'unanalyzed months remain in monthStops and panel, but are unclickable and excluded from curve navigation',
    (tester) async {
      final library = _MixedMonthsLibrary();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);

      expect(controller.monthStops.length, 3);
      expect(controller.stops.length, 3);
      expect(controller.isMonthAnalyzed(0), isFalse);
      expect(controller.isMonthAnalyzed(1), isTrue);
      expect(controller.isMonthAnalyzed(2), isFalse);
      expect(controller.stop, 1);
      expect(controller.hasPreviousStop, isFalse);
      expect(controller.hasNextStop, isFalse);

      // Trying to select an unanalyzed month does nothing.
      controller.selectMonth(0);
      expect(controller.stop, 1);
      controller.selectMonth(2);
      expect(controller.stop, 1);

      // When all months are unanalyzed, stop is -1 and nav is disabled.
      library.allUnanalyzed = true;
      await controller.openPath('months', preview: true);
      expect(controller.stops.length, 3);
      expect(controller.stop, -1);
      expect(controller.hasPreviousStop, isFalse);
      expect(controller.hasNextStop, isFalse);

      // Render panel and verify tooltip + non-interactive HistoryStatTile.
      library.allUnanalyzed = false;
      await controller.openPath('months', preview: true);
      await _page(
        tester,
        library: library,
        child: SizedBox(
          width: 480,
          height: 600,
          child: CosmosPanel(
            controller: controller,
            overlay: false,
            drillDown: false,
          ),
        ),
      );
      await tester.pump();
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is Tooltip &&
              w.message ==
                  'Analyze your library to unlock sound lenses and trait filters.',
        ),
        findsNWidgets(2),
      );
    },
  );

  test(
    'monthly lens switch fetches map and months concurrently and commits atomically',
    () async {
      final library = _Library();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);
      expect(controller.lens, CosmosLens.semantic);
      expect(controller.stops.first.month!.y, 0.0);

      final map1 = Completer<CosmosInitResponse>();
      final months1 = Completer<List<CosmosMonthlyStop>>();
      library.pending[1] = map1;
      library.pendingMonths = months1;
      final monthsBefore = library.monthDates.length;

      var notifies = 0;
      CosmosLens? observedLens;
      double? observedMonthY;
      controller.addListener(() {
        notifies++;
        observedLens = controller.lens;
        observedMonthY = controller.stops.firstOrNull?.month?.y;
      });

      final switchFuture = controller.changeLens(CosmosLens.instruments);
      await pumpEventQueue(times: 4);

      // Both requests should be in flight concurrently before either completes.
      expect(library.calls, [1]);
      expect(library.monthDates.length, monthsBefore + 1);
      // Map completing first must NOT update lens or month stops early.
      map1.complete(_signal(lens: 1));
      await pumpEventQueue(times: 4);
      expect(controller.lens, CosmosLens.semantic);
      expect(controller.stops.first.month!.y, 0.0);

      // Completing months commits map, lens, and monthly stops together.
      notifies = 0;
      months1.complete([
        for (var i = 1; i <= 3; i++)
          CosmosMonthlyStop(
            yearMonth: '2026-0$i',
            plays: 60 * i,
            fileId: i + 1,
            x: i * .2,
            y: .1,
            z: 0,
          ),
      ]);
      await switchFuture;
      expect(notifies, greaterThanOrEqualTo(1));
      expect(observedLens, CosmosLens.instruments);
      expect(observedMonthY, .1);
      expect(controller.lens, CosmosLens.instruments);
      expect(controller.stops.first.month!.y, .1);
    },
  );

  testWidgets(
    'CosmosSky semantics count only analyzed stops and omit counter when none are analyzed',
    (tester) async {
      final signal = _signal(count: 5);
      final bytes = ByteData.sublistView(signal.packedSoa20b as Uint8List);
      for (final i in [0, 2, 4]) {
        bytes
          ..setUint8(i * 20 + 16, 255)
          ..setUint8(i * 20 + 17, 2);
      }
      final map = CosmosMap.decode(signal);
      final stops = [for (var i = 1; i <= 5; i++) CosmosStop(i)];
      final focus = FocusNode();
      addTearDown(focus.dispose);

      Widget skyWith(int stop, List<CosmosStop> list) => FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: CosmosSky(
          map: map,
          lens: CosmosLens.semantic,
          selected: 1,
          nearby: const [],
          stops: list,
          stop: stop,
          label: 'Route',
          title: 'Track',
          hoverTitle: (_) async => null,
          onSelect: (_) {},
          onSelectStop: (_) {},
          onMove: (_) {},
          onActivate: null,
          focusNode: focus,
        ),
      );

      final sem = tester.ensureSemantics();

      // First analyzed stop (index 1 of [U, A, U, B, U]) -> 1 / 2, forward only.
      await tester.pumpWidget(skyWith(1, stops));
      var node = tester.getSemantics(find.bySemanticsLabel('Track map'));
      expect(node.value, 'Route, 1 / 2');
      expect(node.decreasedValue, isEmpty);
      expect(node.increasedValue, '2 / 2');

      // Last analyzed stop (index 3) -> 2 / 2, back only.
      await tester.pumpWidget(skyWith(3, stops));
      node = tester.getSemantics(find.bySemanticsLabel('Track map'));
      expect(node.value, 'Route, 2 / 2');
      expect(node.decreasedValue, '1 / 2');
      expect(node.increasedValue, isEmpty);

      // All stops unanalyzed (stop = -1) -> counter omitted, nav disabled.
      final allUnanalyzed = [stops[0], stops[2], stops[4]];
      await tester.pumpWidget(skyWith(-1, allUnanalyzed));
      node = tester.getSemantics(find.bySemanticsLabel('Track map'));
      expect(node.value, 'Route');
      expect(node.decreasedValue, isEmpty);
      expect(node.increasedValue, isEmpty);

      sem.dispose();
    },
  );

  test(
    'switching away from months while monthly lens reload is in flight preserves new path loading state',
    () async {
      final library = _Library();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);

      final map1 = Completer<CosmosInitResponse>();
      final months1 = Completer<List<CosmosMonthlyStop>>();
      library.pending[1] = map1;
      library.pendingMonths = months1;

      final switchFuture = controller.changeLens(CosmosLens.instruments);
      await pumpEventQueue(times: 4);

      // Switch to routes while the monthly lens reload is still in flight.
      final pendingRoute = library.pendingRoute = Completer();
      controller.sidebar.openPanel(CosmosSidebarMode.routes);
      final routeFuture = controller.openPath('25', preview: true);
      await pumpEventQueue(times: 4);
      expect(controller.loadingPanel, isTrue);
      expect(controller.pathId, '25');

      // Failing the stale monthly lens reload must NOT clear routes' loadingPanel.
      map1.completeError(StateError('stale map error'));
      months1.completeError(StateError('stale months error'));
      await switchFuture;
      expect(controller.pathId, '25');
      expect(controller.loadingPanel, isTrue);

      pendingRoute.complete(PlaylistOccurrencePage([_track(4)], null));
      await routeFuture;
      expect(controller.loadingPanel, isFalse);
      expect(controller.pathId, '25');
    },
  );

  test(
    'earlier in-flight openPath(months) cannot overwrite a newer monthly lens reload',
    () async {
      final library = _Library();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);

      // Start an earlier openPath('months') that hangs.
      final oldOpen = Completer<List<CosmosMonthlyStop>>();
      library.pendingMonths = oldOpen;
      final oldOpenFuture = controller.openPath('months', preview: true);
      await pumpEventQueue(times: 4);

      // Start a newer monthly lens reload that completes immediately.
      final newMonths = Completer<List<CosmosMonthlyStop>>();
      library.pendingMonths = newMonths;
      final lensFuture = controller.changeLens(CosmosLens.instruments);
      await pumpEventQueue(times: 4);
      newMonths.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-02',
          plays: 120,
          fileId: 3,
          x: .4,
          y: .9,
          z: 0,
        ),
      ]);
      await lensFuture;
      expect(controller.stops.single.month!.y, .9);

      // Now complete the stale earlier openPath('months') with different data.
      oldOpen.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-01',
          plays: 10,
          fileId: 2,
          x: .1,
          y: -.5,
          z: 0,
        ),
      ]);
      await oldOpenFuture;
      expect(controller.stops.single.month!.yearMonth, '2026-02');
      expect(controller.stops.single.month!.y, .9);
    },
  );

  test(
    'cancelling an in-flight monthly lens reload resets loadingPanel immediately and stays idle',
    () async {
      final library = _Library();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);
      expect(controller.loadingPanel, isFalse);

      final pendingMap = Completer<CosmosInitResponse>();
      final pendingMonths = Completer<List<CosmosMonthlyStop>>();
      library.pending[1] = pendingMap;
      library.pendingMonths = pendingMonths;

      final reloadFuture = controller.changeLens(CosmosLens.instruments);
      await pumpEventQueue(times: 4);
      expect(controller.pendingLens, CosmosLens.instruments);
      expect(controller.loadingPanel, isTrue);

      // Cancel by switching back to the active lens while both requests hang.
      await controller.changeLens(CosmosLens.semantic);
      expect(controller.pendingLens, isNull);
      expect(controller.loadingPanel, isFalse);

      // Settling the cancelled futures must not flip loadingPanel or mutate stops.
      pendingMap.complete(_signal(count: 10));
      pendingMonths.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-09',
          plays: 99,
          fileId: 3,
          x: .2,
          y: .8,
          z: 0,
        ),
      ]);
      await reloadFuture;
      expect(controller.lens, CosmosLens.semantic);
      expect(controller.loadingPanel, isFalse);
      expect(
        controller.stops.any((stop) => stop.month?.yearMonth == '2026-09'),
        isFalse,
      );
    },
  );

  test(
    'concurrent openPath(months) during changeLens still notifies and syncs stops to the new lens',
    () async {
      final library = _Library();
      final controller = _controller(library);
      controller.sidebar.openPanel(CosmosSidebarMode.journeys);
      await controller.openPath('months', preview: true);

      final pendingMap = Completer<CosmosInitResponse>();
      final initialLensMonths = Completer<List<CosmosMonthlyStop>>();
      library.pending[1] = pendingMap;
      library.pendingMonths = initialLensMonths;

      final lensFuture = controller.changeLens(CosmosLens.instruments);
      await pumpEventQueue(times: 4);
      expect(controller.loadingPanel, isTrue);

      // Trigger a concurrent openPath('months') so _route advances (sameMonthRoute == false).
      final concurrentMonths = Completer<List<CosmosMonthlyStop>>();
      library.pendingMonths = concurrentMonths;
      final concurrentOpenFuture = controller.openPath(
        'months',
        preserveStep: true,
        preview: true,
      );
      await pumpEventQueue(times: 4);
      concurrentMonths.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-01',
          plays: 15,
          fileId: 2,
          x: .1,
          y: .1,
          z: 0,
        ),
      ]);
      await concurrentOpenFuture;
      expect(controller.stops.single.month!.yearMonth, '2026-01');
      expect(controller.stops.single.month!.y, .1);

      // Now complete the lens reload with a different months payload for the new lens.
      final resyncMonths = Completer<List<CosmosMonthlyStop>>();
      library.pendingMonths = resyncMonths;
      var notifications = 0;
      void onNotify() => notifications++;
      controller.addListener(onNotify);

      pendingMap.complete(_signal(count: 10));
      initialLensMonths.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-02',
          plays: 40,
          fileId: 3,
          x: .3,
          y: .5,
          z: 0,
        ),
      ]);
      await pumpEventQueue(times: 4);
      expect(controller.lens, CosmosLens.instruments);
      expect(notifications, greaterThan(0));

      resyncMonths.complete([
        CosmosMonthlyStop(
          yearMonth: '2026-02',
          plays: 120,
          fileId: 3,
          x: .4,
          y: .9,
          z: 0,
        ),
      ]);
      await lensFuture;
      controller.removeListener(onNotify);

      expect(controller.loadingPanel, isFalse);
      expect(controller.lens, CosmosLens.instruments);
      expect(controller.stops.single.month!.yearMonth, '2026-02');
      expect(controller.stops.single.month!.y, .9);
    },
  );
}

class _UnanalyzedRouteLibrary extends _Library {
  @override
  Future<PlaylistOccurrencePage> occurrences(
    int id,
    PlaylistOccurrenceCursor? cursor,
  ) async => PlaylistOccurrencePage([
    for (var i = 1; i <= 5; i++) _track(i),
  ], null);
}

class _MixedMonthsLibrary extends _Library {
  bool allUnanalyzed = false;

  @override
  Future<List<CosmosMonthlyStop>> months(
    HistoryPeriodScope scope,
    String today,
    int lens,
  ) async {
    return [
      for (var i = 1; i <= 3; i++)
        CosmosMonthlyStop(
          yearMonth: '2026-0$i',
          plays: 10 * i,
          fileId: i + 1,
          x: !allUnanalyzed && i == 2 ? .4 : double.nan,
          y: !allUnanalyzed && i == 2 ? lens * .1 : double.nan,
          z: !allUnanalyzed && i == 2 ? 0 : double.nan,
        ),
    ];
  }
}

class _GatedNearbyLibrary extends _Library {
  _GatedNearbyLibrary(this.gate);
  final Completer<void> gate;

  @override
  Future<List<int>> nearby(
    int seedFileId,
    List<CosmosSteerWeight> weights,
  ) async {
    await gate.future;
    return super.nearby(seedFileId, weights);
  }
}

class _DelayedMetadataLibrary extends _Library {
  _DelayedMetadataLibrary({this.delayMs = 0});
  final int delayMs;

  @override
  Future<List<InternalMediaFile>> tracks(List<int> ids) async {
    if (delayMs > 0) {
      await Future<void>.delayed(Duration(milliseconds: delayMs));
    }
    return super.tracks(ids);
  }
}

class _DelayedMapLibrary extends _Library {
  _DelayedMapLibrary({this.delayMs = 0});
  final int delayMs;

  @override
  Future<CosmosInitResponse> map(
    HistoryPeriodScope scope,
    String today,
    int lens, {
    bool previewOnly = false,
  }) async {
    if (delayMs > 0 && !previewOnly) {
      await Future<void>.delayed(Duration(milliseconds: delayMs));
    }
    return super.map(scope, today, lens, previewOnly: previewOnly);
  }
}

class _DiscontinuityLibrary extends _Library {
  @override
  Future<List<int>> nearby(
    int seedFileId,
    List<CosmosSteerWeight> weights,
  ) async {
    seeds.add(seedFileId);
    if (pendingNeighbors[seedFileId] case final pending?) return pending.future;
    return [180, 181, 182, 183, 184];
  }
}

class _ShiftedMonthsLibrary extends _Library {
  bool shifted = false;

  @override
  Future<List<CosmosMonthlyStop>> months(
    HistoryPeriodScope scope,
    String today,
    int lens,
  ) async {
    if (failMonths) throw StateError('months unavailable');
    if (!shifted) return super.months(scope, today, lens);
    return [
      CosmosMonthlyStop(
        yearMonth: '2026-02',
        plays: 120,
        fileId: 3,
        x: .4,
        y: lens * .1,
        z: 0,
      ),
      CosmosMonthlyStop(
        yearMonth: '2026-03',
        plays: 180,
        fileId: 4,
        x: .6,
        y: lens * .1,
        z: 0,
      ),
    ];
  }
}

class _ControlledRoute<T> extends PageRoute<T> {
  _ControlledRoute({
    required this.controlledAnimation,
    required this.builder,
    super.settings,
  });

  final AnimationController controlledAnimation;
  final WidgetBuilder builder;

  @override
  AnimationController createAnimationController() => controlledAnimation;

  @override
  Color? get barrierColor => null;

  @override
  String? get barrierLabel => null;

  @override
  bool get maintainState => true;

  @override
  Duration get transitionDuration => controlledAnimation.duration ?? Duration.zero;

  @override
  Widget buildPage(
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
  ) => builder(context);
}
