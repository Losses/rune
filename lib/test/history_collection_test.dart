import 'dart:async';
import 'dart:ui' show SemanticsAction;

import 'package:clock/clock.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app;
import '../providers/history_scope.dart';
import '../providers/responsive_providers.dart';
import '../providers/router_path.dart';
import '../screens/history/collection/history_artwork.dart';
import '../screens/history/collection/history_entity_statistics.dart';
import '../screens/history/collection/history_picker.dart';
import '../screens/history/collection/history_rankings.dart';
import '../screens/history/collection/history_timeline_day.dart';
import '../screens/history/collection/history_timeline_view.dart';
import '../screens/history/details/history_detail_state.dart';
import '../screens/history/details/history_detail_widgets.dart';
import '../screens/history/history_entity.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/history_timeline.dart';
import '../screens/history/history_top_charts.dart';
import '../screens/history/widgets/history_charts.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../utils/api/history/history_artwork.dart';
import '../utils/dialogs/show_history_period_dialog.dart';
import '../utils/router/history.dart';
import '../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

const _year = HistoryPeriodScopeYear(year: 2026);
const _artist = HistoryEntityParameter(
  kind: HistoryEntityKindSignal.artist,
  key: 'artist:cosmos',
  displayName: 'Boards of Canada',
  rank: 3,
  rankScope: _year,
);

class _Scope extends HistoryScopeProvider {
  _Scope() : super(initialScope: _year);

  @override
  String get todayLocalDate => '2026-08-11';

  static const counts = HistoryJumpListResponse(
    years: [
      HistoryJumpListYear(
        year: 2026,
        months: [2, 4],
        plays: 12,
        listenedMs: 124000,
        monthPlays: [0, 7, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0],
      ),
      HistoryJumpListYear(
        year: 2025,
        months: [1, 12],
        plays: 16,
        listenedMs: 542000,
        monthPlays: [11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5],
      ),
    ],
    totalPlays: 28,
    thisWeekPlays: 3,
  );

  @override
  HistoryJumpListResponse get jumpList => counts;

  @override
  Future<HistoryJumpListResponse?> ensureJumpListLoaded({
    bool force = false,
  }) async => jumpList;
}

Future<HistoryTimelineResponse> _timeline({int? year}) async {
  final y = year ?? 2026;
  return HistoryTimelineResponse(
    year: y,
    availableYears: const [2026, 2025],
    days: [
      for (final day in [1, 2, 7, 9, 19, 26])
        HistoryTimelineDayEntry(
          localDate: formatLocalDate(DateTime.utc(y, 2, day)),
          plays: day == 2 || day == 7 ? 8 : 3,
          listenedMs: day == 7
              ? const Duration(
                  hours: 1,
                  minutes: 14,
                  seconds: 45,
                ).inMilliseconds
              : 481000,
          topAlbumUuid: 'album:$day',
          topAlbumTitle: 'Album $day',
          topTrackKey: 'track:$day',
          topTrackTitle: 'Track $day',
          topTrackArtist: 'Artist $day',
        ),
      HistoryTimelineDayEntry(
        localDate: '$y-04-12',
        plays: 5,
        listenedMs: 481000,
        topAlbumTitle: 'Isolated: artist without ID',
      ),
    ],
  );
}

Future<HistoryTimelineResponse> _fullYear({int? year}) async {
  final y = year ?? 2026;
  return HistoryTimelineResponse(
    year: y,
    availableYears: const [2026, 2025],
    days: [
      for (
        var day = DateTime.utc(y);
        day.year == y;
        day = day.add(const Duration(days: 1))
      )
        HistoryTimelineDayEntry(
          localDate: formatLocalDate(day),
          plays: 1,
          listenedMs: 120000,
          topAlbumTitle: 'Album ${formatLocalDate(day)}',
        ),
    ],
  );
}

Future<HistoryEntityFlyoutResponse> _entity(
  HistoryEntityRefSignal entity,
  HistoryPeriodScope scope, {
  String? todayLocalDate,
}) async {
  return HistoryEntityFlyoutResponse(
    entity: entity,
    displayName: entity.kind == HistoryEntityKindSignal.artist
        ? _artist.displayName
        : '1969',
    plays: 3,
    listenedMs: 280000,
    completedPlays: 1,
    skippedPlays: 1,
    firstPlayedDate: '2026-02-02',
    lastPlayedDate: '2026-02-04',
    playStrip: [
      for (int i = 0; i < 3; i++)
        HistoryPlayStripBin(
          binIndex: i,
          startDate: '2026-02-0${i + 2}',
          endDate: '2026-02-0${i + 2}',
          plays: 1,
          listenedMs: 86000,
        ),
    ],
    topTracks: const [
      HistoryRelatedEntityItem(
        key: 'track:1',
        name: '1969',
        plays: 3,
        listenedMs: 280000,
      ),
    ],
    periodPlays: 12,
    previousPlays: 2,
    hourlyPlays: [for (int i = 0; i < 24; i++) i == 10 ? 3 : 0],
    sources: const [
      HistorySourceWordStat(
        context: HistoryPlaySourceContext.album,
        plays: 3,
        completedPlays: 1,
        completionRate: 1 / 3,
      ),
    ],
    artists: entity.kind == HistoryEntityKindSignal.artist
        ? const []
        : const [
            HistoryRelatedEntityItem(
              key: 'artist:1',
              name: 'Boards of Canada',
              plays: 3,
              listenedMs: 280000,
            ),
          ],
    albums: const [
      HistoryRelatedEntityItem(
        key: 'album:1',
        name: 'Geogaddi',
        plays: 3,
        listenedMs: 280000,
      ),
    ],
    individualPlays: [
      for (final (i, outcome) in HistoryPlayOutcome.values.indexed)
        HistoryEntityPlay(
          localDate: '2026-02-0${i + 2}',
          localHour: 10,
          title: '1969',
          listenedMs: [180000, 94000, 6000][i],
          durationMs: 180000,
          outcome: outcome,
        ),
    ],
  );
}

Future<HistoryDeepPageResponse> _charts(
  HistoryPeriodScope scope,
  HistoryDeepPageKind kind, {
  required String todayLocalDate,
}) async => const HistoryDeepPageResponse(
  payload: HistoryDeepPagePayloadTopCharts(
    value: HistoryTopChartsPayload(
      artists: [
        HistoryArtistChartEntry(
          artistKey: 'artist:1',
          name: 'An exceptionally long artist name',
          plays: 100,
          listenedMs: 310000,
          rank: 1,
          rankDelta: 2,
          isNewEver: false,
        ),
        HistoryArtistChartEntry(
          artistKey: 'artist:2',
          name: 'Beach House',
          plays: 23,
          listenedMs: 210000,
          rank: 2,
          rankDelta: -1,
          isNewEver: false,
        ),
      ],
      albums: [
        HistoryAlbumChartEntry(
          albumKey: 'album:1',
          title: 'Geogaddi',
          artist: 'Boards of Canada',
          plays: 4,
          listenedMs: 310000,
          rank: 1,
          isNewEver: true,
        ),
      ],
      tracks: [
        HistoryTrackChartEntry(
          trackKey: 'track:1',
          title: '1969',
          artist: 'Boards of Canada',
          album: 'Geogaddi',
          plays: 4,
          listenedMs: 310000,
          rank: 1,
          rankDelta: 2,
          isNewEver: false,
        ),
      ],
    ),
  ),
);

class _Harness {
  _Harness(
    this.tester, {
    Size size = const Size(1280, 800),
    this.scale = 1,
    this.timeline = _timeline,
    this.entity = _entity,
    HistoryScopeProvider? provider,
  }) : scope = provider ?? _Scope() {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = size;
    screen = ScreenSizeProvider.withWriter(
      null,
      (_) async {},
      persistenceEnabled: false,
    );
    responsive = ResponsiveProvider(screen, () async => null);
    addTearDown(() {
      scope.dispose();
      responsive.dispose();
      screen.dispose();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });
  }
  final WidgetTester tester;
  final double scale;
  final HistoryTimelineQuery timeline;
  final HistoryEntityQuery entity;
  late final ScreenSizeProvider screen;
  late final ResponsiveProvider responsive;
  final HistoryScopeProvider scope;

  Future<void> show(Widget page, {Object? arguments}) async {
    $router.update('/history', arguments);
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider.value(value: screen),
          ChangeNotifierProvider.value(value: responsive),
          ChangeNotifierProvider<HistoryScopeProvider>.value(value: scope),
          Provider<HistoryTimelineQuery>.value(value: timeline),
          Provider<HistoryDetailQuery>.value(value: _charts),
          Provider<HistoryEntityQuery>.value(value: entity),
        ],
        child: FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          locale: const Locale('en'),
          builder: (context, child) => MediaQuery(
            data: MediaQuery.of(
              context,
            ).copyWith(textScaler: TextScaler.linear(scale)),
            child: child!,
          ),
          home: page,
        ),
      ),
    );
    await tester.pumpAndSettle();
  }
}

void main() {
  setUpAll(() => app.cafeMode = false);
  tearDown(() {
    $history.reset('/library');
    $router.update('/library', null);
  });

  testWidgets(
    'short chart panorama stretches and returns once with the artist in place',
    (tester) async {
      // The trailing gutter leaves just 35 pixels of travel in this window.
      final harness = _Harness(tester, size: const Size(1721, 1081));
      await harness.show(
        const HistoryTopChartsPage(),
        arguments: HistoryEntityKindSignal.track,
      );
      final artist = find.text('An exceptionally long artist name');
      final strip = Scrollable.of(
        tester.element(artist),
        axis: Axis.horizontal,
      ).position;
      final end = strip.maxScrollExtent;
      expect(end, inExclusiveRange(0.0, 80.0));
      final start = tester.getTopLeft(artist).dx;
      const step = Duration(milliseconds: 8);
      var now = Duration.zero;
      for (final sign in [-1, 1]) {
        final pad = TestPointer(3, PointerDeviceKind.trackpad);
        final at = tester.getCenter(artist);
        final edge = sign < 0 ? end : 0.0;
        final stretch = <double>[];
        void record() => stretch.add((edge - strip.pixels) * sign);
        strip.addListener(record);
        await tester.sendEventToBinding(pad.panZoomStart(at, timeStamp: now));
        for (var i = 1; i <= 22; i++) {
          now += step;
          await tester.sendEventToBinding(
            pad.panZoomUpdate(
              at,
              pan: Offset(sign * i * 12.0, 0),
              timeStamp: now,
            ),
          );
          await tester.pump(step);
          expect(
            tester.getTopLeft(artist).dx,
            closeTo(start - strip.pixels, .001),
          );
        }
        final held = stretch.last;
        expect(held, inExclusiveRange(15.0, 60.0));
        final lastDrag = stretch.length - 1;
        now += step;
        await tester.sendEventToBinding(pad.panZoomEnd(timeStamp: now));
        await tester.pumpAndSettle(step);
        strip.removeListener(record);
        final peak = stretch.reduce((a, b) => a > b ? a : b);
        expect(peak - held, lessThan(3));
        final turn = stretch.indexOf(peak);
        expect(turn, greaterThanOrEqualTo(lastDrag));
        for (var i = 1; i < stretch.length; i++) {
          final delta = stretch[i] - stretch[i - 1];
          expect(i <= turn ? delta : -delta, greaterThanOrEqualTo(0));
        }
        expect(strip.pixels, edge);
        expect(tester.getTopLeft(artist).dx, closeTo(start - edge, .001));
      }
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'justified artist names leave full hit areas for small ranks and initials',
    (tester) async {
      const names = [
        'Northline',
        'Night and Day',
        'Harbour Signal',
        'Kings of Winter',
        'Radio Evergreen',
        'D',
        'Relay',
      ];
      final harness = _Harness(tester, size: const Size(1512, 900));
      await harness.show(
        Provider<HistoryDetailQuery>.value(
          value: (scope, kind, {required todayLocalDate}) async =>
              HistoryDeepPageResponse(
                payload: HistoryDeepPagePayloadTopCharts(
                  value: HistoryTopChartsPayload(
                    artists: [
                      for (final (i, name) in names.indexed)
                        HistoryArtistChartEntry(
                          artistKey: 'artist:$i',
                          name: name,
                          plays: 100 - i,
                          listenedMs: 90000,
                          rank: i + 1,
                          isNewEver: false,
                        ),
                    ],
                    albums: const [],
                    tracks: const [],
                  ),
                ),
              ),
          child: const HistoryTopChartsPage(),
        ),
        arguments: HistoryEntityKindSignal.artist,
      );
      final artists = find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label.startsWith('Rank '),
      );
      expect(artists, findsNWidgets(names.length));
      expect(
        find.descendant(of: artists, matching: find.byType(FittedBox)),
        findsWidgets,
      );
      final rects = <Rect>[];
      for (var i = 0; i < names.length; i++) {
        final rect = tester.getRect(artists.at(i));
        expect(rect.width, greaterThanOrEqualTo(48));
        expect(rect.height, greaterThanOrEqualTo(48));
        expect(rects.any(rect.overlaps), isFalse);
        rects.add(rect);
      }
      expect(tester.takeException(), isNull);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  test(
    'sleeves coalesce lookups, preserve entity kinds and bound batches',
    () async {
      final sizes = <int>[];
      final cache = HistoryArtworkCache(
        1,
        fetch: ({required entities, required coverArtUuids}) async {
          sizes.add(entities.length + coverArtUuids.length);
          return HistoryArtworkResponse(
            items: [
              for (final entity in entities)
                HistoryArtworkItem(
                  entity: entity,
                  path: '${entity.kind.name}/${entity.key}',
                ),
            ],
            coverPaths: {for (final key in coverArtUuids) key: 'cover/$key'},
          );
        },
      );
      final first = cache.resolve('one');
      expect(cache.resolve('one'), same(first));
      final results = await Future.wait([
        first,
        cache.resolve('one', kind: HistoryEntityKindSignal.track),
        cache.resolve('one', kind: HistoryEntityKindSignal.album),
        for (int i = 0; i < historyArtworkBatchSize; i++) cache.resolve('$i'),
      ]);
      expect(sizes, [historyArtworkBatchSize, 3]);
      expect(results.take(3), ['cover/one', 'track/one', 'album/one']);
      expect(cache.resolve('one'), same(first));
    },
  );

  test('sleeves retry failed batches without retaining a stale path', () async {
    var attempts = 0;
    final cache = HistoryArtworkCache(
      2,
      fetch: ({required entities, required coverArtUuids}) async {
        if (++attempts == 1) throw StateError('offline');
        return const HistoryArtworkResponse(
          items: [],
          coverPaths: {'one': 'cover/one'},
        );
      },
    );
    expect(await cache.resolve('one'), isNull);
    expect(await cache.resolve('one'), 'cover/one');
    expect(attempts, 2);
  });

  for (final viewport in const <Size>[
    Size(120, 600),
    Size(160, 600),
    Size(320, 100),
    Size(320, 600),
    Size(540, 280),
    Size(690, 520),
    Size(1280, 800),
  ]) {
    testWidgets('History collections adapt without overflow at $viewport', (
      tester,
    ) async {
      final harness = _Harness(
        tester,
        size: viewport,
        scale: viewport.width == 160 ? 2 : 1,
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-02-02'),
      );
      expect(find.byType(HistoryTimelineView), findsOneWidget);
      expect(tester.takeException(), isNull);
      await harness.show(
        const HistoryTopChartsPage(),
        arguments: HistoryEntityKindSignal.track,
      );
      expect(find.byType(HistoryAlbumWall), findsOneWidget);
      expect(find.byType(HistoryTrackRanking), findsOneWidget);
      expect(
        tester.widgetList<DetailPane>(find.byType(DetailPane)).first.title,
        'Tracks',
      );
      expect(tester.takeException(), isNull);
      await harness.show(const HistoryEntityPage(), arguments: _artist);
      expect(find.byType(HistoryEntityFigures), findsOneWidget);
      expect(find.byType(HistoryColumns), findsNWidgets(3));
      expect(tester.takeException(), isNull);
    });
  }

  for (final size in [const Size(1212, 800), const Size(390, 844)]) {
    testWidgets('Timeline keeps a stable scroll range across years at $size', (
      tester,
    ) async {
      final harness = _Harness(tester, size: size, timeline: _fullYear);
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-06-17'),
      );
      final list = tester.widget<ListView>(
        find.byKey(const ValueKey('history-months')),
      );
      final position = list.controller!.position;
      final end = position.maxScrollExtent;
      expect(end, greaterThan(position.viewportDimension));
      for (final fraction in [0.0, .5, 1.0, .2]) {
        position.jumpTo(end * fraction);
        await tester.pumpAndSettle();
        expect(position.maxScrollExtent, closeTo(end, .01));
        expect(position.pixels, closeTo(end * fraction, .01));
      }
    });
  }

  testWidgets(
    'Timeline centers a linked day and the labels scrub four times faster',
    (tester) async {
      final harness = _Harness(tester, timeline: _fullYear);
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-06-17'),
      );
      final day = find.byKey(const ValueKey('2026-06-17'));
      expect(tester.getCenter(day).dx, closeTo(640, 1));
      final scroll = tester
          .state<ScrollableState>(
            find.ancestor(of: day, matching: find.byType(Scrollable)).first,
          )
          .position;
      final old = scroll.pixels;
      final month = find.text('Jun').hitTestable();
      expect(month, findsOneWidget);
      await tester.drag(month, const Offset(-40, 0), touchSlopX: 4);
      await tester.pumpAndSettle();
      expect(scroll.pixels - old, closeTo(160, 1));
      expect(find.byType(HistoryPicker), findsNothing);
    },
  );

  testWidgets(
    'A timeline cover opens its album and the date opens the exact calendar day',
    (tester) async {
      final requests = <String>[];
      final harness = _Harness(
        tester,
        entity: (ref, scope, {todayLocalDate}) {
          requests.add(ref.key);
          return _entity(ref, scope, todayLocalDate: todayLocalDate);
        },
      );
      HistoryCalendarParameter? selected;
      await harness.show(
        Navigator(
          key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
          onGenerateRoute: (settings) {
            if (settings.name == historyCalendarRoute) {
              selected = extractHistoryRouteParameter<HistoryCalendarParameter>(
                settings.arguments,
              );
            }
            return FluentPageRoute<void>(
              settings: settings,
              builder: (_) => settings.name == historyCalendarRoute
                  ? const SizedBox.shrink()
                  : const HistoryTimelinePage(),
            );
          },
        ),
        arguments: const HistoryTimelineParameter(focusDate: '2026-02-02'),
      );
      final day = find.byKey(const ValueKey('2026-02-02'));
      final rect = tester.getRect(day);
      await tester.tapAt(rect.topRight + const Offset(-8, 8));
      await tester.pumpAndSettle();
      expect(requests, ['album:2']);
      expect(find.byType(HistoryEntityPage), findsOneWidget);
      expect(find.byType(HistoryTimelinePage), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.byType(HistoryEntityPage), findsNothing);
      await tester.tapAt(rect.bottomLeft + const Offset(8, -8));
      await tester.pumpAndSettle();
      expect(selected?.selectedDate, '2026-02-02');
      expect(requests, ['album:2']);
    },
  );

  testWidgets(
    'Timeline uses a single tab stop per month and exposes all day actions',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-02-02'),
      );
      final grid = find.byType(HistoryTimelineGrid);
      expect(grid, findsWidgets);
      final active = find.byWidgetPredicate(
        (w) =>
            w is HistoryAction &&
            w.label.contains('Album 2, Most plays this month'),
      );
      expect(active, findsOneWidget);
      expect(
        tester
            .getSemantics(find.ancestor(of: active, matching: grid).first)
            .getSemanticsData()
            .hint,
        contains('Shift+Arrow'),
      );
      final action = tester.widget<HistoryAction>(active);
      expect(action.selected, isTrue);
      expect(action.focusNode!.skipTraversal, isFalse);
      expect(
        tester.getSemantics(active).getSemanticsData().label,
        contains('8 plays'),
      );
      action.focusNode!.requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      final next = tester.widget<HistoryAction>(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.endsWith('Album 7'),
        ),
      );
      expect(next.focusNode!.hasFocus, isTrue);
      // Keep seconds for short listens, and match the calendar when only
      // hours and minutes are displayed.
      expect(action.label, contains('8 minutes 1 second'));
      expect(next.label, contains('1 hour 15 minutes'));
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.byType(HistoryPicker), findsOneWidget);
      final summary = find.text('8 plays · 1h 15m');
      expect(summary, findsOneWidget);
      expect(
        tester.getSemantics(summary).getSemanticsData().label,
        contains('1 hour 15 minutes'),
      );
      expect(find.text('Track 7'), findsOneWidget);
      expect(find.text('Album 7'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.byType(HistoryPicker), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  for (final size in [const Size(1280, 800), const Size(120, 540)]) {
    testWidgets(
      'visible timeline days update without replacing the focused date at $size',
      (tester) async {
        final changes = StreamController<String>.broadcast(sync: true);
        addTearDown(changes.close);
        var plays = 8;
        final harness = _Harness(
          tester,
          size: size,
          provider: HistoryScopeProvider(
            initialLibraryRecordId: 'a',
            initialScope: _year,
            historyChanges: changes.stream,
          ),
          timeline: ({year}) async {
            final initial = await _timeline(year: year);
            return initial.copyWith(
              days: [
                for (final day in initial.days)
                  if (day.topAlbumTitle == 'Album 2')
                    day.copyWith(plays: plays)
                  else
                    day,
                if (plays > 8)
                  initial.days.first.copyWith(localDate: '2026-05-01'),
              ],
            );
          },
        );
        await harness.show(
          const HistoryTimelinePage(),
          arguments: const HistoryTimelineParameter(focusDate: '2026-02-02'),
        );
        final day = find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.contains('Album 2, Most plays'),
        );
        final focus =
            tester.widget<HistoryAction>(day).focusNode ??
            Focus.of(
              tester.element(
                find.descendant(of: day, matching: find.text('Album 2')),
              ),
            );
        focus.requestFocus();
        await tester.pumpAndSettle();
        expect(focus.hasFocus, isTrue);
        plays = 13;
        changes.add('a');
        await tester.pumpAndSettle();
        expect(tester.widget<HistoryAction>(day).label, contains('13 plays'));
        expect(focus.hasFocus, isTrue);
      },
    );
  }

  testWidgets(
    'The year rail can load another year without changing the period',
    (tester) async {
      final requests = <int?>[];
      final harness = _Harness(
        tester,
        timeline: ({int? year}) {
          requests.add(year);
          return _timeline(year: year);
        },
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(year: 2026),
      );
      final button = find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label == 'Choose a year, 2026',
      );
      await tester.tap(button);
      await tester.pumpAndSettle();
      await tester.tap(find.text('2025').last);
      await tester.pumpAndSettle();
      expect(requests.where((year) => year == 2025), hasLength(1));
      expect(harness.scope.scope, _year);
      expect(tester.takeException(), isNull);
    },
  );

  const priorYear = HistoryPeriodScopeYear(year: 2025);
  const february = HistoryPeriodScopeMonth(year: 2025, month: 2);
  for (final (title, key, initial, expected) in [
    ('Album 2', 'album:2', _year, priorYear),
    ('Track 2', 'track:2', _year, priorYear),
    ('Track 2', 'track:2', february, february),
  ]) {
    testWidgets(
      'Timeline opens $title with the day in scope from ${initial.runtimeType}',
      (tester) async {
        final requests = <(String, HistoryPeriodScope)>[];
        final harness = _Harness(
          tester,
          entity: (ref, scope, {todayLocalDate}) {
            requests.add((ref.key, scope));
            return _entity(ref, scope, todayLocalDate: todayLocalDate);
          },
        );
        harness.scope.setScope(initial);
        await harness.show(
          Navigator(
            key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
            onGenerateRoute: (settings) => FluentPageRoute<void>(
              settings: settings,
              builder: (_) => settings.name == historyEntityRoute
                  ? const HistoryEntityPage()
                  : const HistoryTimelinePage(),
            ),
          ),
          arguments: const HistoryTimelineParameter(focusDate: '2025-02-02'),
        );
        final action = tester.widget<HistoryAction>(
          find.descendant(
            of: find.byKey(const ValueKey('2025-02-02')),
            matching: find.byType(HistoryAction),
          ),
        );
        action.focusNode!.requestFocus();
        await tester.pumpAndSettle();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pumpAndSettle();
        expect(harness.scope.scope, initial);
        await tester.tap(
          find.descendant(
            of: find.byType(HistoryPicker),
            matching: find.text(title),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.byType(HistoryEntityPage), findsOneWidget);
        expect(requests, [(key, expected)]);
        expect(harness.scope.scope, expected);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'Narrow timeline starts each full year at the latest day with picker visible',
    (tester) async {
      final harness = _Harness(
        tester,
        size: const Size(220, 600),
        timeline: _fullYear,
      );
      await harness.show(const HistoryTimelinePage());
      expect(find.byType(HistoryTimelineDayList), findsOneWidget);
      expect(find.text('Album 2026-12-31').hitTestable(), findsOneWidget);
      await tester.tap(find.text('2026').hitTestable());
      await tester.pumpAndSettle();
      await tester.tap(find.text('2025'));
      await tester.pumpAndSettle();
      expect(find.text('2025').hitTestable(), findsOneWidget);
      expect(find.text('Album 2025-12-31').hitTestable(), findsOneWidget);
      expect(harness.scope.scope, _year);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('An explicit January period still anchors the narrow timeline', (
    tester,
  ) async {
    final harness = _Harness(
      tester,
      size: const Size(220, 600),
      timeline: _fullYear,
    );
    harness.scope.setScope(const HistoryPeriodScopeMonth(year: 2026, month: 1));
    await harness.show(const HistoryTimelinePage());
    expect(find.text('Album 2026-01-31').hitTestable(), findsOneWidget);
    expect(find.text('Album 2026-12-31'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'failed timeline years can be retried once for all visible months',
    (tester) async {
      var attempts = 0;
      final harness = _Harness(
        tester,
        timeline: ({int? year}) async {
          if (year == 2025 && ++attempts == 1) {
            throw StateError('Unavailable year');
          }
          return _timeline(year: year);
        },
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(year: 2026),
      );
      await tester.tap(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label == 'Choose a year, 2026',
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('2025').last);
      await tester.pumpAndSettle();
      final retry = find.text('Retry').hitTestable().first;
      expect(retry, findsOneWidget);
      await tester.tap(retry);
      await tester.pumpAndSettle();
      expect(attempts, 2);
      expect(find.text('Retry'), findsNothing);
      expect(find.byType(HistoryTimelineGrid), findsWidgets);
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'in-flight counts cannot overwrite a newer play or a library switch',
    () async {
      final changes = StreamController<String>.broadcast(sync: true);
      addTearDown(changes.close);
      final requests = <Completer<HistoryJumpListResponse>>[];
      final scope = HistoryScopeProvider(
        initialLibraryRecordId: 'first',
        initialScope: _year,
        historyChanges: changes.stream,
        loadJumpList: () {
          final request = Completer<HistoryJumpListResponse>();
          requests.add(request);
          return request.future;
        },
      );
      scope.setSelectedCalendarDate('2026-02-07');
      scope.setSelectedClockHour(13);
      final lateRead = scope.ensureJumpListLoaded();
      changes.add('second');
      expect(scope.ensureJumpListLoaded(), same(lateRead));
      changes.add('first');
      expect(scope.scope, _year);
      expect(scope.selectedCalendarDate, '2026-02-07');
      expect(scope.selectedClockHour, 13);
      expect(scope.libraryGeneration, 0);
      expect(scope.historyRevision, 1);
      expect(requests, hasLength(1));
      final fresh = scope.ensureJumpListLoaded();
      requests.last.complete(_Scope.counts.copyWith(totalPlays: 29));
      expect((await fresh)?.totalPlays, 29);
      requests.first.complete(_Scope.counts);
      expect(await lateRead, isNull);
      expect((await scope.ensureJumpListLoaded())?.totalPlays, 29);
      expect(requests, hasLength(2));
      final forced = scope.ensureJumpListLoaded(force: true);
      scope.syncLibraryRecordId('second');
      changes.add('first');
      requests.last.complete(_Scope.counts);
      expect(await forced, isNull);
      expect(scope.jumpList, isNull);
      expect(scope.historyRevision, 1);
      scope.dispose();
      expect(changes.hasListener, isFalse);
    },
  );

  testWidgets(
    'the open picker keeps this week selected across Monday midnight',
    (tester) async {
      var now = DateTime(2026, 3, 8, 23, 59, 50);
      var requests = 0;
      const sunday = HistoryPeriodScopeWeek(isoWeekStart: '2026-03-02');
      const monday = HistoryPeriodScopeWeek(isoWeekStart: '2026-03-09');
      final next = Completer<HistoryJumpListResponse>();
      final scope = withClock(
        Clock(() => now),
        () => HistoryScopeProvider(
          initialScope: _year,
          loadJumpList: () async =>
              ++requests == 1 ? _Scope.counts : next.future,
        ),
      );
      final harness = _Harness(tester, provider: scope);
      const anchor = ValueKey('host');
      await harness.show(const SizedBox.expand(key: anchor));
      final context = tester.element(find.byKey(anchor));
      final result = showHistoryPeriodDialog(context);
      await tester.pumpAndSettle();
      final week = find.byWidgetPredicate(
        (w) => w is HistoryJumpTile && w.title == 'This week',
      );
      await tester.tap(week);
      await tester.pumpAndSettle();
      expect(await result, sunday);
      scope.setSelectedCalendarDate('2026-03-08');
      scope.setSelectedClockHour(23);
      final reopened = showHistoryPeriodDialog(context);
      await tester.pumpAndSettle();
      HistoryJumpTile tile() => tester.widget<HistoryJumpTile>(week);
      expect(tile().selected, isTrue);
      expect(tile().plays, 3);
      expect(requests, 1);
      now = DateTime(2026, 3, 9);
      await tester.pump(const Duration(seconds: 10));
      await tester.pump();
      expect(scope.scope, monday);
      expect(scope.selectedCalendarDate, isNull);
      expect(scope.selectedClockHour, isNull);
      expect(requests, 2);
      expect(tile().selected, isTrue);
      expect(tile().plays, isNull);
      next.complete(_Scope.counts.copyWith(thisWeekPlays: () => 0));
      await tester.pumpAndSettle();
      expect(tile().plays, 0);
      expect(tile().selected, isTrue);
      await tester.tap(week);
      await tester.pumpAndSettle();
      expect(await reopened, monday);
    },
  );

  testWidgets(
    'resume catches up the current week but leaves fixed dates alone',
    (tester) async {
      var now = DateTime(2025, 12, 28, 18);
      final localClock = Clock(() => now);
      const current = HistoryPeriodScopeWeek(isoWeekStart: '2025-12-22');
      final scope = withClock(
        localClock,
        () => HistoryScopeProvider(initialScope: current),
      );
      final harness = _Harness(tester, provider: scope);
      await harness.show(
        Consumer<HistoryScopeProvider>(
          builder: (context, provider, _) => Text(
            withClock(
              localClock,
              () => formatHistoryPeriodScope(context, provider.scope),
            ),
          ),
        ),
      );
      Future<void> resumeAt(DateTime target) async {
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.inactive,
        );
        now = target;
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pump();
      }

      expect(find.text('This week'), findsOneWidget);
      await resumeAt(DateTime(2026, 1, 4));
      expect(scope.todayLocalDate, '2026-01-04');
      expect(
        scope.scope,
        const HistoryPeriodScopeWeek(isoWeekStart: '2025-12-29'),
      );
      expect(find.text('This week'), findsOneWidget);
      expect(scope.historyRevision, 1);
      await resumeAt(DateTime(2026, 1, 4, 15));
      expect(scope.historyRevision, 1);

      scope.setScope(current);
      scope.setSelectedCalendarDate('2025-12-25');
      await resumeAt(DateTime(2026, 1, 6));
      expect(scope.scope, current);
      expect(scope.selectedCalendarDate, '2025-12-25');
      expect(find.text('Dec 22, 2025 – Dec 28, 2025'), findsOneWidget);
      scope.setScope(_year);
      await resumeAt(DateTime(2027, 1, 1));
      expect(scope.scope, _year);
    },
  );

  testWidgets('calendar rollover uses local midnights across DST changes', (
    tester,
  ) async {
    var now = DateTime(2026, 3, 8);
    final scope = withClock(
      Clock(() => now),
      () => HistoryScopeProvider(
        initialScope: const HistoryPeriodScopeWeek(isoWeekStart: '2026-03-02'),
      ),
    );
    void listen() {}
    scope.addListener(listen);
    try {
      for (final (start, hours) in [
        (DateTime(2026, 3, 8), 23),
        (DateTime(2026, 11, 1), 25),
      ]) {
        final end = DateTime(start.year, start.month, start.day + 1);
        // Also run on developers' local clocks. CI repeats this case with
        // the named zone and requires both transitions to actually occur.
        if (const bool.fromEnvironment('RUNE_TEST_DST')) {
          expect(end.difference(start), Duration(hours: hours));
        }
        now = start;
        scope.didChangeAppLifecycleState(AppLifecycleState.resumed);
        now = end.subtract(const Duration(seconds: 1));
        await tester.pump(now.difference(start));
        expect(scope.todayLocalDate, formatLocalDate(start));
        now = end;
        await tester.pump(const Duration(seconds: 1));
        expect(scope.todayLocalDate, formatLocalDate(end));
        expect(
          scope.scope,
          HistoryPeriodScopeWeek(isoWeekStart: formatLocalDate(end)),
        );
      }
    } finally {
      scope.removeListener(listen);
      scope.dispose();
    }
  });

  testWidgets('the open picker refreshes without losing the focused month', (
    tester,
  ) async {
    final changes = StreamController<String>.broadcast(sync: true);
    addTearDown(changes.close);
    var calls = 0;
    final next = Completer<HistoryJumpListResponse>();
    final harness = _Harness(
      tester,
      provider: HistoryScopeProvider(
        initialLibraryRecordId: 'first',
        initialScope: _year,
        historyChanges: changes.stream,
        loadJumpList: () async => ++calls == 1 ? _Scope.counts : next.future,
      ),
    );
    const anchor = ValueKey('host');
    await harness.show(const SizedBox.expand(key: anchor));
    final result = showHistoryPeriodDialog(tester.element(find.byKey(anchor)));
    await tester.pumpAndSettle();
    final february = find.byWidgetPredicate(
      (w) => w is HistoryJumpTile && w.fullLabel == 'February 2026',
    );
    final label = find.descendant(of: february, matching: find.text('7 plays'));
    final node = Focus.of(tester.element(label));
    node.requestFocus();
    await tester.pumpAndSettle();
    expect(node.hasFocus, isTrue);
    changes.add('first');
    await tester.pumpAndSettle();
    expect(calls, 2);
    expect(node.hasFocus, isTrue);
    expect(label, findsOneWidget);
    next.complete(
      _Scope.counts.copyWith(
        totalPlays: 29,
        years: [
          _Scope.counts.years.first.copyWith(
            plays: 13,
            monthPlays: () => [0, 8, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0],
          ),
          _Scope.counts.years.last,
        ],
      ),
    );
    await tester.pumpAndSettle();
    expect(node.hasFocus, isTrue);
    expect(tester.widget<HistoryJumpTile>(february).plays, 8);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(await result, const HistoryPeriodScopeMonth(year: 2026, month: 2));
  });

  testWidgets(
    'The period picker announces counts, disables silent months and applies the selected month',
    (tester) async {
      final harness = _Harness(tester);
      const anchor = ValueKey('host');
      await harness.show(const SizedBox.expand(key: anchor));
      final result = showHistoryPeriodDialog(
        tester.element(find.byKey(anchor)),
      );
      await tester.pumpAndSettle();
      expect(find.text('7 plays'), findsOneWidget);
      final silentMonth = find.bySemanticsLabel('January 2026, 0 plays');
      expect(silentMonth, findsOneWidget);
      expect(
        tester
            .getSemantics(silentMonth)
            .getSemanticsData()
            .hasAction(SemanticsAction.tap),
        isFalse,
      );
      await tester.tap(silentMonth, warnIfMissed: false);
      await tester.pumpAndSettle();
      expect($history.hasModal, isTrue);
      expect(harness.scope.scope, const HistoryPeriodScopeYear(year: 2026));
      await tester.tap(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label == 'Previous year',
        ),
      );
      await tester.pumpAndSettle();
      final january = find.byWidgetPredicate(
        (w) => w is HistoryJumpTile && w.fullLabel == 'January 2025',
      );
      expect(tester.widget<HistoryJumpTile>(january).plays, 11);
      await tester.tap(january);
      await tester.pumpAndSettle();
      expect(await result, const HistoryPeriodScopeMonth(year: 2025, month: 1));
      expect(
        harness.scope.scope,
        const HistoryPeriodScopeMonth(year: 2025, month: 1),
      );
      expect($history.hasModal, isFalse);
    },
  );

  testWidgets(
    'Entity errors expose one retry and preserve the route identity',
    (tester) async {
      var calls = 0;
      final harness = _Harness(
        tester,
        entity: (ref, scope, {todayLocalDate}) {
          if (++calls == 1) {
            return Future.error(StateError('offline'));
          }
          return _entity(ref, scope, todayLocalDate: todayLocalDate);
        },
      );
      await harness.show(const HistoryEntityPage(), arguments: _artist);
      expect(find.byType(HistoryRawStateBanner), findsOneWidget);
      expect(find.byType(HistoryEntityFigures), findsNothing);
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(calls, 2);
      expect(find.text(_artist.displayName), findsOneWidget);
      expect(find.byType(HistoryRawStateBanner), findsNothing);
    },
  );

  testWidgets(
    'Timeline reflows into a day list without reloading the library on resize',
    (tester) async {
      var calls = 0;
      final harness = _Harness(
        tester,
        timeline: ({int? year}) async {
          calls++;
          final result = await _timeline(year: year);
          return result.copyWith(availableYears: [result.year]);
        },
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-02-02'),
      );
      expect(
        tester
            .widget<HistoryTimelineView>(find.byType(HistoryTimelineView))
            .horizontal,
        isTrue,
      );
      for (final width in [380.0, 120.0, 540.0, 1280.0]) {
        tester.view.physicalSize = Size(width, 800);
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        if (width == 120) {
          expect(find.byType(HistoryTimelineDayList), findsOneWidget);
        } else {
          expect(find.byType(HistoryTimelineGrid), findsWidgets);
        }
      }
      expect(calls, 1);
    },
  );

  testWidgets('Timeline keeps every visible year across an unrelated rebuild', (
    tester,
  ) async {
    final requests = <int, int>{};
    final harness = _Harness(
      tester,
      size: const Size(14000, 570),
      timeline: ({int? year}) async {
        final result = await _timeline(year: year);
        requests.update(result.year, (n) => n + 1, ifAbsent: () => 1);
        return result.copyWith(
          availableYears: [for (var year = 2020; year <= 2026; year++) year],
        );
      },
    );
    await harness.show(
      const HistoryTimelinePage(),
      arguments: const HistoryTimelineParameter(year: 2020),
    );
    expect(requests.length, greaterThanOrEqualTo(5));
    harness.scope.setSelectedClockHour(12);
    await tester.pumpAndSettle();
    expect(requests.values, everyElement(1));
  });

  testWidgets(
    'Long histories summarize the volume without dropping any strip bins',
    (tester) async {
      final harness = _Harness(
        tester,
        entity: (ref, scope, {todayLocalDate}) async {
          final report = await _entity(
            ref,
            scope,
            todayLocalDate: todayLocalDate,
          );
          return report.copyWith(
            plays: 83,
            individualPlays: const [],
            playStrip: [
              for (int i = 0; i < 83; i++)
                HistoryPlayStripBin(
                  binIndex: i,
                  startDate: formatLocalDate(DateTime.utc(2026, 1, i + 1)),
                  endDate: formatLocalDate(DateTime.utc(2026, 1, i + 1)),
                  plays: 1,
                  listenedMs: 60000,
                ),
            ],
          );
        },
      );
      await harness.show(const HistoryEntityPage(), arguments: _artist);
      final charts = tester.widgetList<HistoryColumns>(
        find.byType(HistoryColumns),
      );
      final summary = charts.first;
      expect(summary.items.length, 12);
      expect(summary.items.fold<double>(0, (n, item) => n + item.value), 83);
      expect(summary.onSelected, isNull);
      expect(charts.last.items.length, 83);
      expect(charts.last.onSelected, isNotNull);
    },
  );

  testWidgets(
    'Track details keep artist and album links usable at Band width',
    (tester) async {
      final harness = _Harness(tester, size: const Size(320, 128));
      await harness.show(
        const HistoryEntityPage(),
        arguments: const HistoryEntityParameter(
          key: 'track:1',
          kind: HistoryEntityKindSignal.track,
          displayName: '1969',
        ),
      );
      expect(tester.getTopLeft(find.text('1969')).dy, lessThan(108));
      final actions = tester.widgetList<HistoryAction>(
        find.byType(HistoryAction),
      );
      expect(actions.map((a) => a.label), contains('Artist, Boards of Canada'));
      expect(actions.map((a) => a.label), contains('Album, Geogaddi'));
    },
  );

  testWidgets(
    'Rank is period-scoped and every-play bars retain their accessible values',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show(const HistoryEntityPage(), arguments: _artist);
      expect(find.text('#3'), findsOneWidget);
      expect(find.text('25%'), findsOneWidget);
      final strip = tester
          .widgetList<HistoryColumns>(find.byType(HistoryColumns))
          .last;
      expect(strip.maximumValue, 100);
      expect(strip.items.last.description, contains('Skipped'));
      expect(strip.items.first.value, 100);
      harness.scope.setScope(const HistoryPeriodScopeAll());
      await tester.pumpAndSettle();
      expect(find.text('#3'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Timeline arrow keys reach sparse diagonal days while preferring aligned axis',
    (tester) async {
      final harness = _Harness(
        tester,
        timeline: ({int? year}) async => HistoryTimelineResponse(
          year: year ?? 2026,
          availableYears: const [2026],
          days: const [
            HistoryTimelineDayEntry(
              localDate: '2026-06-01',
              plays: 2,
              listenedMs: 240000,
              topAlbumUuid: 'album:1',
              topAlbumTitle: 'Day One',
              topTrackKey: 'track:1',
              topTrackTitle: 'Track 1',
              topTrackArtist: 'Artist',
            ),
            HistoryTimelineDayEntry(
              localDate: '2026-06-09',
              plays: 2,
              listenedMs: 240000,
              topAlbumUuid: 'album:9',
              topAlbumTitle: 'Day Nine',
              topTrackKey: 'track:9',
              topTrackTitle: 'Track 9',
              topTrackArtist: 'Artist',
            ),
          ],
        ),
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-06-01'),
      );
      final dayOne = tester.widget<HistoryAction>(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.contains('Day One'),
        ),
      );
      final dayNine = tester.widget<HistoryAction>(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.contains('Day Nine'),
        ),
      );
      expect(dayOne.focusNode!.skipTraversal, isFalse);
      expect(dayNine.focusNode!.skipTraversal, isTrue);
      dayOne.focusNode!.requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pumpAndSettle();
      expect(dayNine.focusNode!.hasFocus, isTrue);
      expect(dayNine.focusNode!.skipTraversal, isFalse);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pumpAndSettle();
      expect(dayOne.focusNode!.hasFocus, isTrue);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Timeline sequential shortcuts reach interior days surrounded by aligned corners',
    (tester) async {
      HistoryTimelineDayEntry entry(int day, String title) =>
          HistoryTimelineDayEntry(
            localDate: '2026-06-${day.toString().padLeft(2, '0')}',
            plays: 2,
            listenedMs: 240000,
            topAlbumUuid: 'album:$day',
            topAlbumTitle: title,
            topTrackKey: 'track:$day',
            topTrackTitle: 'Track $day',
            topTrackArtist: 'Artist',
          );
      final harness = _Harness(
        tester,
        timeline: ({int? year}) async => HistoryTimelineResponse(
          year: year ?? 2026,
          availableYears: const [2026],
          days: [
            entry(1, 'Day One'),
            entry(3, 'Day Three'),
            entry(9, 'Day Nine'),
            entry(15, 'Day Fifteen'),
            entry(17, 'Day Seventeen'),
          ],
        ),
      );
      await harness.show(
        const HistoryTimelinePage(),
        arguments: const HistoryTimelineParameter(focusDate: '2026-06-01'),
      );
      HistoryAction actionFor(String title) => tester.widget<HistoryAction>(
        find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.contains(title),
        ),
      );

      final dayOne = actionFor('Day One');
      final dayThree = actionFor('Day Three');
      final dayNine = actionFor('Day Nine');
      final dayFifteen = actionFor('Day Fifteen');

      dayOne.focusNode!.requestFocus();
      await tester.pumpAndSettle();

      // Aligned arrow movement still goes from corner day 1 to corner day 3.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pumpAndSettle();
      expect(dayThree.focusNode!.hasFocus, isTrue);

      // Shift+ArrowRight steps sequentially to interior day 9.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      expect(dayNine.focusNode!.hasFocus, isTrue);
      expect(dayNine.focusNode!.skipTraversal, isFalse);

      // Bracket shortcuts also step sequentially forward and backward.
      await tester.sendKeyEvent(LogicalKeyboardKey.bracketRight);
      await tester.pumpAndSettle();
      expect(dayFifteen.focusNode!.hasFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.bracketLeft);
      await tester.pumpAndSettle();
      expect(dayNine.focusNode!.hasFocus, isTrue);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      expect(dayThree.focusNode!.hasFocus, isTrue);
      expect(tester.takeException(), isNull);
    },
  );
}
