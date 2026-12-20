import 'dart:async';

import 'package:clock/clock.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app;
import '../providers/history_scope.dart';
import '../providers/linux_custom_window_controls.dart';
import '../providers/request_capabilities.dart';
import '../providers/responsive_providers.dart';
import '../providers/router_path.dart';
import '../screens/history/details/history_skip_positions.dart';
import '../screens/history/history_home.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/overview/history_overview.dart';
import '../screens/history/widgets/history_charts.dart';
import '../screens/history/widgets/history_metro.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../utils/router/history.dart';
import '../utils/router/navigation.dart';
import '../widgets/navigation_bar/navigation_bar.dart';
import '../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';
import '../widgets/smooth_horizontal_scroll.dart';

class _Offline extends Fake implements RequestCapabilities {
  @override
  String? get recordId => null;

  @override
  RequestCapability get historyOverviewCoreRequest =>
      const RequestCapabilityAvailable();

  @override
  RequestCapability get historyOverviewLazyRequest =>
      const RequestCapabilityAvailable();

  @override
  RequestCapability get historyJumpListRequest =>
      const RequestCapabilityHidden();

  @override
  RequestCapability get cosmosInitRequest => const RequestCapabilityHidden();

  @override
  RequestCapability get historyArtworkRequest =>
      const RequestCapabilityHidden();
}

const historyYear = HistoryPeriodScopeYear(year: 2026);

final overviewCore = HistoryOverviewCoreResponse(
  resolvedRange: const HistoryComparableRange(
    current: HistoryDateRange(startDate: '2026-01-01', endDate: '2026-12-08'),
    previous: HistoryDateRange(startDate: '2025-01-01', endDate: '2025-12-08'),
  ),
  plays: 4513,
  listenedMs: 1107540000,
  completedPlays: 3800,
  skippedPlays: 425,
  partialPlays: 288,
  activeDays: 255,
  uniqueTracks: 463,
  uniqueArtists: 156,
  uniqueAlbums: 248,
  prevPlays: 3295,
  prevListenedMs: 932100000,
  prevCompletedPlays: 2540,
  playsDeltaPct: 37,
  listenedMsDeltaPct: 18.82,
  topArtists: [
    for (int i = 0; i < 20; i++)
      HistoryArtistChartEntry(
        artistKey: 'artist:$i',
        name: i == 0 ? 'Kaytranada' : 'Artist $i',
        plays: 338 - i * 14,
        listenedMs: 720000,
        rank: i + 1,
        isNewEver: false,
      ),
  ],
  topAlbums: const [
    HistoryAlbumChartEntry(
      albumKey: 'album:1',
      title: '99.9%',
      artist: 'Kaytranada',
      plays: 122,
      listenedMs: 720000,
      rank: 1,
      isNewEver: false,
    ),
  ],
  topTracks: [
    for (final (i, name) in [
      'Apricots',
      'Midnight City',
      'Twilight',
      'Tadow',
      'Heartbeat',
      'Black Sands',
      'When the nights turn longer than the days — extended instrumental version',
      'Archangel',
      'Le soleil',
      'Ritual',
    ].indexed)
      HistoryTrackChartEntry(
        trackKey: 'track:$i',
        title: name,
        artist: i == 0 ? 'Bicep' : 'Artist $i',
        album: 'Album $i',
        plays: 48 - i * 3,
        listenedMs: 5400000,
        rank: i + 1,
        rankDelta: 4 - i,
        isNewEver: i == 3,
      ),
  ],
  spread: const HistorySpreadSummary(
    artistCredits: 5320,
    newArtistPlaysPct: 28.5,
    prevNewArtistPlaysPct: 35.1,
    prevTopFiveArtistsPct: 39.4,
    newPlays: 902,
    returningPlays: 3611,
    newPlaysPct: 20,
    returningPlaysPct: 80,
    newTracks: 100,
    returningTracks: 363,
    newArtists: 45,
    returningArtists: 111,
    newArtistsPct: 29,
    returningArtistsPct: 71,
  ),
);

List<HistoryCalendarDayCell> _days(int year) => [
  for (int i = 0; i < 342; i++)
    if (i % 4 != 1)
      HistoryCalendarDayCell(
        localDate: formatLocalDate(DateTime.utc(year, 1, 1 + i)),
        plays: 1 + ((i * 23 + year) % (20 + i ~/ 17)),
        listenedMs: i * 12400,
        quantile: 1 + (i * 33 % 5).clamp(0, 3),
      ),
];

List<HistorySoundWorldShare> _sectors(int offset) => [
  for (final (i, plays) in [32 + offset, 24, 17, 15 - offset, 7, 5].indexed)
    HistorySoundWorldShare(
      sectorId: 'world_$i',
      plays: plays,
      listenedMs: 360000,
      sharePct: plays.toDouble(),
    ),
];

final overviewBreakdown = HistoryOverviewLazyResponse(
  activeDays: 255,
  longestStreak: 21,
  peakHour: 21,
  previousPeakHour: 18,
  previousLongestStreak: 18,
  previousSoundWorldShares: _sectors(6),
  hourlyPlays: [
    63,
    45,
    23,
    18,
    8,
    27,
    84,
    168,
    262,
    238,
    236,
    194,
    231,
    212,
    136,
    147,
    171,
    200,
    240,
    276,
    369,
    551,
    389,
    225,
  ],
  dayparts: [
    for (final (name, start, end, plays) in [
      ('Late Night', 0, 4, 157),
      ('Morning', 5, 11, 1209),
      ('Afternoon', 12, 16, 897),
      ('Evening', 17, 20, 1085),
      ('Night', 21, 23, 1165),
    ])
      HistoryDaypartSummary(
        name: name,
        startHour: start,
        endHour: end,
        plays: plays,
        sharePct: 100 * plays / 4513,
      ),
  ],
  soundWorldShares: _sectors(0),
  soundWorldTimeline: [
    for (int i = 0; i < 12; i++)
      HistorySoundWorldTimeBucket(
        bucketLabel: '2026-${(i + 1).toString().padLeft(2, '0')}',
        sectors: _sectors((i * 19) % 14),
      ),
  ],
  days: _days(2026),
  previousDays: _days(2025),
  totalSessions: 747,
  previousSessions: 607,
  skipBand: const [
    54,
    50,
    43,
    35,
    29,
    23,
    20,
    15,
    15,
    15,
    12,
    11,
    10,
    10,
    9,
    9,
    7,
    7,
    6,
    6,
    5,
    4,
    4,
    3,
    3,
    2,
    1,
    1,
    1,
    1,
    1,
    0,
    1,
    0,
    1,
    0,
    1,
    2,
    3,
    5,
  ],
  skipRoute: const [
    49,
    41,
    35,
    31,
    26,
    18,
    31,
    23,
    21,
    18,
    16,
    14,
    13,
    10,
    8,
    8,
    7,
    6,
    6,
    5,
    5,
    4,
    3,
    3,
    2,
    1,
    2,
    1,
    1,
    1,
    1,
    0,
    1,
    0,
    0,
    14,
  ],
  completionRate: 84.2,
  skipRate: 9.4,
  medianSkipMs: 32000,
  topSourceContext: HistoryPlaySourceContext.album,
);

/// Exercise the actual grid, chrome insets and stateful scope with no IPC.
Widget overviewHarness(
  Widget child, {
  Stream<String>? historyChanges,
  double scale = 1,
  bool reduced = false,
  bool highContrast = false,
  Locale locale = const Locale('en'),
  String? force,
  FluentThemeData? theme,
}) {
  return MultiProvider(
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
          () async => force,
        ),
      ),
      ChangeNotifierProvider(
        create: (_) => HistoryScopeProvider(
          initialScope: historyYear,
          initialLibraryRecordId: 'current',
          historyChanges: historyChanges,
        ),
      ),
      ChangeNotifierProvider(
        create: (_) => RequestCapabilitiesProvider(
          initial: _Offline(),
          changes: const Stream.empty(),
        ),
      ),
    ],
    child: FluentApp(
      locale: locale,
      theme: theme ?? FluentThemeData(brightness: Brightness.dark),
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Builder(
        builder: (context) => MediaQuery(
          data: MediaQuery.of(context).copyWith(
            textScaler: TextScaler.linear(scale),
            disableAnimations: reduced,
            highContrast: highContrast,
          ),
          child: child,
        ),
      ),
    ),
  );
}

Widget overview({bool pending = false}) => HistoryOverview(
  scope: historyYear,
  todayLocalDate: '2026-12-08',
  core: overviewCore,
  breakdown: pending ? null : overviewBreakdown,
);

Widget _home({
  required HistoryOverviewQuery<HistoryOverviewCoreResponse> core,
  required HistoryOverviewQuery<HistoryOverviewLazyResponse> lazy,
  Stream<String>? historyChanges,
  double scale = 1,
}) => overviewHarness(
  MultiProvider(
    providers: [
      Provider<HistoryOverviewQuery<HistoryOverviewCoreResponse>>.value(
        value: core,
      ),
      Provider<HistoryOverviewQuery<HistoryOverviewLazyResponse>>.value(
        value: lazy,
      ),
    ],
    child: const HistoryHomePage(),
  ),
  historyChanges: historyChanges,
  reduced: true,
  scale: scale,
);

Finder _action(String label) => find.byWidgetPredicate(
  (widget) => widget is HistoryAction && widget.label == label,
);

void main() {
  test('history captions use the actual counts in both languages', () async {
    final en = await AppLocalizations.delegate.load(const Locale('en'));
    final zh = await AppLocalizations.delegate.load(
      const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
    );
    expect(
      en.historyWorldIncreased('Ambient', 1, '2025'),
      contains('1 point since'),
    );
    expect(
      en.historyWorldIncreased('Ambient', 2, '2025'),
      contains('2 points since'),
    );
    expect(en.historyPointsDelta('−1', 1), '−1 pt');
    expect(en.historyPointsDelta('+2', 2), '+2 pts');
    expect(en.historyEntityPlaysIn('2026', 1), 'play in 2026');
    expect(en.historySkipBandSample(1, 3), contains('1 of 3 skips has'));
    expect(
      en.historyTracksNew(1, 3, '2025'),
      '1 of these 3 is new since 2025.',
    );
    expect(en.historyTracksFamiliar(1, '2025'), 'You also played it in 2025.');
    expect(en.historyTileTopTracks(5), 'Top 5 tracks');
    expect(en.historyTileTopTracksNote(1), endsWith('one track'));
    expect(zh.historyTileTopTracks(2), '前 2 首歌曲');
    expect(zh.historyPointsDelta('−1', 1), '−1 个百分点');
    expect(zh.historyTracksLegend('80%', 2), '前 2 首歌曲占总播放的 80%');
  });

  testWidgets('one listen never announces a ranking of five tracks', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1865, 1031);
    addTearDown(tester.view.reset);
    final core = overviewCore.copyWith(
      plays: 1,
      uniqueTracks: 1,
      uniqueAlbums: 1,
      uniqueArtists: 1,
      topTracks: [overviewCore.topTracks.first.copyWith(plays: 1)],
      topAlbums: [overviewCore.topAlbums.first.copyWith(plays: 1)],
      topArtists: [overviewCore.topArtists.first.copyWith(plays: 1)],
    );
    await tester.pumpWidget(
      overviewHarness(
        HistoryOverview(
          scope: historyYear,
          todayLocalDate: '2026-12-08',
          core: core,
          breakdown: overviewBreakdown.copyWith(totalSessions: 1),
        ),
        reduced: true,
      ),
    );
    await tester.pumpAndSettle();
    final track = tester.widget<HistoryAction>(
      find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label.startsWith('Top track,'),
      ),
    );
    expect(track.label, contains('top track makes up 100% of plays'));
    expect(
      find.bySemanticsLabel(RegExp('Top 5 tracks', caseSensitive: false)),
      findsNothing,
    );
    expect(find.text('1 Album'), findsWidgets);
    expect(find.text('Session'), findsWidgets);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'a tile keeps a pending press and keyboard focus when a mouse connects',
    (tester) async {
      var presses = 0;
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await tester.pumpWidget(
        FluentApp(
          home: Center(
            child: HistoryAction(
              label: 'Top artist',
              tooltip: 'Kaytranada',
              focusNode: focus,
              onPressed: () => presses++,
              pressure: false,
              child: const SizedBox.square(dimension: 180),
            ),
          ),
        ),
      );
      focus.requestFocus();
      await tester.pumpAndSettle();
      final point = tester.getCenter(_action('Top artist'));
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      // A down event can be the first indication that a mouse is present.
      await mouse.down(point);
      await tester.pump(const Duration(milliseconds: 80));
      await mouse.up();
      await tester.pump();
      expect(presses, 1);
      expect(focus.hasPrimaryFocus, isTrue);

      await mouse.moveTo(point + const Offset(20, 0));
      await tester.pump();
      await mouse.down(point);
      await tester.pump(const Duration(milliseconds: 120));
      await mouse.up();
      await mouse.removePointer();
      await tester.pumpAndSettle();
      expect(presses, 2);
      expect(focus.hasPrimaryFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(presses, 3);
      final touch = await tester.startGesture(point);
      await tester.pump(const Duration(milliseconds: 80));
      await touch.up();
      await tester.pumpAndSettle();
      expect(presses, 4);
    },
  );

  for (final size in [
    const Size(1280, 720),
    const Size(820, 618),
    const Size(651, 534),
  ]) {
    testWidgets('high contrast leaves full space for the tile group at $size', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        overviewHarness(overview(), highContrast: true, reduced: true),
      );
      await tester.pumpAndSettle();
      final heading = tester.getRect(find.text('Listening'));
      final value = tester.getRect(find.text('307 h 39'));
      expect(value.top, greaterThanOrEqualTo(heading.bottom));
      expect(find.byType(SmoothHorizontalScroll), findsOneWidget);
      expect(tester.takeException(), isNull);
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
    });
  }

  testWidgets(
    'Apple captions keep optical sizes and CJK fallback text remains readable',
    (tester) async {
      const child = SizedBox(key: ValueKey('type sample'));
      HistoryMetro metro() =>
          HistoryMetro.of(tester.element(find.byWidget(child)));
      await tester.pumpWidget(overviewHarness(child));
      await tester.pumpAndSettle();
      final element = tester.element(find.byWidget(child));
      final body = metro().type(14);
      final themeBody = FluentTheme.of(element).typography.body;
      expect(body.fontFamily, themeBody?.fontFamily);
      expect(body.fontFamilyFallback, themeBody?.fontFamilyFallback);
      expect(body.fontVariations, contains(const FontVariation('opsz', 17)));
      if (defaultTargetPlatform == TargetPlatform.iOS) {
        expect(body.fontWeight, FontWeight.w400);
        expect(body.fontVariations, hasLength(1));
      }
      final title = metro().type(72, weight: FontWeight.w600);
      expect(title.fontVariations, contains(const FontVariation('opsz', 72)));

      await tester.pumpWidget(
        overviewHarness(
          child,
          theme: FluentThemeData(brightness: Brightness.light),
        ),
      );
      await tester.pumpAndSettle();
      final light = metro();
      final small = light.type(14, weight: FontWeight.w300);
      expect(small.fontVariations, [const FontVariation('opsz', 17)]);
      expect(
        light.type(72, weight: FontWeight.w600).fontVariations,
        title.fontVariations,
      );
      expect(light.secondary.a, greaterThan(light.muted.a));

      await tester.pumpWidget(
        overviewHarness(
          child,
          locale: const Locale.fromSubtags(
            languageCode: 'zh',
            scriptCode: 'Hans',
          ),
        ),
      );
      await tester.pumpAndSettle();
      final caption = metro().type(14, weight: FontWeight.w300);
      expect(caption.fontVariations, isNull);
      expect(caption.fontWeight, FontWeight.w400);
      expect(
        metro().type(72, weight: FontWeight.w200).fontVariations,
        isNotNull,
      );
      await tester.pumpWidget(overviewHarness(child, highContrast: true));
      await tester.pumpAndSettle();
      expect(metro().type(14).fontVariations, isNull);
    },
    variant: TargetPlatformVariant({TargetPlatform.iOS, TargetPlatform.macOS}),
  );

  testWidgets('the desktop panorama shares the reference type and tile grid', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1865, 1031);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      overviewHarness(
        HistoryOverview(
          scope: historyYear,
          todayLocalDate: '2026-12-08',
          core: overviewCore.copyWith(
            listenedMs: 1107537000,
            listenedMsDeltaPct: () => 38,
            playsDeltaPct: () => 35,
          ),
          breakdown: overviewBreakdown.copyWith(
            previousSessions: 632,
            busiestArtist: () => 'Kaytranada',
            peakArtist: () => 'Bicep',
          ),
        ),
        reduced: true,
      ),
    );
    await tester.pumpAndSettle();
    final title = tester.widget<Text>(find.text('Listening'));
    final hours = tester.widget<Text>(find.text('307 h 39'));
    expect(
      find.bySemanticsLabel('Listening time, 307 hours 39 minutes'),
      findsOneWidget,
    );
    expect(title.style?.fontSize, 40);
    expect(title.style?.fontWeight, FontWeight.w600);
    expect(hours.style?.fontSize, 72);
    expect(hours.style?.fontWeight, FontWeight.w200);
    expect(hours.style?.letterSpacing, closeTo(-2.16, .001));
    for (final value in [
      '+38%',
      'vs 2025, same days',
      '4,513',
      '+35%',
      '463',
      '747',
      '+18%',
    ]) {
      expect(find.text(value), findsWidgets);
    }
    final figure = tester.widget<HistoryFigure>(
      find.byWidgetPredicate((w) => w is HistoryFigure && w.value == '4,513'),
    );
    expect(figure.size, 42);
    Rect tile(String prefix) => tester.getRect(
      find
          .byWidgetPredicate(
            (w) => w is HistoryAction && w.label.startsWith('$prefix,'),
          )
          .first,
    );
    final artist = tile('Top artist');
    final album = tile('Top album');
    final track = tile('Top track');
    final pane = tester.getRect(find.byType(HistoryStageSection).first);
    expect(artist.size, const Size.square(370));
    expect(album.size, const Size.square(180));
    expect(track.size, const Size(370, 180));
    expect(album.left - artist.right, 10);
    expect(track.top - artist.bottom, 10);
    expect(artist.left - pane.left, 512);
    expect(artist.top - pane.top, 32);
    expect(find.textContaining('led by Kaytranada.'), findsOneWidget);
    expect(find.textContaining('Bicep owns this hour'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('live artist tile waits, rolls, and stops for reduced motion', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1865, 1031);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(overviewHarness(overview()));
    final artist = find.byWidgetPredicate(
      (w) => w is HistoryAction && w.label.startsWith('Top artist,'),
    );
    final faces = find.descendant(
      of: artist,
      matching: find.byType(SlideTransition),
    );
    double front() =>
        tester.widget<SlideTransition>(faces.first).position.value.dy;
    await tester.pump(const Duration(milliseconds: 6900));
    expect(front(), 0);
    await tester.pump(const Duration(milliseconds: 100));
    await tester.pump(const Duration(milliseconds: 300));
    expect(front(), inExclusiveRange(-1, 0));
    await tester.pump(const Duration(milliseconds: 300));
    expect(front(), -1);
    await tester.pumpWidget(overviewHarness(overview(), reduced: true));
    await tester.pumpAndSettle();
    expect(artist, findsOneWidget);
    expect(faces, findsNothing);
    await tester.pump(const Duration(seconds: 25));
    expect(tester.binding.hasScheduledFrame, isFalse);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'the compact skip band can open habits and keeps its count legend',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      addTearDown(tester.view.reset);
      await tester.pumpWidget(overviewHarness(overview(), reduced: true));
      await tester.pumpAndSettle();
      final band = find.byType(HistorySkipPositions);
      await tester.ensureVisible(band);
      await tester.pumpAndSettle();
      final plot = find.descendant(
        of: band,
        matching: find.byType(HistoryPlot),
      );
      final chart = tester.widget<HistoryPlot>(plot);
      expect(chart.height, 56);
      expect(chart.count, 40);
      expect(chart.onSelected, isNotNull);
      expect(chart.describe(0), contains('54 skips, 13%'));
      expect(tester.getSize(plot).width, lessThanOrEqualTo(380));
      expect(find.textContaining('425 skipped out of'), findsOneWidget);
      for (final bins in [<int>[], List.filled(40, 0)]) {
        await tester.pumpWidget(
          overviewHarness(
            HistoryOverview(
              scope: historyYear,
              todayLocalDate: '2026-12-08',
              core: overviewCore,
              breakdown: overviewBreakdown.copyWith(skipBand: bins),
            ),
            reduced: true,
          ),
        );
        await tester.pumpAndSettle();
        expect(plot, findsNothing);
        expect(find.textContaining('425 skipped out of'), findsOneWidget);
        expect(find.text('No skips in this period'), findsNothing);
        expect(
          find.text('Skip positions are unavailable without track durations.'),
          findsOneWidget,
        );
      }
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('peak changes take the short way across midnight', (
    tester,
  ) async {
    for (final (hour, prior, label) in [
      (1, 23, '2 hours later than last period (23:00)'),
      (23, 0, '1 hour earlier than last period (00:00)'),
      (22, 22, 'Same peak hour as last period'),
    ]) {
      await tester.pumpWidget(
        overviewHarness(
          HistoryOverview(
            scope: historyYear,
            todayLocalDate: '2026-12-08',
            core: overviewCore,
            breakdown: overviewBreakdown.copyWith(
              peakHour: hour,
              previousPeakHour: () => prior,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.bySemanticsLabel(label), findsOneWidget);
    }
  });

  testWidgets(
    'empty history can switch scope and refresh without a breakdown',
    (tester) async {
      final scopes = <HistoryPeriodScope>[];
      var populated = false;
      var breakdowns = 0;
      await tester.pumpWidget(
        _home(
          core: (scope, {required todayLocalDate}) async {
            scopes.add(scope);
            return populated ? overviewCore : overviewCore.copyWith(plays: 0);
          },
          lazy: (scope, {required todayLocalDate}) async {
            breakdowns++;
            return overviewBreakdown;
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('No listening history for this period'), findsOneWidget);
      expect(_action('Open timeline'), findsOneWidget);
      await tester.tap(_action('All time'));
      await tester.pumpAndSettle();
      expect(
        find.text('Play some music to start your listening history.'),
        findsOneWidget,
      );
      expect(_action('All time'), findsNothing);
      expect(breakdowns, 0);
      populated = true;
      await tester.tap(_action('Refresh'));
      await tester.pumpAndSettle();
      expect(find.byType(HistoryOverview), findsOneWidget);
      expect(scopes, [
        historyYear,
        const HistoryPeriodScopeAll(),
        const HistoryPeriodScopeAll(),
      ]);
      expect(breakdowns, 1);
      await tester.ensureVisible(_action('Refresh'));
      await tester.pumpAndSettle();
      await tester.tap(_action('Refresh'));
      await tester.pumpAndSettle();
      expect(scopes.length, 4);
      expect(breakdowns, 2);
    },
  );

  testWidgets(
    'a breakdown retry keeps the core accessible and uses the same date',
    (tester) async {
      var calls = 0;
      final dates = <String>[];
      await tester.pumpWidget(
        _home(
          core: (scope, {required todayLocalDate}) async {
            dates.add(todayLocalDate);
            if (++calls == 1) throw StateError('Retry core');
            return overviewCore;
          },
          lazy: (scope, {required todayLocalDate}) async {
            dates.add(todayLocalDate);
            if (++calls == 3) throw StateError('Retry details');
            return overviewBreakdown;
          },
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byType(HistoryOverview), findsNothing);
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is Semantics &&
              w.properties.header == true &&
              w.properties.label == 'Listening',
        ),
        findsOneWidget,
      );
      final core = tester.widget<HistoryOverview>(find.byType(HistoryOverview));
      expect(core.core, same(overviewCore));
      expect(core.breakdown, isNull);
      await tester.ensureVisible(find.text('Retry'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      final loaded = tester.widget<HistoryOverview>(
        find.byType(HistoryOverview),
      );
      expect(loaded.breakdown, same(overviewBreakdown));
      expect(loaded.core, same(core.core));
      expect(dates, hasLength(4));
      expect(dates.toSet(), hasLength(1));
      expect(find.text('Retry'), findsNothing);
    },
  );

  testWidgets(
    'visible plays refresh once, covered plays wait for the route to return',
    (tester) async {
      final changes = StreamController<String>.broadcast(sync: true);
      addTearDown(changes.close);
      var core = 0;
      var lazy = 0;
      await tester.pumpWidget(
        _home(
          historyChanges: changes.stream,
          core: (scope, {required todayLocalDate}) async =>
              overviewCore.copyWith(plays: 700 + ++core),
          lazy: (scope, {required todayLocalDate}) async {
            lazy++;
            return overviewBreakdown;
          },
        ),
      );
      await tester.pumpAndSettle();
      final home = find.byType(HistoryOverview);
      final first = tester.element(home);
      expect((core, lazy), (1, 1));
      changes.add('other');
      await tester.pumpAndSettle();
      expect((core, lazy), (1, 1));
      changes.add('current');
      await tester.pumpAndSettle();
      expect((core, lazy), (2, 2));
      expect(tester.element(home), same(first));
      expect(tester.widget<HistoryOverview>(home).core.plays, 702);
      final navigator = Navigator.of(first);
      final result = navigator.push<void>(
        FluentPageRoute(builder: (_) => const SizedBox.expand()),
      );
      await tester.pumpAndSettle();
      changes.add('current');
      await tester.pumpAndSettle();
      changes.add('current');
      await tester.pumpAndSettle();
      expect((core, lazy), (2, 2));
      navigator.pop();
      await tester.pumpAndSettle();
      await result;
      expect((core, lazy), (3, 3));
      expect(tester.widget<HistoryOverview>(home).core.plays, 703);
    },
  );

  testWidgets(
    'refresh swaps both phases together and retains scroll and keyboard focus',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      addTearDown(tester.view.reset);
      final pending = Completer<HistoryOverviewLazyResponse>();
      var coreRequests = 0;
      var lazyRequests = 0;
      await tester.pumpWidget(
        _home(
          core: (scope, {required todayLocalDate}) async => ++coreRequests == 1
              ? overviewCore
              : overviewCore.copyWith(plays: 781),
          lazy: (scope, {required todayLocalDate}) async =>
              ++lazyRequests == 1 ? overviewBreakdown : pending.future,
        ),
      );
      await tester.pumpAndSettle();
      HistoryOverview snapshot() =>
          tester.widget<HistoryOverview>(find.byType(HistoryOverview));
      final action = find
          .descendant(of: _action('Refresh'), matching: find.byType(Icon))
          .first;
      Focus.of(tester.element(action)).requestFocus();
      await tester.pumpAndSettle();
      final focus = tester.binding.focusManager.primaryFocus;
      final scroll = tester
          .state<ScrollableState>(
            find
                .descendant(
                  of: find.byType(HistoryStageScrollView),
                  matching: find.byType(Scrollable),
                )
                .first,
          )
          .position;
      scroll.jumpTo(60);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      await tester.pump();
      expect(coreRequests, 2);
      expect(lazyRequests, 2);
      expect(snapshot().refreshing, isTrue);
      expect(snapshot().core, same(overviewCore));
      expect(snapshot().breakdown, same(overviewBreakdown));
      expect(tester.binding.focusManager.primaryFocus, same(focus));
      pending.complete(overviewBreakdown.copyWith(totalSessions: 9));
      await tester.pumpAndSettle();
      expect(snapshot().refreshing, isFalse);
      expect(snapshot().core.plays, 781);
      expect(snapshot().breakdown?.totalSessions, 9);
      expect(tester.binding.focusManager.primaryFocus, same(focus));
      expect(scroll.pixels, 60);
    },
  );

  testWidgets('a failed core refresh preserves the last matching snapshot', (
    tester,
  ) async {
    var calls = 0;
    await tester.pumpWidget(
      _home(
        core: (scope, {required todayLocalDate}) async {
          if (++calls == 2) throw StateError('Core phase failed');
          return calls == 1 ? overviewCore : overviewCore.copyWith(plays: 68);
        },
        lazy: (scope, {required todayLocalDate}) async => overviewBreakdown,
      ),
    );
    await tester.pumpAndSettle();
    HistoryOverview snapshot() =>
        tester.widget<HistoryOverview>(find.byType(HistoryOverview));
    snapshot().onRefresh!();
    await tester.pumpAndSettle();
    expect(snapshot().core, same(overviewCore));
    expect(snapshot().breakdown, same(overviewBreakdown));
    expect(snapshot().refreshError, isA<StateError>());
    await tester.ensureVisible(find.text('Retry'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(snapshot().core.plays, 68);
    expect(snapshot().refreshError, isNull);
  });

  testWidgets(
    'a failed breakdown refresh reveals the new core and retries only details',
    (tester) async {
      var cores = 0;
      var details = 0;
      final retry = Completer<HistoryOverviewLazyResponse>();
      final latest = overviewCore.copyWith(plays: 68);
      await tester.pumpWidget(
        _home(
          core: (scope, {required todayLocalDate}) async =>
              ++cores == 1 ? overviewCore : latest,
          lazy: (scope, {required todayLocalDate}) async {
            if (++details == 1) return overviewBreakdown;
            if (details == 2) throw StateError('Lazy phase failed');
            return retry.future;
          },
        ),
      );
      await tester.pumpAndSettle();
      HistoryOverview snapshot() =>
          tester.widget<HistoryOverview>(find.byType(HistoryOverview));
      snapshot().onRefresh!();
      await tester.pumpAndSettle();
      expect(snapshot().core, same(latest));
      expect(snapshot().breakdown, isNull);
      expect(snapshot().refreshing, isFalse);
      expect(snapshot().refreshError, isNull);
      expect(find.text('Retry'), findsOneWidget);
      await tester.ensureVisible(find.text('Retry'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Retry'));
      await tester.pump();
      expect(snapshot().core, same(latest));
      expect(snapshot().breakdown, isNull);
      retry.complete(overviewBreakdown.copyWith(totalSessions: 12));
      await tester.pumpAndSettle();
      expect(cores, 2);
      expect(details, 3);
      expect(snapshot().core, same(latest));
      expect(snapshot().breakdown?.totalSessions, 12);
      expect(find.text('Retry'), findsNothing);
    },
  );

  testWidgets('a stale credit total cannot produce a negative long tail', (
    tester,
  ) async {
    await tester.pumpWidget(
      overviewHarness(
        HistoryOverview(
          scope: historyYear,
          todayLocalDate: '2026-12-08',
          core: overviewCore.copyWith(
            spread: overviewCore.spread.copyWith(artistCredits: 100),
          ),
          breakdown: overviewBreakdown,
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('Long tail, 0%'), findsOneWidget);
    expect(
      find.bySemanticsLabel(
        'Top 5 artists share, Share of artist credits, 38%',
      ),
      findsOneWidget,
    );
  });

  testWidgets(
    'late replies cannot replace a new scope or leak across libraries',
    (tester) async {
      final oldCore = Completer<HistoryOverviewCoreResponse>();
      final oldLazy = Completer<HistoryOverviewLazyResponse>();
      var cores = 0;
      var breakdowns = 0;
      await tester.pumpWidget(
        _home(
          core: (scope, {required todayLocalDate}) async {
            if (++cores == 1) return oldCore.future;
            return overviewCore.copyWith(plays: 1000 + cores);
          },
          lazy: (scope, {required todayLocalDate}) async {
            if (++breakdowns == 1) return oldLazy.future;
            return overviewBreakdown;
          },
        ),
      );
      final scope = tester
          .element(find.byType(HistoryHomePage))
          .read<HistoryScopeProvider>();
      scope.setScope(const HistoryPeriodScopeAll());
      await tester.pump();
      await tester.pump();
      expect(breakdowns, 1);
      scope.resetForLibraryChange();
      await tester.pumpAndSettle();
      oldCore.complete(overviewCore);
      oldLazy.completeError(StateError('stale library'));
      await tester.pumpAndSettle();
      final loaded = tester.widget<HistoryOverview>(
        find.byType(HistoryOverview),
      );
      expect(loaded.core.plays, 1003);
      expect(loaded.breakdown, same(overviewBreakdown));
      expect(breakdowns, 2);
      expect(find.text('Retry'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('a very narrow error state exposes a retry with large text', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(88, 480);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      _home(
        scale: 2,
        core: (scope, {required todayLocalDate}) async =>
            throw StateError('offline'),
        lazy: (scope, {required todayLocalDate}) async => overviewBreakdown,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Retry'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('large interface keeps the short pivots and artist readable', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(164, 360);
    addTearDown(tester.view.reset);
    Widget page(Widget child) => overviewHarness(
      child,
      highContrast: true,
      reduced: true,
      locale: const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
    );
    app.cafeMode = false;
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<RouterPathProvider>.value(value: $router),
          ChangeNotifierProvider<LinuxCustomWindowControlsProvider>(
            create: (_) => LinuxCustomWindowControlsProvider(),
          ),
        ],
        child: page(const NavigationBar(path: historyCosmosRoute)),
      ),
    );
    await tester.pumpAndSettle();
    final s = AppLocalizations.of(tester.element(find.byType(NavigationBar)))!;
    for (final label in [s.history, s.historyCosmos, s.historyTimeline]) {
      final finder = find.text(label);
      expect(finder, findsOneWidget);
      await tester.ensureVisible(finder);
      await tester.pumpAndSettle();
      expect(tester.getRect(finder).width, greaterThan(0));
    }
    await tester.pumpWidget(page(overview()));
    await tester.pumpAndSettle();
    final artist = find.descendant(
      of: find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label.startsWith('排行榜, Kaytranada'),
      ),
      matching: find.text('Kaytranada'),
    );
    await tester.ensureVisible(artist);
    await tester.pumpAndSettle();
    expect(
      tester.renderObject<RenderParagraph>(artist).didExceedMaxLines,
      isFalse,
    );
    expect(tester.takeException(), isNull);
  });

  for (final size in const [Size(131, 284), Size(120, 540), Size(88, 480)]) {
    testWidgets('compact metrics keep minutes at $size with large iOS text', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        overviewHarness(
          HistoryOverview(
            scope: historyYear,
            todayLocalDate: '2026-12-08',
            core: overviewCore.copyWith(listenedMs: 1107537000),
            breakdown: overviewBreakdown,
          ),
          locale: const Locale.fromSubtags(
            languageCode: 'zh',
            scriptCode: 'Hans',
          ),
          scale: 1.2,
        ),
      );
      await tester.pumpAndSettle();
      final duration = find.text('307时 39分');
      expect(find.bySemanticsLabel(RegExp('307 小时 39 分钟')), findsOneWidget);
      expect(
        tester.renderObject<RenderParagraph>(duration).didExceedMaxLines,
        isFalse,
      );
      final cosmos = find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label.startsWith('星图, 463'),
      );
      await tester.ensureVisible(cosmos);
      await tester.pumpAndSettle();
      final count = find.descendant(of: cosmos, matching: find.text('463'));
      expect(
        tester.renderObject<RenderParagraph>(count).didExceedMaxLines,
        isFalse,
      );
      expect(tester.takeException(), isNull);
    });
  }

  for (final size in const [
    Size(88, 480),
    Size(120, 600),
    Size(121, 600),
    Size(160, 600),
    Size(180, 600),
    Size(300, 600),
    Size(320, 106),
    Size(320, 128),
    Size(460, 148),
    Size(460, 149),
    Size(340, 700),
    Size(341, 730),
    Size(390, 844),
    Size(480, 900),
    Size(481, 660),
    Size(520, 200),
    Size(570, 240),
    Size(570, 241),
    Size(540, 280),
    Size(720, 300),
    Size(720, 301),
    Size(900, 220),
    Size(900, 340),
    Size(900, 341),
    Size(1200, 180),
    Size(1200, 220),
    Size(1200, 260),
    Size(650, 700),
    Size(651, 700),
    Size(800, 600),
    Size(801, 720),
    Size(1024, 460),
    Size(1280, 800),
    Size(1920, 1080),
    Size(1921, 1080),
    Size(2048, 1152),
  ]) {
    testWidgets('populated history reflows at $size', (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(overviewHarness(overview()));
      await tester.pumpAndSettle();
      // Wide windows stay horizontal regardless of height as long as usable
      // width is at least 650px (after navigation/chrome insets).
      // At 720px width, fish/car chrome reduces usable width below 650px.
      final panorama = size.width >= 651 && size.width != 720;
      expect(
        find.byType(SmoothHorizontalScroll),
        panorama ? findsOneWidget : findsNothing,
      );
      expect(tester.takeException(), isNull);
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      final scroll = tester.state<ScrollableState>(
        find
            .descendant(
              of: find.byType(HistoryStageScrollView),
              matching: find.byType(Scrollable),
            )
            .first,
      );
      expect(scroll.position.maxScrollExtent, greaterThan(0));
      scroll.position.jumpTo(scroll.position.maxScrollExtent);
      await tester.pumpAndSettle();
      expect(find.text('Habits'), findsWidgets);
      expect(tester.takeException(), isNull);
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
    });
  }

  for (final (size, scale) in [
    (const Size(340, 650), 1.8),
    (const Size(390, 844), 1.0),
    (const Size(800, 600), 1.0),
    (const Size(1280, 720), 1.0),
  ]) {
    testWidgets('March keeps all six weeks reachable at $size', (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.reset);
      final march = overviewBreakdown.days
          .where((d) => d.localDate.startsWith('2026-03'))
          .toList();
      app.cafeMode = false;
      $history.reset(historyRoute);
      $router.update(historyRoute, null);
      addTearDown(() {
        $history.reset('/library');
        $router.update('/library', null);
      });
      final marchOverview = HistoryOverview(
        scope: const HistoryPeriodScopeMonth(year: 2026, month: 3),
        todayLocalDate: '2026-12-08',
        core: overviewCore.copyWith(
          resolvedRange: const HistoryComparableRange(
            current: HistoryDateRange(
              startDate: '2026-03-01',
              endDate: '2026-03-31',
            ),
            previous: HistoryDateRange(
              startDate: '2026-02-01',
              endDate: '2026-02-28',
            ),
          ),
        ),
        breakdown: overviewBreakdown.copyWith(
          days: march,
          activeDays: march.length,
          previousDays: overviewBreakdown.days
              .where((d) => d.localDate.startsWith('2026-02'))
              .toList(),
        ),
      );
      await tester.pumpWidget(
        overviewHarness(
          Navigator(
            key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
            onGenerateRoute: (settings) => FluentPageRoute<void>(
              settings: settings,
              builder: (_) {
                if (settings.name == Navigator.defaultRouteName) {
                  return marchOverview;
                }
                expect(settings.name, historyCalendarRoute);
                final day =
                    extractHistoryRouteParameter<HistoryCalendarParameter>(
                      settings.arguments,
                    );
                return Text('Calendar ${day?.selectedDate}');
              },
            ),
          ),
          scale: scale,
          reduced: true,
        ),
      );
      await tester.pumpAndSettle();
      final grids = find.byType(HistoryMonthGrid);
      expect(grids, findsNWidgets(2));
      for (final grid in [grids.first, grids.last]) {
        final chart = find.descendant(
          of: grid,
          matching: find.byType(HistoryPlot),
        );
        final plot = tester.widget<HistoryPlot>(chart);
        expect(plot.count, 31);
        expect(plot.stride, 7);
        expect(plot.describe(30), contains('Mar 31'));
        await tester.ensureVisible(chart);
        await tester.pumpAndSettle();
        final area = find
            .descendant(of: chart, matching: find.byType(GestureDetector))
            .first;
        Focus.of(tester.element(area)).requestFocus();
        await tester.pumpAndSettle();
        await tester.sendKeyEvent(LogicalKeyboardKey.end);
        await tester.pumpAndSettle();
        expect(tester.getSemantics(chart).value, contains('Mar 31'));
        // March 31 is the Tuesday of the last row, below any weekday header.
        const lastDay = Alignment(-4 / 7, 5 / 6);
        final bounds = tester.getSize(area);
        expect(plot.hitTest(lastDay.alongSize(bounds), bounds), 30);
        expect(area.hitTestable(at: lastDay), findsOneWidget);
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pumpAndSettle();
        expect(find.text('Calendar 2026-03-31'), findsOneWidget);
        expect($pop(), isTrue);
        await tester.pumpAndSettle();
      }
      expect(tester.takeException(), isNull);
    });
  }

  for (final width in [320.0, 390.0, 430.0]) {
    testWidgets(
      'the chart heading and first tile have separate targets at $width',
      (tester) async {
        addTearDown(tester.view.reset);
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = Size(width, 844);
        await tester.pumpWidget(
          overviewHarness(
            overview(),
            reduced: true,
            locale: const Locale.fromSubtags(
              languageCode: 'zh',
              scriptCode: 'Hans',
            ),
          ),
        );
        await tester.pumpAndSettle();
        final heading = find.byWidgetPredicate(
          (w) =>
              w is Semantics &&
              w.properties.header == true &&
              w.properties.label == '排行榜',
        );
        final artist = find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.startsWith('最常听的艺人,'),
        );
        await tester.ensureVisible(heading);
        await tester.pumpAndSettle();
        final target = tester.getRect(heading);
        final tile = tester.getRect(artist);
        expect(target.height, greaterThanOrEqualTo(historyActionExtent));
        expect(target.bottom, lessThanOrEqualTo(tile.top + .001));
        expect(heading.hitTestable(), findsOneWidget);
        expect(artist.hitTestable(), findsOneWidget);
      },
      variant: TargetPlatformVariant.only(TargetPlatform.iOS),
    );
  }

  for (final size in [const Size(390, 844), const Size(800, 600)]) {
    testWidgets('Tab brings each History pane into view at $size', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(overviewHarness(overview(), reduced: true));
      await tester.pumpAndSettle();
      final headers = tester
          .widgetList<Semantics>(
            find.byWidgetPredicate(
              (w) =>
                  w is Semantics &&
                  w.properties.header == true &&
                  w.properties.button == true,
            ),
          )
          .toList();
      expect(headers.length, greaterThanOrEqualTo(9));
      expect(
        tester.getSize(find.byWidget(headers.first)).height,
        greaterThanOrEqualTo(size.width < 650 ? 48 : 44),
      );
      final visited = <String>[];
      for (var i = 0; i < 100 && visited.length < headers.length; i++) {
        await tester.sendKeyEvent(LogicalKeyboardKey.tab);
        await tester.pumpAndSettle();
        final focused = tester.binding.focusManager.primaryFocus?.context;
        Semantics? header;
        focused?.visitChildElements((child) {
          if (header != null) return;
          void visit(Element el) {
            if (header != null) return;
            final w = el.widget;
            if (w is Semantics &&
                w.properties.header == true &&
                w.properties.button == true) {
              header = w;
              return;
            }
            el.visitChildElements(visit);
          }

          visit(child);
        });
        if (header != null) {
          final label = header!.properties.label ?? '';
          if (label.isNotEmpty && !visited.contains(label)) {
            visited.add(label);
          }
          expect(
            find.byWidget(header!).hitTestable(at: Alignment.topCenter),
            findsOneWidget,
            reason: label,
          );
        }
      }
      expect(visited, headers.map((item) => item.properties.label));
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      final previous = tester.binding.focusManager.primaryFocus?.context;
      expect(
        previous?.findAncestorWidgetOfExactType<Semantics>()?.properties.label,
        isNot(headers.last.properties.label),
      );
    });
  }

  testWidgets('forced Zune overrides a wide desktop viewport', (tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1440, 900);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      overviewHarness(overview(), force: 'zune', reduced: true),
    );
    await tester.pumpAndSettle();
    expect(find.byType(SmoothHorizontalScroll), findsNothing);
    expect(find.text('2026'), findsWidgets);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'heading arrows scroll the body without taking chart or page keys',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(900, 600);
      addTearDown(tester.view.reset);
      int? selected;
      int tapped = 0;
      await tester.pumpWidget(
        overviewHarness(
          HistoryStageScrollView(
            children: [
              HistoryStageSection(
                title: 'Activity',
                onTitleTap: () => tapped++,
                child: HistoryRawPane(
                  children: [
                    HistoryColumns(
                      label: 'Activity',
                      items: const [
                        (label: 'A', description: 'First', value: 2),
                        (label: 'B', description: 'Second', value: 1),
                      ],
                      onSelected: (index) => selected = index,
                    ),
                    const SizedBox(height: 920),
                  ],
                ),
              ),
              const SizedBox(width: 1200),
            ],
          ),
          reduced: true,
        ),
      );
      await tester.pumpAndSettle();
      final states = tester.stateList<ScrollableState>(
        find.descendant(
          of: find.byType(HistoryStageScrollView),
          matching: find.byType(Scrollable),
        ),
      );
      final horizontal = states.first.position;
      final vertical = states.elementAt(1).position;
      Future<void> press(LogicalKeyboardKey key) async {
        await tester.sendKeyEvent(key);
        await tester.pumpAndSettle();
      }

      await press(LogicalKeyboardKey.tab);
      await press(LogicalKeyboardKey.enter);
      expect(tapped, 1);
      expect(horizontal.pixels, 0);
      await press(LogicalKeyboardKey.tab);
      await press(LogicalKeyboardKey.arrowDown);
      await press(LogicalKeyboardKey.enter);
      expect(selected, 1);
      expect(vertical.pixels, 0);
      await press(LogicalKeyboardKey.pageDown);
      expect(horizontal.pixels, greaterThan(0));
      expect(vertical.pixels, 0);
    },
  );

  testWidgets('the wheel scrolls a tall pane first, then the panorama', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(900, 600);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      overviewHarness(
        HistoryStageScrollView(
          children: [
            for (var i = 0; i < 4; i++)
              HistoryStageSection(
                title: 'Pane $i',
                onTitleTap: () {},
                child: const HistoryRawPane(children: [SizedBox(height: 920)]),
              ),
          ],
        ),
      ),
    );
    await tester.pumpAndSettle();
    final states = tester.stateList<ScrollableState>(
      find.descendant(
        of: find.byType(HistoryStageScrollView),
        matching: find.byType(Scrollable),
      ),
    );
    final horizontal = states.first.position;
    final vertical = states.elementAt(1).position;
    final point = tester.getCenter(find.byType(HistoryRawPane).first);
    Future<void> wheel() async {
      await tester.sendEventToBinding(
        PointerScrollEvent(position: point, scrollDelta: const Offset(0, 60)),
      );
      await tester.pumpAndSettle();
    }

    await wheel();
    expect(horizontal.pixels, 0);
    expect(vertical.pixels, 60);
    vertical.jumpTo(vertical.maxScrollExtent);
    await wheel();
    expect(horizontal.pixels, greaterThan(0));
    expect(vertical.pixels, vertical.maxScrollExtent);
  });

  testWidgets('large Chinese text, light theme and forced Zune stay vertical', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1200, 820);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      overviewHarness(
        overview(),
        scale: 2,
        force: 'zune',
        locale: const Locale.fromSubtags(
          languageCode: 'zh',
          scriptCode: 'Hans',
        ),
        theme: FluentThemeData(brightness: Brightness.light),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byType(SmoothHorizontalScroll), findsNothing);
    expect(find.text('收听概览'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'keyboard opens an activity month and secondary data does not reset focus',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1440, 900);
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        overviewHarness(overview(pending: true), reduced: true),
      );
      final heading = find.byWidgetPredicate(
        (w) =>
            w is Semantics &&
            w.properties.header == true &&
            w.properties.label == 'Listening',
      );
      final first = find
          .ancestor(of: heading, matching: find.byType(Focus))
          .first;
      Focus.of(tester.element(first), scopeOk: true).requestFocus();
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      final before = tester.binding.focusManager.primaryFocus;
      expect(before, isNotNull);
      await tester.pumpWidget(overviewHarness(overview(), reduced: true));
      await tester.pump();
      expect(tester.binding.focusManager.primaryFocus, same(before));
      final plot = find
          .descendant(
            of: find.byType(HistoryColumns).first,
            matching: find.byType(GestureDetector),
          )
          .last;
      Focus.of(tester.element(plot)).requestFocus();
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.home);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      final provider = tester.element(heading).read<HistoryScopeProvider>();
      expect(
        provider.scope,
        const HistoryPeriodScopeMonth(year: 2026, month: 2),
      );
    },
  );

  testWidgets(
    'overdue paused rolling tile flips immediately on resume instead of restarting hold',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1865, 1031);
      addTearDown(tester.view.reset);
      var now = DateTime.utc(2026, 6, 1, 12, 0, 0);
      debugHistoryTileStopwatchFactory = () => clock.stopwatch();
      addTearDown(() => debugHistoryTileStopwatchFactory = Stopwatch.new);
      await withClock(Clock(() => now), () async {
        await tester.pumpWidget(
          TickerMode(enabled: true, child: overviewHarness(overview())),
        );
        final artist = find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.startsWith('Top artist,'),
        );
        final faces = find.descendant(
          of: artist,
          matching: find.byType(SlideTransition),
        );
        double front() =>
            tester.widget<SlideTransition>(faces.first).position.value.dy;
        expect(front(), 0);
        // Advance clock past the initial 7s hold without firing the timer, then pause.
        now = now.add(const Duration(seconds: 10));
        await tester.pumpWidget(
          TickerMode(enabled: false, child: overviewHarness(overview())),
        );
        // Resume: remaining is Duration.zero (overdue), so it should flip immediately.
        await tester.pumpWidget(
          TickerMode(enabled: true, child: overviewHarness(overview())),
        );
        await tester.pump(Duration.zero);
        await tester.pump(const Duration(milliseconds: 300));
        expect(front(), inExclusiveRange(-1, 0));
        await tester.pump(const Duration(milliseconds: 300));
        expect(front(), -1);
      });
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'rolling tile hold stopwatch defaults to monotonic Stopwatch unaffected by wall clock',
    () {
      var now = DateTime.utc(2026, 6, 1, 12, 0, 0);
      withClock(Clock(() => now), () {
        final sw = debugHistoryTileStopwatchFactory()..start();
        expect(sw.runtimeType, Stopwatch);
        // Simulate a 1-hour backward wall-clock correction; elapsed stays monotonic.
        now = now.subtract(const Duration(hours: 1));
        expect(sw.elapsed, greaterThanOrEqualTo(Duration.zero));
        expect(sw.elapsed, lessThan(const Duration(seconds: 5)));
        sw.stop();
      });
    },
  );

  testWidgets('compact overview exposes the spread report tile', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(150, 900);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(overviewHarness(overview(), reduced: true));
    await tester.pumpAndSettle();
    final spread = find.byWidgetPredicate(
      (w) => w is HistoryAction && w.label.startsWith('Spread,'),
    );
    expect(spread, findsOneWidget);
    expect(find.textContaining('New'), findsWidgets);
    expect(tester.takeException(), isNull);
  });

  testWidgets('mismatched snapshot totals omit impossible shares above 100%', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1440, 900);
    addTearDown(tester.view.reset);
    final skewed = HistoryOverviewCoreResponse(
      resolvedRange: overviewCore.resolvedRange,
      plays: 10,
      listenedMs: overviewCore.listenedMs,
      completedPlays: 8,
      skippedPlays: 1,
      partialPlays: 1,
      activeDays: 5,
      uniqueTracks: 10,
      uniqueArtists: 5,
      uniqueAlbums: 5,
      prevPlays: 10,
      prevListenedMs: overviewCore.prevListenedMs,
      prevCompletedPlays: 8,
      playsDeltaPct: 0,
      listenedMsDeltaPct: 0,
      topArtists: const [
        HistoryArtistChartEntry(
          artistKey: 'artist:0',
          name: 'Kaytranada',
          plays: 50,
          listenedMs: 720000,
          rank: 1,
          isNewEver: false,
        ),
      ],
      topAlbums: overviewCore.topAlbums,
      topTracks: const [
        HistoryTrackChartEntry(
          trackKey: 'track:0',
          title: 'Apricots',
          artist: 'Bicep',
          album: 'Album 0',
          plays: 50,
          listenedMs: 5400000,
          rank: 1,
          rankDelta: 0,
          isNewEver: false,
        ),
      ],
      spread: overviewCore.spread,
    );
    await tester.pumpWidget(
      overviewHarness(
        HistoryOverview(
          scope: historyYear,
          todayLocalDate: '2026-12-08',
          core: skewed,
          breakdown: overviewBreakdown,
        ),
        reduced: true,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.textContaining('500%'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'rolling tiles pause when clipped by the enclosing scroll viewport',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1865, 1031);
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        TickerMode(
          enabled: true,
          child: overviewHarness(
            Row(
              children: [
                const SizedBox(width: 400),
                Expanded(child: overview()),
              ],
            ),
          ),
        ),
      );
      await tester.pump();
      final artist = find.byWidgetPredicate(
        (w) => w is HistoryAction && w.label.startsWith('Top artist,'),
      );
      bool tickersEnabled() =>
          TickerMode.valuesOf(tester.element(artist)).enabled;
      expect(tickersEnabled(), isTrue);
      final scrollable = tester.state<ScrollableState>(
        find.ancestor(of: artist, matching: find.byType(Scrollable)).first,
      );
      // Scroll tiles past the left edge of the horizontal Scrollable while still
      // inside the 400px left-side window margin.
      scrollable.position.jumpTo(scrollable.position.maxScrollExtent);
      await tester.pump();
      await tester.pump();
      expect(tickersEnabled(), isFalse);
    },
  );
}
