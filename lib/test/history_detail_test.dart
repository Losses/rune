import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app;
import '../providers/history_scope.dart';
import '../providers/responsive_providers.dart';
import '../providers/router_path.dart';
import '../screens/history/details/history_detail_state.dart';
import '../screens/history/details/history_detail_widgets.dart';
import '../screens/history/details/history_release_shelf.dart';
import '../screens/history/details/history_share_matrix.dart';
import '../screens/history/details/history_skip_positions.dart';
import '../screens/history/details/history_volumes.dart';
import '../screens/history/details/history_week_heatmap.dart';
import '../screens/history/history_activity.dart';
import '../screens/history/history_calendar.dart';
import '../screens/history/history_clock.dart';
import '../screens/history/history_habits.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/history_taste.dart';
import '../screens/history/widgets/history_charts.dart';
import '../screens/history/widgets/history_metro.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../widgets/smooth_horizontal_scroll.dart';

class _Scope extends HistoryScopeProvider {
  _Scope({super.historyChanges})
    : super(
        initialLibraryRecordId: 'a',
        initialScope: const HistoryPeriodScopeYear(year: 2026),
      );

  @override
  String get todayLocalDate => '2026-12-15';

  @override
  Future<HistoryJumpListResponse?> ensureJumpListLoaded({
    bool force = false,
  }) async => null;
}

HistoryCalendarDayCell _day(String date, [int plays = 8]) =>
    HistoryCalendarDayCell(
      localDate: date,
      plays: plays,
      listenedMs: 160000 * plays,
      quantile: 3,
    );

final _days = [
  _day('2026-04-01', 3),
  _day('2026-04-04', 4),
  _day('2026-04-05', 10),
];

final _hours = List<int>.generate(
  24,
  (hour) => switch (hour) {
    21 => 12,
    22 => 5,
    _ => 0,
  },
);

const _lead = HistoryRelatedEntityItem(
  name: 'Weekday Artist',
  key: 'snap_artist:Weekday Artist',
  plays: 3,
  listenedMs: 480000,
);
final _activity = HistoryActivityPayload(
  days: _days,
  previousDays: [_day('2025-04-01')],
  heatmap7x24: List<int>.generate(168, (i) => i == 21 ? 17 : 0),
  weekdayPlays: 3,
  weekendPlays: 14,
  weekdayListenedMs: 480000,
  weekendListenedMs: 2240000,
  totalSessions: 3,
  medianSessionMs: 640000,
  longestSessions: [
    HistorySessionSummary(
      sessionId: 'session',
      deviceId: 'desktop',
      localDate: '2026-04-05',
      startedAt: '2026-04-05T21:00:00+08:00',
      endedAt: '2026-04-05T21:30:00+08:00',
      plays: 10,
      listenedMs: 1600000,
      skippedPlays: 2,
      segments: [
        for (var i = 0; i < 10; i++)
          HistorySessionSegment(
            trackKey: 'track:$i',
            title: 'Session track $i',
            artist: 'An artist',
            startedAt: '2026-04-05T21:00:00+08:00',
            listenedMs: i < 2 ? 10000 : 197500,
            outcome: i < 2
                ? HistoryPlayOutcome.skipped
                : HistoryPlayOutcome.playedThrough,
          ),
      ],
    ),
  ],
);

HistoryCalendarPayload _calendar(String? date) {
  final selected = date ?? _days.last.localDate;
  final count =
      _days.where((day) => day.localDate == selected).firstOrNull?.plays ?? 0;
  return HistoryCalendarPayload(
    activeDays: _days.length,
    previousActiveDays: 2,
    longestStreak: 2,
    bestGapDays: 2,
    gapEndDate: '2026-04-04',
    quantiles: const [3, 4, 6, 8],
    days: _days,
    biggestDays: [
      for (final day in _days.reversed)
        HistoryBiggestDayEntry(
          localDate: day.localDate,
          plays: day.plays,
          listenedMs: day.listenedMs,
        ),
    ],
    selectedDay: HistorySelectedDayDetail(
      localDate: selected,
      plays: count,
      listenedMs: count * 160000,
      hourlyPlays: _hours,
      events: [
        for (var i = 0; i < count; i++)
          HistoryDayEventEntry(
            eventUuid: 'event:$i',
            trackKey: 'track:$i',
            title: '$selected track $i',
            artist: 'An artist',
            album: 'An album',
            startedAt: '${selected}T21:00:00+08:00',
            listenedMs: 160000,
            outcome: HistoryPlayOutcome.playedThrough,
            sourceContext: HistoryPlaySourceContext.playlist,
          ),
      ],
    ),
  );
}

const _tone = HistoryToneProfile6D(
  valence: .8,
  arousal: .6,
  energy: .7,
  danceability: .5,
  acousticness: .2,
  instrumentalness: .4,
  avgBpm: 120,
  analyzedPlays: 4,
);

// Same inclusive hour ranges as build_dayparts in the history query.
HistoryDaypartSummary _daypart(String name, int start, int end) {
  final plays = _hours.getRange(start, end + 1).reduce((a, b) => a + b);
  final total = _hours.reduce((a, b) => a + b);
  return HistoryDaypartSummary(
    name: name,
    startHour: start,
    endHour: end,
    plays: plays,
    sharePct: total == 0 ? 0 : 100 * plays / total,
  );
}

HistoryClockPayload _clock(int hour) => HistoryClockPayload(
  hourlyPlays: _hours,
  dayparts: [
    _daypart('Late Night', 0, 4),
    _daypart('Morning', 5, 11),
    _daypart('Afternoon', 12, 16),
    _daypart('Evening', 17, 20),
    _daypart('Night', 21, 23),
  ],
  periodTone: _tone,
  selectedHour: HistorySelectedHourDetail(
    hour: hour,
    plays: _hours[hour],
    completedPlays: 4,
    toneProfile: _tone,
    topTracks: [
      HistoryTrackChartEntry(
        trackKey: 'track:$hour',
        title: 'Hour $hour track',
        artist: 'An artist',
        album: 'An album',
        plays: _hours[hour],
        listenedMs: 290000,
        rank: 1,
        isNewEver: false,
      ),
    ],
  ),
);

const _ambient = HistorySoundWorldShare(
  sectorId: 'ambient',
  plays: 6,
  listenedMs: 390000,
  sharePct: 60,
);
const _electronic = HistorySoundWorldShare(
  sectorId: 'electronic',
  plays: 4,
  listenedMs: 211000,
  sharePct: 40,
);
final _taste = HistoryTastePayload(
  soundWorlds: const [_ambient, _electronic],
  previousSoundWorlds: [_electronic.copyWith(sharePct: 100)],
  soundWorldTimeline: const [
    HistorySoundWorldTimeBucket(
      bucketLabel: '2026-04',
      sectors: [_ambient, _electronic],
    ),
  ],
  seasons: [
    for (final name in ['Spring', 'Summer', 'Autumn', 'Winter'])
      HistorySeasonSummary(
        season: name,
        plays: name == 'Spring' ? 17 : 0,
        listenedMs: name == 'Spring' ? 2720000 : 0,
      ),
  ],
  releaseYears: [
    for (final year in [1968, 1984, 1985, 1996, 2007, 2024, 2025, 2026])
      HistoryReleaseYearBucket(
        releaseYear: year,
        plays: year == 2007 ? 10 : 1,
        uniqueTracks: 1,
        albums: [
          HistoryRelatedEntityItem(
            key: 'album:$year',
            name: 'Record $year',
            plays: 1,
            listenedMs: 160000,
          ),
        ],
      ),
  ],
);

final _habits = HistoryHabitsPayload(
  playedThrough: 12,
  partial: 1,
  skipped: 4,
  previousPlayedThrough: 5,
  previousPartial: 0,
  previousSkipped: 5,
  completionRate: 70.59,
  skipRate: 23.53,
  sourceWords: const [
    HistorySourceWordStat(
      context: HistoryPlaySourceContext.album,
      plays: 12,
      completedPlays: 10,
      completionRate: 83.33,
    ),
    HistorySourceWordStat(
      context: HistoryPlaySourceContext.playlist,
      plays: 5,
      completedPlays: 2,
      completionRate: 40,
    ),
  ],
  skipBand: [2, ...List.filled(38, 0), 1],
  skipRoute: [
    for (var i = 0; i < 36; i++)
      i == 2
          ? 3
          : i == 35
          ? 1
          : 0,
  ],
  medianSkipMs: 12000,
  skipStretchMs: 12700,
  coverToCoverAlbums: [
    for (var i = 0; i < 10; i++)
      HistoryCoverToCoverAlbum(
        albumKey: 'album:$i',
        title: 'An unforgettable album title $i',
        artist: 'An artist',
        plays: 8,
        completedPlays: 7,
        completionRate: 87.5,
      ),
  ],
);

Future<HistoryDeepPageResponse> _fetch(
  HistoryPeriodScope scope,
  HistoryDeepPageKind kind, {
  required String todayLocalDate,
}) async => HistoryDeepPageResponse(
  payload: switch (kind) {
    HistoryDeepPageKindArtistLeaders(:final grouping) =>
      HistoryDeepPagePayloadArtistLeaders(
        value: {
          0: _lead,
          if (grouping == HistoryArtistGrouping.week)
            1: _lead.copyWith(
              name: 'Weekend Artist',
              key: 'snap_artist:Weekend Artist',
            ),
        },
      ),
    HistoryDeepPageKindActivity() => HistoryDeepPagePayloadActivity(
      value: _activity,
    ),
    HistoryDeepPageKindCalendar(:final selectedDate) =>
      HistoryDeepPagePayloadCalendar(value: _calendar(selectedDate)),
    HistoryDeepPageKindClock(:final selectedHour) =>
      HistoryDeepPagePayloadClock(value: _clock(selectedHour ?? 21)),
    HistoryDeepPageKindTaste() => HistoryDeepPagePayloadTaste(value: _taste),
    HistoryDeepPageKindHabits() => HistoryDeepPagePayloadHabits(value: _habits),
    _ => throw StateError('Unexpected report $kind'),
  },
);

Widget _harness(
  Widget child, {
  Stream<String>? historyChanges,
  HistoryDetailQuery fetch = _fetch,
  double scale = 1,
  bool reduced = false,
  Locale locale = const Locale('en'),
}) => MultiProvider(
  providers: [
    ChangeNotifierProvider(
      create: (_) => ScreenSizeProvider.withWriter(
        null,
        (_) async {},
        persistenceEnabled: false,
      ),
    ),
    ChangeNotifierProvider(
      create: (context) => ResponsiveProvider(
        context.read<ScreenSizeProvider>(),
        () async => null,
      ),
    ),
    ChangeNotifierProvider<HistoryScopeProvider>(
      create: (_) => _Scope(historyChanges: historyChanges),
    ),
    Provider<HistoryDetailQuery>.value(value: fetch),
  ],
  child: FluentApp(
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    locale: locale,
    builder: (context, child) => MediaQuery(
      data: MediaQuery.of(context).copyWith(
        textScaler: TextScaler.linear(scale),
        disableAnimations: reduced,
        highContrast: reduced,
        accessibleNavigation: reduced,
      ),
      child: child!,
    ),
    home: child,
  ),
);

void _size(WidgetTester tester, Size size) {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  addTearDown(tester.view.reset);
}

Finder _action(bool Function(HistoryAction action) matches) => find
    .byWidgetPredicate((widget) => widget is HistoryAction && matches(widget));

Future<void> _activate(
  WidgetTester tester,
  Finder finder,
  LogicalKeyboardKey key,
) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  final focus = find.descendant(of: finder, matching: find.byType(Focus)).first;
  Focus.of(
    tester.element(
      find.descendant(of: focus, matching: find.byType(GestureDetector)).first,
    ),
  ).requestFocus();
  await tester.pump();
  await tester.sendKeyEvent(key);
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(() => app.cafeMode = false);

  test('session times retain the original UTC offset across devices', () {
    expect(historyRecordedTime('2024-02-29T01:30:00+05:30'), '01:30');
    expect(historyRecordedTime('2024-02-28T21:15:00-05:00'), '21:15');
    expect(historyRecordedTime('unknown'), 'unknown');
  });

  testWidgets('short durations retain units and omit empty trailing values', (
    tester,
  ) async {
    await tester.pumpWidget(_harness(const SizedBox.shrink()));
    await tester.pumpAndSettle();
    final context = tester.element(find.byType(SizedBox).last);
    expect(historyDuration(context, 0), '0s');
    expect(historyDuration(context, 50), '<1s');
    expect(historyDuration(context, 60000), '1m');
    expect(historyDuration(context, 3600000), '1h');
    expect(historySpokenHours(context, 0), '0 minutes');
    expect(historySpokenHours(context, 30000), '1 minute');
    expect(historyHours(context, 3599000), '1 h 00');
    expect(historySpokenHours(context, 3599000), '1 hour');
    expect(historySpokenHours(context, 3630000), '1 hour 1 minute');
    expect(historySpokenDuration(context, 0), '0 seconds');
    expect(historySpokenDuration(context, 50), 'less than a second');
    expect(historySpokenDuration(context, 61000), '1 minute 1 second');
    expect(historySpokenDuration(context, 3599000), '59 minutes 59 seconds');
    expect(historySpokenDuration(context, 3630000), '1 hour');
  });

  test('period boundaries follow local dates and clamp comparison ranges', () {
    const leap = HistoryPeriodScopeYear(year: 2024);
    expect(
      previousHistoryScope(leap, '2024-02-29'),
      const HistoryPeriodScopeCustom(
        startDate: '2023-01-01',
        endDate: '2023-02-28',
      ),
    );
    expect(
      previousHistoryScope(
        const HistoryPeriodScopeMonth(year: 2026, month: 3),
        '2026-03-31',
      ),
      const HistoryPeriodScopeCustom(
        startDate: '2026-02-01',
        endDate: '2026-02-28',
      ),
    );
    expect(
      previousHistoryScope(
        const HistoryPeriodScopeWeek(isoWeekStart: '2026-03-04'),
        '2026-03-05',
      ),
      const HistoryPeriodScopeCustom(
        startDate: '2026-02-23',
        endDate: '2026-02-26',
      ),
    );
    final volume = HistoryVolumes(
      scope: const HistoryPeriodScopeWeek(isoWeekStart: '2026-03-02'),
      todayLocalDate: '2026-04-01',
      days: [_day('2026-03-08', 7), _day('2026-03-09', 10)],
    );
    expect(volume.buckets.length, 7);
    expect(volume.buckets.last.plays, 7);
    expect(volume.average(), 1);
    final huge = HistoryVolumes(
      scope: const HistoryPeriodScopeCustom(
        startDate: '1900-01-01',
        endDate: '2026-12-15',
      ),
      todayLocalDate: '2026-12-15',
      days: _days,
    );
    expect(huge.buckets.length, lessThanOrEqualTo(24));
    expect(huge.buckets.fold<int>(0, (n, b) => n + b.plays), 17);
  });

  test(
    'sound world cells keep silent months and season totals without imputing unanalyzed plays',
    () {
      final series = HistoryWorldSeries(_taste, (
        start: DateTime.utc(2026),
        end: DateTime.utc(2026, 12, 15),
      ));
      expect(series.totals, [0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0]);
      expect(series.fractions['ambient']![3], .6);
      expect(series.seasons['Spring'], {'ambient': 6, 'electronic': 4});
      expect(series.largestGain, (id: 'ambient', points: 60.0));
      expect(
        _taste
            .releaseYears[historyMedianReleaseIndex(_taste.releaseYears)]
            .releaseYear,
        2007,
      );
    },
  );

  test('skip windows keep the five-second boundaries and every late skip', () {
    List<int> counts(List<int> route) => [
      for (final window in historySkipGroups(route)) window.count,
    ];
    expect(counts(_habits.skipRoute), [3, 0, 0, 0, 1]);
    expect(counts(const []), [0, 0, 0, 0, 0]);
    expect(counts(List.filled(36, 1)), [3, 3, 6, 12, 12]);
    expect(counts(List.filled(38, 1)), [3, 3, 6, 12, 14]);
  });

  testWidgets(
    'high contrast keeps each vertical heading outside the data column',
    (tester) async {
      _size(tester, const Size(1512, 900));
      for (final (page, expectedPanes) in const [
        (HistoryActivityPage(), 3),
        (HistoryCalendarPage(), 3),
        (HistoryClockPage(), 3),
        (HistoryTastePage(), 3),
        (HistoryHabitsPage(), 3),
      ]) {
        await tester.pumpWidget(_harness(page, reduced: true));
        await tester.pumpAndSettle();
        final panes = find.byType(DetailPane).evaluate().toList();
        expect(panes, hasLength(expectedPanes), reason: '$page');
        for (final pane in panes) {
          final widget = pane.widget as DetailPane;
          final root = find.byWidget(widget);
          final heading = find.descendant(
            of: root,
            matching: find.byWidgetPredicate(
              (candidate) =>
                  candidate is Semantics &&
                  candidate.properties.header == true &&
                  candidate.properties.label == widget.title,
            ),
          );
          final body = find.descendant(
            of: root,
            matching: find.byType(HistoryRawPane),
          );
          expect(
            tester.getRect(heading).right,
            lessThanOrEqualTo(tester.getRect(body).left),
            reason: widget.title,
          );
        }
      }
    },
  );

  for (final size in const [
    Size(120, 600),
    Size(160, 600),
    Size(320, 100),
    Size(320, 600),
    Size(390, 780),
    Size(540, 280),
    Size(650, 700),
    Size(651, 720),
    Size(800, 520),
    Size(1280, 800),
    Size(2000, 900),
  ]) {
    testWidgets('populated listening details reflow at $size', (tester) async {
      _size(tester, size);
      for (final (page, marker) in const [
        (HistoryActivityPage(), HistoryWeekHeatmap),
        (HistoryCalendarPage(), HistoryMonthGrid),
        (HistoryClockPage(), HistoryHourDial),
        (HistoryTastePage(), HistoryShareMatrix),
        (HistoryHabitsPage(), DetailPager),
      ]) {
        await tester.pumpWidget(
          _harness(
            page,
            scale: size.width == 160 ? 2 : 1,
            reduced: size.width == 160,
            locale: size.width == 160
                ? const Locale.fromSubtags(
                    languageCode: 'zh',
                    scriptCode: 'Hans',
                  )
                : const Locale('en'),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.byType(marker), findsWidgets);
        expect(find.byType(DetailPane), findsNWidgets(3));
        if (size.width <= 650) {
          expect(find.byType(SmoothHorizontalScroll), findsNothing);
        }
        if (size.width >= 1280) {
          expect(find.byType(SmoothHorizontalScroll), findsOneWidget);
        }
        if (page is HistoryCalendarPage) {
          await _activate(
            tester,
            _action((action) {
              final child = action.child;
              return child is HistoryMonthGrid && child.month?.month == 3;
            }),
            LogicalKeyboardKey.enter,
          );
          final grid = find.byType(HistoryMonthGrid);
          final month = tester.widget<HistoryMonthGrid>(grid);
          expect(month.showReadout, isTrue);
          expect(month.focusNode?.hasPrimaryFocus, isTrue);
          if (size.height <= 180) {
            final plot = tester.widget<HistoryPlot>(
              find.descendant(of: grid, matching: find.byType(HistoryPlot)),
            );
            expect(plot.readoutWidth, isNotNull);
            expect(plot.height, lessThanOrEqualTo(size.height));
          }
          await tester.sendKeyEvent(LogicalKeyboardKey.end);
          await tester.pumpAndSettle();
          final viewport = tester.getRect(
            find.ancestor(of: grid, matching: find.byType(Scrollable)).first,
          );
          // March 2026 ends in the sixth row. Even a strip that cannot
          // show the whole month must reveal that row on End.
          final rect = tester.getRect(grid);
          expect(rect.bottom, lessThanOrEqualTo(viewport.bottom + .5));
          expect(rect.bottom, greaterThan(viewport.top));
          if (viewport.height >= rect.height + 100) {
            expect(rect.top, greaterThanOrEqualTo(viewport.top - .5));
          }
        }
        final scroll = tester.state<ScrollableState>(
          find
              .descendant(
                of: find.byType(HistoryStageScrollView),
                matching: find.byType(Scrollable),
              )
              .first,
        );
        scroll.position.jumpTo(scroll.position.maxScrollExtent);
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
      }
    });
  }

  testWidgets(
    'a delayed artist lookup leaves the chart usable and keeps focus',
    (tester) async {
      _size(tester, const Size(1280, 800));
      final pending = Completer<HistoryDeepPageResponse>();
      var highlights = 0;
      await tester.pumpWidget(
        _harness(
          const HistoryClockPage(),
          fetch: (scope, kind, {required todayLocalDate}) async {
            if (kind is HistoryDeepPageKindArtistLeaders) {
              highlights++;
              return pending.future;
            }
            return _fetch(scope, kind, todayLocalDate: todayLocalDate);
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Hour 21 track'), findsOneWidget);
      expect(find.byType(HistoryArtistHighlight), findsNothing);
      final dial = tester.widget<HistoryPlot>(
        find.descendant(
          of: find.byType(HistoryHourDial),
          matching: find.byType(HistoryPlot),
        ),
      );
      expect(dial.describe(21), '21:00 · 12 plays · Night 100%');
      final night = _action((a) => a.label.startsWith('Night · 21:00–23:00'));
      expect(tester.widget<HistoryAction>(night).label, contains('17 plays'));
      expect(tester.widget<HistoryAction>(night).selected, isTrue);
      await tester.ensureVisible(night);
      await tester.pumpAndSettle();
      final target = find
          .descendant(of: night, matching: find.byType(GestureDetector))
          .first;
      Focus.of(tester.element(target)).requestFocus();
      await tester.pump();
      final focus = tester.binding.focusManager.primaryFocus;
      expect(focus, isNotNull);
      pending.complete(
        const HistoryDeepPageResponse(
          payload: HistoryDeepPagePayloadArtistLeaders(value: {4: _lead}),
        ),
      );
      await tester.pumpAndSettle();
      expect(highlights, 1);
      expect(tester.binding.focusManager.primaryFocus, same(focus));
      expect(
        _action((a) => a.label.contains('Top artist · Weekday Artist')),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('retrying artist highlights does not reload the activity chart', (
    tester,
  ) async {
    _size(tester, const Size(1280, 800));
    var activities = 0;
    var highlights = 0;
    await tester.pumpWidget(
      _harness(
        const HistoryActivityPage(),
        fetch: (scope, kind, {required todayLocalDate}) async {
          if (kind is HistoryDeepPageKindArtistLeaders) {
            if (++highlights == 1) throw StateError('Unavailable credits');
          } else {
            activities++;
          }
          return _fetch(scope, kind, todayLocalDate: todayLocalDate);
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byType(HistoryWeekHeatmap), findsOneWidget);
    expect(find.byType(HistoryArtistHighlight), findsNothing);
    await tester.ensureVisible(find.text('Retry'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(activities, 1);
    expect(highlights, 2);
    expect(find.byType(HistoryArtistHighlight), findsNWidgets(2));
    expect(find.text('Retry'), findsNothing);
  });

  testWidgets(
    'Chinese chart and page controls announce the correct destination',
    (tester) async {
      _size(tester, const Size(1280, 800));
      const zh = Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans');
      final changes = StreamController<String>.broadcast(sync: true);
      addTearDown(changes.close);
      var refreshing = false;

      Future<void> show(Widget child) async {
        await tester.pumpWidget(
          _harness(
            child,
            locale: zh,
            historyChanges: changes.stream,
            fetch: (scope, kind, {required todayLocalDate}) async {
              if (kind is HistoryDeepPageKindTaste && refreshing) {
                return HistoryDeepPageResponse(
                  payload: HistoryDeepPagePayloadTaste(
                    value: _taste.copyWith(
                      releaseYears: _taste.releaseYears.skip(1).toList(),
                    ),
                  ),
                );
              }
              return _fetch(scope, kind, todayLocalDate: todayLocalDate);
            },
          ),
        );
        await tester.pumpAndSettle();
        expect(
          _action((a) => a.label.contains('上一首') || a.label.contains('下一首')),
          findsNothing,
        );
      }

      await show(const HistoryClockPage());
      await _activate(
        tester,
        _action((a) => a.label == '下一小时 · 22:00'),
        LogicalKeyboardKey.enter,
      );
      expect(find.text('Hour 22 track'), findsOneWidget);
      changes.add('a');
      await tester.pumpAndSettle();
      expect(find.text('Hour 22 track'), findsOneWidget);
      expect(_action((a) => a.label == '上一小时 · 21:00'), findsOneWidget);
      await show(const HistoryTastePage());
      await _activate(
        tester,
        _action((a) => a.label == '下一年 · 2024'),
        LogicalKeyboardKey.enter,
      );
      refreshing = true;
      changes.add('a');
      await tester.pumpAndSettle();
      expect(find.text('Record 2024'), findsOneWidget);
      expect(_action((a) => a.label == '上一年 · 2007'), findsOneWidget);
      await show(const HistoryCalendarPage());
      await _activate(
        tester,
        _action((a) => a.label.startsWith('2026年4月 ·')),
        LogicalKeyboardKey.enter,
      );
      expect(_action((a) => a.label == '下个月 · 2026年5月'), findsOneWidget);
      expect(_action((a) => a.label == '上个月 · 2026年3月'), findsOneWidget);
      expect(_action((a) => a.label.startsWith('下一页 · 2 /')), findsOneWidget);
    },
  );

  testWidgets('activity toggles units and paginates a session by keyboard', (
    tester,
  ) async {
    _size(tester, const Size(1280, 800));
    await tester.pumpWidget(_harness(const HistoryActivityPage()));
    await tester.pumpAndSettle();
    await _activate(
      tester,
      _action((a) => a.label == 'Hours'),
      LogicalKeyboardKey.space,
    );
    expect(find.bySemanticsLabel('Listening time, 45 minutes'), findsOneWidget);
    expect(
      tester.widget<HistoryColumns>(find.byType(HistoryColumns)).items[3].value,
      closeTo(2720000 / 3600000, .001),
    );
    await _activate(
      tester,
      _action((a) => a.expanded == false),
      LogicalKeyboardKey.enter,
    );
    expect(find.text('Session track 0'), findsOneWidget);
    expect(find.text('Session track 6'), findsNothing);
    await _activate(
      tester,
      _action((a) => a.label.startsWith('Next page · 2 /')),
      LogicalKeyboardKey.enter,
    );
    expect(find.text('Session track 6'), findsOneWidget);
    expect(find.text('Session track 0'), findsNothing);
  });

  for (final size in const [Size(390, 844), Size(320, 128), Size(120, 540)]) {
    testWidgets('deep-linked day starts with the date visible at $size', (
      tester,
    ) async {
      _size(tester, size);
      $router.update(
        '/history/calendar',
        const HistoryCalendarParameter(selectedDate: '2026-04-05'),
      );
      addTearDown(() => $router.update('/library', null));
      await tester.pumpWidget(_harness(const HistoryCalendarPage()));
      await tester.pumpAndSettle();
      final pane = find.byType(DetailPane).at(1);
      final scroll = find
          .ancestor(of: pane, matching: find.byType(Scrollable))
          .first;
      final viewport = tester.getRect(scroll);
      final top = tester.getTopLeft(pane).dy;
      expect(top, greaterThanOrEqualTo(viewport.top - .5));
      expect(top, lessThan(viewport.top + 12));
      expect(find.text('2026-04-05 track 0'), findsOneWidget);
    });
  }

  testWidgets(
    'a new listen updates the visible calendar log without opening a month',
    (tester) async {
      _size(tester, const Size(1280, 800));
      final changes = StreamController<String>.broadcast(sync: true);
      addTearDown(changes.close);
      var revision = 0;
      final requested = <String?>[];
      await tester.pumpWidget(
        _harness(
          const HistoryCalendarPage(),
          historyChanges: changes.stream,
          fetch: (scope, kind, {required todayLocalDate}) async {
            final date = (kind as HistoryDeepPageKindCalendar).selectedDate;
            requested.add(date);
            final result = _calendar(date);
            final selected = result.selectedDay!;
            return HistoryDeepPageResponse(
              payload: HistoryDeepPagePayloadCalendar(
                value: result.copyWith(
                  selectedDay: () => selected.copyWith(
                    events: [
                      selected.events.first.copyWith(
                        title: 'First event $revision',
                      ),
                      ...selected.events.skip(1),
                    ],
                  ),
                ),
              ),
            );
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('First event 0'), findsOneWidget);
      expect(
        find.bySemanticsLabel(
          RegExp(r'^Plays, 10\s+Listening time, 27 minutes$'),
        ),
        findsOneWidget,
      );
      final month = _action((a) => a.label.startsWith('Apr 2026'));
      final original = tester.element(month);
      revision++;
      changes.add('a');
      await tester.pumpAndSettle();
      expect(requested, [null, '2026-04-05']);
      expect(tester.element(month), same(original));
      expect(find.text('First event 1'), findsOneWidget);
      expect(find.text('First event 0'), findsNothing);
    },
  );

  testWidgets(
    'day selection requests only that local date and ignores stale replies',
    (tester) async {
      _size(tester, const Size(1280, 800));
      final lookups = <HistoryPeriodScope>[];
      final delayed = Completer<HistoryDeepPageResponse>();
      await tester.pumpWidget(
        _harness(
          const HistoryCalendarPage(),
          fetch: (scope, kind, {required todayLocalDate}) async {
            lookups.add(scope);
            if (scope is HistoryPeriodScopeCustom &&
                scope.startDate == '2026-04-01') {
              return delayed.future;
            }
            return _fetch(scope, kind, todayLocalDate: todayLocalDate);
          },
        ),
      );
      await tester.pumpAndSettle();
      await _activate(
        tester,
        _action((a) => a.label.startsWith('Apr 2026')),
        LogicalKeyboardKey.enter,
      );
      final grid = tester.widget<HistoryMonthGrid>(
        find.byType(HistoryMonthGrid),
      );
      grid.onSelected!('2026-04-01');
      await tester.pump();
      grid.onSelected!('2026-04-04');
      await tester.pumpAndSettle();
      expect(lookups, [
        const HistoryPeriodScopeYear(year: 2026),
        const HistoryPeriodScopeCustom(
          startDate: '2026-04-01',
          endDate: '2026-04-01',
        ),
        const HistoryPeriodScopeCustom(
          startDate: '2026-04-04',
          endDate: '2026-04-04',
        ),
      ]);
      delayed.complete(
        await _fetch(
          lookups[1],
          const HistoryDeepPageKindCalendar(selectedDate: '2026-04-01'),
          todayLocalDate: '2026-12-15',
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('2026-04-04 track 0'), findsOneWidget);
      expect(find.text('2026-04-01 track 0'), findsNothing);
    },
  );

  testWidgets(
    'a partial month restricts semantics and keyboard to elapsed dates',
    (tester) async {
      String? selected;
      await tester.pumpWidget(
        _harness(
          Center(
            child: SizedBox(
              width: 320,
              child: HistoryMonthGrid(
                month: DateTime.utc(2026, 4),
                firstDay: 4,
                lastDay: 5,
                days: _days,
                onSelected: (day) => selected = day,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final start = find.semantics.byValue(RegExp('Apr 4.*4 plays'));
      expect(start.evaluate(), hasLength(1));
      tester.semantics.increase(start);
      await tester.pumpAndSettle();
      final end = find.semantics.byValue(RegExp('Apr 5.*10 plays'));
      expect(end.evaluate(), hasLength(1));
      tester.semantics.tap(end);
      expect(selected, '2026-04-05');
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyEvent(LogicalKeyboardKey.home);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(selected, '2026-04-04');
    },
  );

  testWidgets(
    'clock wedges select exact hours and the ring selects daypart peaks',
    (tester) async {
      _size(tester, const Size(760, 700));
      final counts = List.filled(24, 0)
        ..[9] = 8
        ..[19] = 4
        ..[21] = 4;
      final selections = <int>[];
      await tester.pumpWidget(
        _harness(
          Center(
            child: SizedBox(
              width: 600,
              child: HistoryHourDial(
                height: 480,
                hourlyPlays: counts,
                onSelected: selections.add,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final center = tester.getCenter(find.byType(HistoryHourDial));
      await tester.tapAt(center);
      await tester.tapAt(center + const Offset(132, 10));
      await tester.tapAt(center + const Offset(193, 0));
      await tester.tapAt(center + const Offset(-221, -52));
      expect(selections, [6, 9, 19]);
      final value = find.semantics.byValue(
        RegExp('09:00.*8 plays.*Morning.*50%'),
      );
      expect(value.evaluate(), hasLength(1));
      tester.semantics.increase(value);
      await tester.pumpAndSettle();
      tester.semantics.tap(
        find.semantics.byValue(RegExp('10:00.*Morning.*50%')),
      );
      expect(selections.last, 10);
    },
  );

  testWidgets(
    'hour details use the cached peak and skip queries for silent hours',
    (tester) async {
      _size(tester, const Size(1280, 800));
      final requests = <int?>[];
      var artistQueries = 0;
      await tester.pumpWidget(
        _harness(
          const HistoryClockPage(),
          fetch: (scope, kind, {required todayLocalDate}) async {
            if (kind is HistoryDeepPageKindArtistLeaders) {
              artistQueries++;
              expect(kind.grouping, HistoryArtistGrouping.dayparts);
            } else {
              requests.add((kind as HistoryDeepPageKindClock).selectedHour);
            }
            return _fetch(scope, kind, todayLocalDate: todayLocalDate);
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Hour 21 track'), findsOneWidget);
      for (final hour in [22, 23, 21]) {
        tester
            .widget<HistoryHourDial>(find.byType(HistoryHourDial))
            .onSelected!(hour);
        await tester.pumpAndSettle();
        expect(
          find.text(hour == 23 ? 'No plays at this hour' : 'Hour $hour track'),
          findsOneWidget,
        );
      }
      expect(requests, [null, 22]);
      expect(artistQueries, 1);
    },
  );

  testWidgets(
    'the first and last skip tiles remain selectable next to the scrollbar',
    (tester) async {
      const size = Size(96, 560);
      _size(tester, size);
      await tester.pumpWidget(
        _harness(const HistoryHabitsPage(), reduced: true),
      );
      await tester.pumpAndSettle();
      final band = find.byType(HistorySkipPositions);
      await tester.ensureVisible(band);
      await tester.pumpAndSettle();
      final plotFinder = find.descendant(
        of: band,
        matching: find.byType(HistoryPlot),
      );
      final plot = tester.widget<HistoryPlot>(plotFinder);
      expect(plot.describe(0), contains('67% of measured skips'));
      expect(
        find.bySemanticsLabel(RegExp('Skips in the first 30 seconds, 75%')),
        findsOneWidget,
      );
      final outerMargin = switch (defaultTargetPlatform) {
        TargetPlatform.iOS || TargetPlatform.android => 4,
        _ => 14,
      };
      expect(tester.getRect(band).right, size.width - outerMargin);
      final plotMargin = defaultTargetPlatform == TargetPlatform.iOS
          ? 10
          : outerMargin;
      expect(tester.getRect(plotFinder).right, size.width - plotMargin);
      for (final index in [0, 39]) {
        final rect = tester.getRect(plotFinder);
        await tester.tapAt(
          rect.topLeft + Offset(rect.width * (index + .5) / 40, 16),
        );
        await tester.pumpAndSettle();
        expect(find.text(plot.describe(index)), findsOneWidget);
      }
      expect(tester.takeException(), isNull);
    },
    variant: TargetPlatformVariant({
      TargetPlatform.macOS,
      TargetPlatform.windows,
      TargetPlatform.iOS,
      TargetPlatform.android,
    }),
  );

  testWidgets(
    'skip hit positions follow desktop resizing across the narrow gutter',
    (tester) async {
      _size(tester, const Size(1280, 800));
      await tester.pumpWidget(
        _harness(const HistoryHabitsPage(), reduced: true),
      );
      const sizes = [
        Size(1280, 800),
        Size(651, 680),
        Size(650, 680),
        Size(201, 560),
        Size(200, 560),
        Size(199, 560),
        Size(96, 560),
        Size(390, 844),
        Size(1280, 800),
      ];
      for (final (i, size) in sizes.indexed) {
        tester.view.physicalSize = size;
        await tester.pumpAndSettle();
        final band = find.byType(HistorySkipPositions);
        await tester.ensureVisible(band);
        await tester.pumpAndSettle();
        final chart = find.descendant(
          of: band,
          matching: find.byType(HistoryPlot),
        );
        final plot = tester.widget<HistoryPlot>(chart);
        final rect = tester.getRect(chart);
        final index = i.isEven ? 39 : 0;
        await tester.tapAt(
          rect.topLeft + Offset(rect.width * (index + .5) / 40, 20),
        );
        await tester.pumpAndSettle();
        expect(
          find.text(plot.describe(index)),
          findsOneWidget,
          reason: '$size',
        );
        expect(tester.takeException(), isNull, reason: '$size');
      }
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'source disclosure is a single spoken control that accepts space',
    (tester) async {
      _size(tester, const Size(1280, 800));
      await tester.pumpWidget(
        _harness(const HistoryHabitsPage(), reduced: true),
      );
      await tester.pumpAndSettle();
      final button = _action((a) => a.label.startsWith('Album, '));
      expect(
        find.semantics.byLabel(RegExp('Album, .*70.6%.*83.3%')).evaluate(),
        hasLength(1),
      );
      final stats = find.byKey(const ValueKey('history-source-statistics'));
      Finder entry(String text) => find.descendant(
        of: stats,
        matching: find.text(text, findRichText: true),
      );
      expect(stats, findsNothing);
      await _activate(tester, button, LogicalKeyboardKey.space);
      expect(tester.widget<HistoryAction>(button).expanded, isTrue);
      expect(stats, findsOneWidget);
      for (final caption in ['plays', 'of all plays', 'played through']) {
        expect(entry(caption), findsOneWidget);
      }
      for (final number in ['12', '71%', '83%']) {
        expect(entry(number), findsOneWidget);
      }
      expect(
        find.descendant(of: stats, matching: find.byType(Opacity)),
        findsNothing,
      );
      final metric = tester.widget<Text>(
        find.descendant(of: stats, matching: find.text('83%')),
      );
      final metro = HistoryMetro.of(tester.element(stats));
      expect(metric.style!.color, metro.accent);
      expect(metric.style!.fontSize, 30);
      final percent = (metric.textSpan! as TextSpan).children!.single;
      expect(percent.style!.fontSize, 18);
      expect(percent.style!.color, metro.muted);
      expect(
        find.semantics.byLabel(RegExp('Album, .*70.6%.*83.3%')).evaluate(),
        hasLength(1),
      );
      expect(find.semantics.byLabel('83%').evaluate(), isEmpty);
      final next = _action((a) => a.label.startsWith('Playlist, '));
      await _activate(tester, next, LogicalKeyboardKey.enter);
      expect(tester.widget<HistoryAction>(button).expanded, isFalse);
      expect(tester.widget<HistoryAction>(next).expanded, isTrue);
      expect(stats, findsOneWidget);
      expect(entry('71%'), findsNothing);
      expect(entry('29%'), findsOneWidget);
      expect(entry('40%'), findsOneWidget);
      await _activate(tester, next, LogicalKeyboardKey.space);
      expect(tester.widget<HistoryAction>(next).expanded, isFalse);
      expect(stats, findsNothing);
    },
  );

  testWidgets('source metrics enter at 40 ms intervals and settle in one row', (
    tester,
  ) async {
    _size(tester, const Size(1440, 900));
    // The Flutter test font uses a full em even for spaces and narrow
    // letters. Leave room for all three captions in this one-row check.
    await tester.pumpWidget(_harness(const HistoryHabitsPage(), scale: .8));
    await tester.pumpAndSettle();
    final button = _action((a) => a.label.startsWith('Album, '));
    await tester.tap(button);
    await tester.pump();
    final stats = find.byKey(const ValueKey('history-source-statistics'));
    final groups = find.descendant(of: stats, matching: find.byType(Opacity));
    double opacity(int i) => tester.widget<Opacity>(groups.at(i)).opacity;
    await tester.pump(const Duration(milliseconds: 20));
    expect(opacity(0), greaterThan(0));
    expect(opacity(1), 0);
    expect(opacity(2), 0);
    await tester.pump(const Duration(milliseconds: 40));
    expect(opacity(1), greaterThan(0));
    expect(opacity(2), 0);
    await tester.pump(const Duration(milliseconds: 40));
    expect(opacity(2), greaterThan(0));
    await tester.pumpAndSettle();
    for (var i = 0; i < 3; ++i) {
      expect(opacity(i), 1);
      if (i > 0) {
        expect(
          tester.getTopLeft(groups.at(i)).dy,
          tester.getTopLeft(groups.first).dy,
        );
        expect(
          tester.getTopLeft(groups.at(i)).dx -
              tester.getTopRight(groups.at(i - 1)).dx,
          closeTo(32, .1),
        );
      }
    }
    expect(tester.getSize(stats).height, closeTo(86, .1));
    expect(tester.takeException(), isNull);
  });

  testWidgets('narrow Chinese source details wrap and retain skip coverage', (
    tester,
  ) async {
    _size(tester, const Size(120, 540));
    await tester.pumpWidget(
      _harness(
        const HistoryHabitsPage(),
        reduced: true,
        scale: 2,
        locale: const Locale.fromSubtags(
          languageCode: 'zh',
          scriptCode: 'Hans',
        ),
      ),
    );
    await tester.pumpAndSettle();
    final button = _action((a) => a.label.startsWith('专辑, '));
    await _activate(tester, button, LogicalKeyboardKey.enter);
    final stats = find.byKey(const ValueKey('history-source-statistics'));
    double top(String text) => tester
        .getTopLeft(find.descendant(of: stats, matching: find.text(text)))
        .dy;
    expect(top('播放次数'), lessThan(top('占总播放次数')));
    expect(top('占总播放次数'), lessThan(top('听完')));
    final band = find.byType(HistorySkipPositions);
    await tester.ensureVisible(band);
    await tester.pumpAndSettle();
    final plot = tester.widget<HistoryPlot>(
      find.descendant(of: band, matching: find.byType(HistoryPlot)),
    );
    expect(plot.onSelected, isNull);
    expect(plot.count, 40);
    expect(plot.describe(39), contains('歌曲进度 97.5% 至 100%'));
    expect(plot.describe(39), contains('33%'));
    expect(find.text('共跳过 4 次，其中 3 次有歌曲时长。'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'calendar preserves silent-year viewport on refresh and keeps year navigation enabled',
    (tester) async {
      _size(tester, const Size(1280, 800));
      final changes = StreamController<String>.broadcast(sync: true);
      addTearDown(changes.close);
      final scope = _Scope(historyChanges: changes.stream);
      scope.setScope(
        const HistoryPeriodScopeCustom(
          startDate: '2025-01-01',
          endDate: '2026-12-31',
        ),
      );
      scope.setSelectedCalendarDate('2025-06-15');
      var calls = 0;
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider(
              create: (_) => ScreenSizeProvider.withWriter(
                null,
                (_) async {},
                persistenceEnabled: false,
              ),
            ),
            ChangeNotifierProvider(
              create: (context) => ResponsiveProvider(
                context.read<ScreenSizeProvider>(),
                () async => null,
              ),
            ),
            ChangeNotifierProvider<HistoryScopeProvider>.value(value: scope),
            Provider<HistoryDetailQuery>.value(
              value: (s, kind, {required todayLocalDate}) async {
                calls++;
                final date = (kind as HistoryDeepPageKindCalendar).selectedDate;
                return HistoryDeepPageResponse(
                  payload: HistoryDeepPagePayloadCalendar(
                    value: _calendar(date ?? '2025-06-15'),
                  ),
                );
              },
            ),
          ],
          child: const FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: HistoryCalendarPage(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('2025'), findsWidgets);
      // Background refresh must preserve the silent-year viewport.
      final beforeCalls = calls;
      changes.add('a');
      await tester.pumpAndSettle();
      expect(calls, greaterThan(beforeCalls));
      expect(find.textContaining('Jun 2025'), findsWidgets);
      // Expand the silent year, then actually navigate to the year with plays.
      final yearView = _action((a) => a.label == 'Calendar · 2025');
      await tester.ensureVisible(yearView);
      await tester.pumpAndSettle();
      await tester.tap(yearView);
      await tester.pumpAndSettle();
      final nextYear = _action((a) => a.label == 'Next year · 2026');
      await tester.ensureVisible(nextYear);
      await tester.pumpAndSettle();
      await tester.tap(nextYear);
      await tester.pumpAndSettle();
      final visibleMonths = tester
          .widgetList<HistoryMonthGrid>(find.byType(HistoryMonthGrid))
          .map((grid) => grid.month);
      expect(visibleMonths, [
        for (var i = 1; i <= 12; i++) DateTime.utc(2026, i),
      ]);
      expect(_action((a) => a.label.startsWith('Apr 2026 ·')), findsOneWidget);
      expect(_action((a) => a.label.startsWith('Jun 2025 ·')), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );
}
