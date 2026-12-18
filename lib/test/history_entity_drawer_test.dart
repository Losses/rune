import 'dart:async';
import 'dart:ui' show SemanticsAction;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../main.dart' as app;
import '../providers/history_scope.dart';
import '../providers/responsive_providers.dart';
import '../providers/router_path.dart';
import '../providers/status.dart';
import '../screens/history/collection/history_artwork.dart';
import '../screens/history/collection/history_entity_statistics.dart';
import '../screens/history/history_entity.dart';
import '../screens/history/history_entity_flyout.dart';
import '../screens/history/history_route_parameters.dart';
import '../screens/history/widgets/history_charts.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../utils/router/history.dart';
import '../utils/router/navigation.dart';
import '../widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

const _artist = HistoryEntityParameter(
  key: 'artist:k',
  kind: HistoryEntityKindSignal.artist,
  displayName: 'Kaytranada',
);
const _track = HistoryEntityParameter(
  key: 'track:g',
  kind: HistoryEntityKindSignal.track,
  displayName: 'Glowed Up',
);

class _Scope extends HistoryScopeProvider {
  _Scope() : super(initialScope: const HistoryPeriodScopeYear(year: 2026));

  @override
  String get todayLocalDate => '2026-12-14';
}

HistoryEntityFlyoutResponse _report(
  HistoryEntityRefSignal entity, {
  int plays = 200,
}) {
  final artist = entity.kind == HistoryEntityKindSignal.artist;
  final track = entity.kind == HistoryEntityKindSignal.track;
  const values = [7, 9, 12, 27, 37, 23, 28, 12, 17, 6, 13, 9];
  final daily = [
    for (final (i, plays) in values.indexed)
      HistoryPlayStripBin(
        binIndex: i,
        startDate: formatLocalDate(DateTime.utc(2026, i + 1, 1)),
        endDate: formatLocalDate(DateTime.utc(2026, i + 1, 1)),
        plays: plays,
        listenedMs: plays * 240000,
        completedPlays: plays - 3,
        skippedPlays: 2,
      ),
  ];
  return HistoryEntityFlyoutResponse(
    entity: entity,
    displayName: artist
        ? _artist.displayName
        : track
        ? _track.displayName
        : '99.9%',
    plays: plays,
    listenedMs: 48060000,
    completedPlays: 164,
    skippedPlays: 24,
    firstPlayedDate: daily.first.startDate,
    lastPlayedDate: daily.last.startDate,
    lastPlayedTime: '22:32',
    skipMedianMs: 12500,
    maxSkipMs: 25100,
    periodPlays: 4513,
    previousPlays: 156,
    rank: 1,
    soundWorld: 'world_3',
    overallPeakHour: 23,
    albumCount: 1,
    trackCount: 13,
    hourlyPlays: [for (int hour = 0; hour < 24; hour++) hour == 14 ? 16 : 8],
    playStrip: const [],
    dailyPlays: daily,
    individualPlays: const [],
    topTracks: const [
      HistoryRelatedEntityItem(
        key: 'track:g',
        name: 'Glowed Up',
        plays: 40,
        listenedMs: 9000000,
        completedPlays: 32,
      ),
    ],
    artists: artist
        ? const []
        : const [
            HistoryRelatedEntityItem(
              key: 'artist:k',
              name: 'Kaytranada',
              plays: 200,
              listenedMs: 48060000,
            ),
          ],
    albums: const [
      HistoryRelatedEntityItem(
        key: 'album:k',
        name: '99.9%',
        plays: 200,
        listenedMs: 48060000,
      ),
    ],
    sources: [
      for (final (i, source) in HistoryPlaySourceContext.values.take(4).indexed)
        HistorySourceWordStat(
          context: source,
          plays: [130, 60, 8, 2][i],
          completedPlays: 1,
          completionRate: .5,
        ),
    ],
  );
}

class _Harness {
  _Harness(this.tester) {
    tester.view.devicePixelRatio = 1;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      scope.dispose();
    });
  }

  final WidgetTester tester;
  final scope = _Scope();
  String? located;
  String? day;
  int closed = 0;

  Future<void> show({
    HistoryEntityParameter parameter = _artist,
    Size size = const Size(560, 950),
    double scale = 1,
    bool reduced = false,
    HistoryEntityQuery? query,
    Widget? home,
    Locale locale = const Locale('en'),
  }) async {
    tester.view.physicalSize = size;
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<HistoryScopeProvider>.value(value: scope),
          Provider<HistoryEntityQuery>.value(
            value:
                query ?? (ref, scope, {todayLocalDate}) async => _report(ref),
          ),
        ],
        child: FluentApp(
          theme: FluentThemeData(brightness: Brightness.dark),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          locale: locale,
          builder: (context, child) => MediaQuery(
            data: MediaQuery.of(context).copyWith(
              textScaler: TextScaler.linear(scale),
              disableAnimations: reduced,
            ),
            child: child!,
          ),
          home:
              home ??
              HistoryEntityPage(
                parameter: parameter,
                compact: size.width <= 460,
                onClose: () => closed++,
                onLocate: (key) => located = key,
                onCalendar: (date) => day = date,
              ),
        ),
      ),
    );
    await tester.pumpAndSettle();
  }

  Finder action(String prefix) => find.byWidgetPredicate(
    (w) => w is HistoryAction && w.label.startsWith(prefix),
  );

  Future<void> press(String prefix) async {
    final button = action(prefix);
    await tester.ensureVisible(button);
    await tester.pumpAndSettle();
    await tester.tap(button);
    await tester.pumpAndSettle();
  }

  Future<void> key(LogicalKeyboardKey value) async {
    await tester.sendKeyEvent(value);
    await tester.pumpAndSettle();
  }
}

class _Playback extends Fake
    with ChangeNotifier
    implements PlaybackStatusProvider {
  @override
  bool notReady = true;

  void start() {
    notReady = false;
    notifyListeners();
  }
}

// Exercise the actual PopupRoute on Rune's navigator. The only stand-ins are
// the underlying panorama, playback target and destination pages.
class _Popup extends _Harness {
  _Popup(super.tester) {
    $history.reset(historyRoute);
    $router.update(historyRoute, null);
    addTearDown(() {
      opener.dispose();
      panorama.dispose();
      $history.reset('/library');
      $router.update('/library', null);
    });
  }

  final opener = FocusNode(debugLabel: 'Open artist');
  final panorama = ScrollController(initialScrollOffset: 520);
  final panel = find.byKey(const ValueKey('history-entity-flyout'));
  int playerTaps = 0;
  HistoryCosmosParameter? cosmos;
  HistoryCalendarParameter? calendar;

  Future<void> prepare({
    bool reduced = false,
    Size size = const Size(1440, 1030),
    PlaybackStatusProvider? playback,
  }) => show(
    size: size,
    reduced: reduced,
    home: MultiProvider(
      providers: [
        if (playback != null)
          ChangeNotifierProvider<PlaybackStatusProvider>.value(value: playback),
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
      ],
      child: Navigator(
        key: runeWithNavigationBarAndPlaybackControllorNavigatorKey,
        onGenerateRoute: (settings) {
          if (settings.name == historyCosmosRoute) {
            cosmos = extractHistoryRouteParameter<HistoryCosmosParameter>(
              settings.arguments,
            );
          }
          if (settings.name == historyCalendarRoute) {
            calendar = extractHistoryRouteParameter<HistoryCalendarParameter>(
              settings.arguments,
            );
          }
          return FluentPageRoute<void>(
            settings: settings,
            builder: (_) => settings.name == Navigator.defaultRouteName
                ? _base()
                : Text(settings.name!),
          );
        },
      ),
    ),
  );

  Widget _base() => Column(
    children: [
      Expanded(
        child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          controller: panorama,
          child: Row(
            children: [
              const SizedBox(width: 570),
              HistoryAction(
                focusNode: opener,
                label: 'Open artist',
                onPressed: () => unawaited(showHistoryEntity(_artist)),
                child: const Center(child: Text('Open artist')),
              ),
              const SizedBox(width: 2000),
            ],
          ),
        ),
      ),
      GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => playerTaps++,
        child: const SizedBox(width: double.infinity, height: 80),
      ),
    ],
  );

  Future<void> open() async {
    opener.requestFocus();
    await tester.pumpAndSettle();
    await key(LogicalKeyboardKey.enter);
    expect(panel, findsOneWidget);
    expect(opener.hasFocus, isFalse);
    expect($history.hasModalNamed(historyEntityRoute), isTrue);
  }

  void checkReturned() {
    expect(panel, findsNothing);
    expect($history.hasModal, isFalse);
    expect($history.history, hasLength(1));
    expect($router.path, historyRoute);
    expect(panorama.offset, 520);
    expect(opener.hasFocus, isTrue);
    expect(tester.takeException(), isNull);
  }
}

void main() {
  setUpAll(() => app.cafeMode = false);

  for (final (size, content) in [
    (const Size(320, 128), const Size(320 - 128 / 3, 128)),
    (const Size(120, 540), const Size(120, 500)),
  ]) {
    testWidgets('Drawer fills the screen behind the floating player at $size', (
      tester,
    ) async {
      final page = _Popup(tester);
      final playback = _Playback();
      addTearDown(playback.dispose);
      await page.prepare(size: size, playback: playback);
      await page.open();
      final surface = find.byKey(const ValueKey('history-entity-surface'));
      expect(tester.getSize(surface), size);
      expect(tester.getSize(page.panel), size);
      playback.start();
      await tester.pumpAndSettle();
      expect(tester.getSize(surface), size);
      expect(tester.getSize(page.panel), content);
      await page.key(LogicalKeyboardKey.escape);
      page.checkReturned();
    });
  }

  testWidgets(
    'A single right-hand popup leaves the player visible and scrim dismisses all levels',
    (tester) async {
      final page = _Popup(tester);
      await page.prepare();
      await page.open();
      expect(tester.getRect(page.panel), const Rect.fromLTWH(880, 0, 560, 950));
      await showHistoryEntity(_track);
      await tester.pumpAndSettle();
      expect(find.text('ARTIST'), findsOneWidget);
      expect($history.history, hasLength(2));
      await tester.tapAt(const Offset(1150, 990));
      await tester.pumpAndSettle();
      expect(page.playerTaps, 1);
      expect(page.panel, findsOneWidget);
      await page.press('Track, Glowed Up');
      expect(find.text('TRACK'), findsOneWidget);
      await tester.tapAt(const Offset(30, 150));
      await tester.pumpAndSettle();
      page.checkReturned();
    },
  );

  testWidgets(
    'Escape and Rune Back unwind linked entities before returning to the original focus',
    (tester) async {
      final page = _Popup(tester);
      await page.prepare();
      await page.open();
      await page.press('Track, Glowed Up');
      await page.press('Album, 99.9%');
      expect(find.text('ALBUM'), findsOneWidget);
      expect($pop(), isTrue);
      await tester.pumpAndSettle();
      expect(find.text('TRACK'), findsOneWidget);
      expect($history.hasModalNamed(historyEntityRoute), isTrue);
      await page.key(LogicalKeyboardKey.escape);
      expect(find.text('ARTIST'), findsOneWidget);
      expect($pop(), isTrue);
      await tester.pumpAndSettle();
      page.checkReturned();
    },
  );

  for (final reduced in [false, true]) {
    testWidgets('Real popup motion respects reduce motion = $reduced', (
      tester,
    ) async {
      final page = _Popup(tester);
      await page.prepare(reduced: reduced);
      page.opener.requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 32));
      final route = ModalRoute.of(
        tester.element(find.byType(HistoryEntityPage)),
      )!;
      expect(
        route.transitionDuration,
        reduced ? Duration.zero : const Duration(milliseconds: 360),
      );
      expect(route.animation!.isCompleted, reduced);
      expect(
        tester.getTopLeft(page.panel).dx,
        reduced ? equals(880) : greaterThan(880),
      );
      await tester.pumpAndSettle();
      await page.key(LogicalKeyboardKey.escape);
      page.checkReturned();
    });
  }

  for (final (size, width, height) in [
    (const Size(720, 570), 460.0, 490.0),
    (const Size(390, 844), 390.0, 764.0),
    (const Size(320, 128), 320 - 128 / 3, 128.0),
    (const Size(120, 540), 120.0, 500.0),
  ]) {
    testWidgets(
      'The real popup fits Rune chrome and keeps back navigation at $size',
      (tester) async {
        final page = _Popup(tester);
        await page.prepare(size: size);
        await page.open();
        final bounds = tester.getSize(page.panel);
        expect(bounds.width, closeTo(width, .01));
        expect(bounds.height, closeTo(height, .01));
        await page.press('Track, Glowed Up');
        expect(find.text('TRACK'), findsOneWidget);
        await page.key(LogicalKeyboardKey.escape);
        expect(find.text('ARTIST'), findsOneWidget);
        await page.key(LogicalKeyboardKey.escape);
        expect(page.panel, findsNothing);
        expect(page.opener.hasFocus, isTrue);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'Calendar and Cosmos actions replace the popup with their exact target',
    (tester) async {
      final page = _Popup(tester);
      await page.prepare();
      await page.open();
      await page.press('Locate in Cosmos');
      expect(page.cosmos?.focusTrackKey, _track.key);
      expect(page.panel, findsNothing);
      expect($history.hasModal, isFalse);
      expect($pop(), isTrue);
      await tester.pumpAndSettle();
      page.scope.setScope(const HistoryPeriodScopeMonth(year: 2026, month: 5));
      await page.open();
      final rect = tester.getRect(find.byType(HistoryColumns).first);
      await tester.tapAt(Offset(rect.left + 8, rect.center.dy));
      await tester.pumpAndSettle();
      expect(page.calendar?.selectedDate, '2026-05-01');
      expect(page.panel, findsNothing);
      expect($history.hasModal, isFalse);
      expect($pop(), isTrue);
      await tester.pumpAndSettle();
      page.checkReturned();
    },
  );

  testWidgets(
    'Artist flyout uses the reference geometry, metrics and two aligned charts',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show();
      expect(
        tester.getRect(find.byType(HistoryArtwork)),
        const Rect.fromLTWH(32, 156, 112, 112),
      );
      expect(tester.getTopLeft(find.text('Kaytranada')).dx, 84);
      final title = tester.widget<Text>(find.text('Kaytranada')).style!;
      expect(title.fontSize, 40);
      expect(title.fontWeight, FontWeight.w200);
      expect(title.letterSpacing, -.8);
      expect(find.text('ARTIST'), findsOneWidget);
      expect(find.text('1 album, 13 tracks'), findsOneWidget);
      expect(find.text('kinetic pulse'), findsOneWidget);
      expect(find.text('albums'), findsNothing);
      final hero = tester.widget<Text>(find.text('200')).style!;
      expect(hero.fontSize, 64);
      expect(hero.fontWeight, FontWeight.w200);
      expect(find.text('plays in 2026'), findsOneWidget);
      expect(find.bySemanticsLabel('2026, 200 plays'), findsOneWidget);
      expect(find.text('+28%'), findsOneWidget);
      expect(find.text('vs 2025, same days'), findsOneWidget);
      expect(find.text('#1'), findsOneWidget);
      expect(find.text('13 h 21'), findsOneWidget);
      expect(find.text('4%'), findsOneWidget);
      expect(find.text('Most plays in May, 37 of 200.'), findsOneWidget);
      expect(
        find.text(
          'Mostly around 14:00, while the rest of your listening peaks at 23:00.',
        ),
        findsOneWidget,
      );
      final plots = tester
          .widgetList<HistoryColumns>(find.byType(HistoryColumns))
          .toList();
      expect(plots.map((item) => item.height), [130, 96, 72]);
      expect(plots.first.items.map((e) => e.label).join(), 'JFMAMJJASOND');
      expect(plots.first.selected, 4);
      expect(plots[1].selected, 14);
      expect(
        plots.last.items.fold<double>(0, (n, item) => n + item.value),
        200,
      );
      expect(plots.last.items.length, 48);
      expect(plots.last.items.first.description, contains('2 skipped'));
      expect(
        find.textContaining('Every skip came in the first minute.'),
        findsOneWidget,
      );
      expect(
        find.textContaining('Last played Dec 1 at 22:32.'),
        findsOneWidget,
      );
      expect(find.text('80% finished'), findsOneWidget);
      await harness.press('Locate in Cosmos');
      expect(harness.located, _track.key);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'the Chinese artist count separates the year from the number of plays',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show(
        locale: const Locale.fromSubtags(
          languageCode: 'zh',
          scriptCode: 'Hans',
        ),
      );
      expect(find.bySemanticsLabel('2026年, 播放 200 次'), findsOneWidget);
      expect(find.text('200'), findsOneWidget);
      expect(find.text('2026年播放次数'), findsOneWidget);
    },
  );

  testWidgets(
    'Following links preserves a single flyout, scroll offset and keyboard focus',
    (tester) async {
      final harness = _Harness(tester);
      var requests = 0;
      await harness.show(
        size: const Size(560, 700),
        query: (ref, scope, {todayLocalDate}) async {
          requests++;
          return _report(ref);
        },
      );
      final track = harness.action('Track, Glowed Up');
      await tester.ensureVisible(track);
      await tester.pumpAndSettle();
      final offset = tester.getTopLeft(track).dy;
      await harness.press('Track, Glowed Up');
      expect(find.byType(HistoryEntityPage), findsOneWidget);
      expect(find.text('TRACK'), findsOneWidget);
      expect(find.text('how plays end'), findsOneWidget);
      expect(find.text('played from'), findsOneWidget);
      expect(
        tester
            .widget<HistoryAction>(harness.action('Back'))
            .focusNode
            ?.hasFocus,
        isTrue,
      );
      await harness.key(LogicalKeyboardKey.tab);
      await harness.key(LogicalKeyboardKey.tab);
      await harness.key(LogicalKeyboardKey.enter);
      expect(find.text('ALBUM'), findsOneWidget);
      expect(find.text('Glowed Up carries 20% of the plays.'), findsOneWidget);
      await Navigator.of(
        tester.element(find.byType(HistoryEntityPage)),
      ).maybePop();
      await tester.pumpAndSettle();
      expect(find.text('TRACK'), findsOneWidget);
      final album = tester.widget<HistoryAction>(
        harness.action('Album, 99.9%'),
      );
      expect(album.focusNode?.hasFocus, isTrue);
      await harness.key(LogicalKeyboardKey.escape);
      expect(find.text('ARTIST'), findsOneWidget);
      expect(tester.widget<HistoryAction>(track).focusNode?.hasFocus, isTrue);
      expect(tester.getTopLeft(track).dy, closeTo(offset, .5));
      expect(requests, 3);
      expect(harness.closed, 0);
      await harness.key(LogicalKeyboardKey.escape);
      expect(harness.closed, 1);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('Tab starts at close and paging keeps the heading still', (
    tester,
  ) async {
    final harness = _Harness(tester);
    await harness.show(size: const Size(560, 510));
    await harness.key(LogicalKeyboardKey.tab);
    final close = tester.widget<HistoryAction>(harness.action('Close'));
    expect(close.focusNode?.hasFocus, isTrue);
    final heading = tester.getTopLeft(find.text('ARTIST'));
    final first = tester.getTopLeft(find.byType(HistoryArtwork));
    await harness.key(LogicalKeyboardKey.pageDown);
    expect(tester.getTopLeft(find.text('ARTIST')), heading);
    expect(
      tester.getTopLeft(find.byType(HistoryArtwork)).dy,
      lessThan(first.dy),
    );
    await harness.key(LogicalKeyboardKey.home);
    expect(tester.getTopLeft(find.byType(HistoryArtwork)), first);
    await harness.key(LogicalKeyboardKey.escape);
    expect(harness.closed, 1);
  });

  testWidgets(
    'Changing period invalidates cached parent data and opens the selected day',
    (tester) async {
      final harness = _Harness(tester);
      final artistScopes = <HistoryPeriodScope>[];
      const mayScope = HistoryPeriodScopeMonth(year: 2026, month: 5);
      await harness.show(
        query: (ref, scope, {todayLocalDate}) async {
          if (ref.kind == HistoryEntityKindSignal.artist) {
            artistScopes.add(scope);
          }
          return _report(ref, plays: scope == mayScope ? 37 : 200);
        },
      );
      await harness.press('Track, Glowed Up');
      harness.scope.setScope(mayScope);
      await tester.pumpAndSettle();
      await harness.key(LogicalKeyboardKey.escape);
      expect(artistScopes, const [
        HistoryPeriodScopeYear(year: 2026),
        mayScope,
      ]);
      expect(find.text('37'), findsOneWidget);
      expect(find.text('plays in May 2026'), findsOneWidget);
      final chart = find.byType(HistoryColumns).first;
      expect(tester.widget<HistoryColumns>(chart).items, hasLength(31));
      final rect = tester.getRect(chart);
      await tester.tapAt(Offset(rect.left + 8, rect.center.dy));
      await tester.pumpAndSettle();
      expect(harness.day, '2026-05-01');
    },
  );

  testWidgets(
    'Resizing re-bins every play without querying or losing listens',
    (tester) async {
      final harness = _Harness(tester);
      var loads = 0;
      await harness.show(
        query: (ref, scope, {todayLocalDate}) async {
          loads++;
          return _report(ref);
        },
      );
      final strip = find.byType(HistoryColumns).last;
      expect(tester.widget<HistoryColumns>(strip).items, hasLength(48));
      tester.view.physicalSize = const Size(120, 540);
      await tester.pumpAndSettle();
      final monthly = tester.widget<HistoryColumns>(strip);
      expect(monthly.items, hasLength(12));
      expect(
        monthly.items.fold<double>(0, (count, item) => count + item.value),
        200,
      );
      expect(loads, 1);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Album wall opens a linked album and one play keeps the exact timestamp',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show(
        query: (ref, scope, {todayLocalDate}) async {
          final report = _report(ref);
          if (ref.kind == HistoryEntityKindSignal.artist) {
            return report.copyWith(
              albumCount: () => 2,
              albums: [
                ...report.albums,
                const HistoryRelatedEntityItem(
                  key: 'album:b',
                  name: 'Bubba',
                  plays: 50,
                  listenedMs: 500000,
                ),
              ],
            );
          }
          return report.copyWith(
            plays: 1,
            individualPlays: const [
              HistoryEntityPlay(
                localDate: '2026-05-01',
                localHour: 14,
                localMinute: 27,
                title: 'Glowed Up',
                listenedMs: 48000,
                durationMs: 120000,
                outcome: HistoryPlayOutcome.partial,
              ),
            ],
          );
        },
      );
      expect(find.text('albums'), findsOneWidget);
      expect(harness.action('Album, Bubba'), findsOneWidget);
      await harness.press('Album, 99.9%');
      expect(find.text('ALBUM'), findsOneWidget);
      final strip = find.byType(HistoryColumns).last;
      expect(tester.getSize(strip).width, greaterThanOrEqualTo(48));
      final column = tester.widget<HistoryColumns>(strip).items.single;
      expect(column.description, contains('14:27'));
      expect(column.value, 40);
      await tester.ensureVisible(strip);
      await tester.pumpAndSettle();
      await tester.tap(strip);
      expect(harness.day, '2026-05-01');
    },
  );

  testWidgets(
    'Back while a child loads rejects late data without replacing the parent',
    (tester) async {
      final pending = Completer<HistoryEntityFlyoutResponse>();
      final harness = _Harness(tester);
      await harness.show(
        query: (ref, scope, {todayLocalDate}) async {
          if (ref.kind == HistoryEntityKindSignal.track) return pending.future;
          return _report(ref);
        },
      );
      final trigger = harness.action('Track, Glowed Up');
      await tester.ensureVisible(trigger);
      await tester.pumpAndSettle();
      await tester.tap(trigger);
      await tester.pump();
      expect(find.text('TRACK'), findsOneWidget);
      await harness.key(LogicalKeyboardKey.escape);
      pending.complete(
        _report(
          const HistoryEntityRefSignal(
            key: 'track:g',
            kind: HistoryEntityKindSignal.track,
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('ARTIST'), findsOneWidget);
      expect(find.text('TRACK'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Quiet months keep their place and charts expose adjustable values',
    (tester) async {
      final harness = _Harness(tester);
      await harness.show(
        query: (ref, scope, {todayLocalDate}) async {
          final data = _report(ref);
          return data.copyWith(dailyPlays: () => [data.dailyPlays![4]]);
        },
      );
      final plot = find.byType(HistoryColumns).first;
      final columns = tester.widget<HistoryColumns>(plot);
      expect(columns.items, hasLength(12));
      expect(columns.items.first.value, 0);
      expect(columns.items[4].value, 37);
      final semantics = tester.getSemantics(plot);
      expect(semantics.value, contains('May, 37 plays'));
      semantics.owner!.performAction(semantics.id, SemanticsAction.decrease);
      await tester.pumpAndSettle();
      expect(tester.getSemantics(plot).value, contains('April, 0 plays'));
      expect(tester.takeException(), isNull);
    },
  );

  for (final size in const [Size(120, 540), Size(320, 100), Size(440, 400)]) {
    testWidgets(
      'Accessible track flyout fits a $size display with large type',
      (tester) async {
        final harness = _Harness(tester);
        await harness.show(
          parameter: _track,
          size: size,
          scale: 2,
          locale: const Locale.fromSubtags(
            languageCode: 'zh',
            scriptCode: 'Hans',
          ),
          reduced: true,
        );
        expect(find.byType(HistoryEntityFigures), findsOneWidget);
        expect(find.byType(HistoryEntityOutcomes), findsOneWidget);
        expect(find.byType(HistoryColumns), findsNWidgets(3));
        expect(find.byType(TweenAnimationBuilder<double>), findsNothing);
        await tester.ensureVisible(find.byType(HistoryColumns).last);
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'Back dismisses a root dialog before closing the entity flyout',
    (tester) async {
      final page = _Popup(tester);
      await page.prepare();
      await page.open();
      unawaited(
        showDialog<void>(
          context: tester.element(page.panel),
          builder: (context) => const ContentDialog(
            content: Text('Play On Modal'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Play On Modal'), findsOneWidget);
      expect(find.text('ARTIST'), findsOneWidget);
      $pop();
      await tester.pumpAndSettle();
      expect(find.text('Play On Modal'), findsNothing);
      expect(find.text('ARTIST'), findsOneWidget);
      $pop();
      await tester.pumpAndSettle();
      page.checkReturned();
    },
  );
}
