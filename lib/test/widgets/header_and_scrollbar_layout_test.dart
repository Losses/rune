import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/utils/query_list.dart';
import 'package:rune/widgets/navigation_bar/constants/navigation_bar_height.dart';
import 'package:rune/widgets/navigation_bar/page_chrome.dart';
import 'package:rune/widgets/navigation_bar/page_content_frame.dart';
import 'package:rune/widgets/start_screen/providers/start_screen_layout_manager.dart';
import 'package:rune/widgets/track_list/large_screen_track_list.dart';
import 'package:rune/widgets/track_list/utils/internal_media_file.dart';

InternalMediaFile _sampleTrack(int index) => InternalMediaFile(
  id: index + 1,
  path: '/music/track_$index.flac',
  artist: 'Artist $index',
  album: 'Album $index',
  title: 'Track $index',
  duration: 180,
  coverArtPath: '',
  trackNumber: index + 1,
);

Future<void> _pumpTrackList(
  WidgetTester tester, {
  required int totalCount,
  Size size = const Size(1280, 720),
  double textScale = 1.0,
}) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  addTearDown(tester.view.reset);

  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  final layoutManager = StartScreenLayoutManager();
  addTearDown(sizes.dispose);
  addTearDown(responsive.dispose);
  addTearDown(layoutManager.dispose);

  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: sizes),
        ChangeNotifierProvider.value(value: responsive),
        ChangeNotifierProvider.value(value: layoutManager),
      ],
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(
            context,
          ).copyWith(textScaler: TextScaler.linear(textScale)),
          child: child!,
        ),
        home: PageContentFrame(
          child: LargeScreenTrackList(
            totalCount: totalCount,
            getItem: _sampleTrack,
            queries: const QueryList(),
            mode: null,
            reloadData: () {},
          ),
        ),
      ),
    ),
  );
  await tester.pump(const Duration(seconds: 1));
}

void main() {
  test(
    'effectiveFullNavigationBarHeight clears 5x ParentLink and sibling links on scaled text',
    () {
      expect(
        effectiveFullNavigationBarHeight(textScaler: TextScaler.noScaling),
        fullNavigationBarHeight,
      );

      // Scaled desktop text pushes the 5x ParentLink bottom past 104px.
      final scaledHeader = effectiveFullNavigationBarHeight(
        textScaler: const TextScaler.linear(1.5),
      );
      expect(scaledHeader, greaterThan(fullNavigationBarHeight));
      expect(scaledHeader, greaterThanOrEqualTo(135.0));

      // Android uses topOffset = 0.0 instead of -44.0, matching NavigationBar.
      final androidDefault = effectiveFullNavigationBarHeight(
        textScaler: TextScaler.noScaling,
        isAndroid: true,
      );
      expect(androidDefault, greaterThan(fullNavigationBarHeight));
      expect(androidDefault, 140.0);

      final androidScaled = effectiveFullNavigationBarHeight(
        textScaler: const TextScaler.linear(1.5),
        isAndroid: true,
      );
      expect(androidScaled, scaledHeader + 44.0);
    },
  );

  testWidgets(
    'PageContentFrame top clearance expands when text scale pushes 5x header lower',
    (tester) async {
      await _pumpTrackList(tester, totalCount: 10, textScale: 1.5);

      final trackListTop = tester
          .getTopLeft(find.byType(LargeScreenTrackList))
          .dy;
      expect(
        trackListTop,
        effectiveFullNavigationBarHeight(
          textScaler: const TextScaler.linear(1.5),
        ),
      );
      expect(trackListTop, greaterThan(fullNavigationBarHeight));
    },
  );

  testWidgets(
    'LargeScreenTrackList reserves a constant desktop scrollbar gutter with zero layout jump',
    (tester) async {
      // Short list (does not overflow horizontally).
      await _pumpTrackList(tester, totalCount: 3);
      final shortGrid = tester.widget<GridView>(find.byType(GridView));
      final shortPadding = shortGrid.padding! as EdgeInsets;
      final shortHeight = tester.getSize(find.byType(GridView)).height;

      expect(shortPadding.bottom, desktopScrollbarGutter);

      // Long list (overflows horizontally so scrollbar thumb is active).
      await _pumpTrackList(tester, totalCount: 120);
      final longGrid = tester.widget<GridView>(find.byType(GridView));
      final longPadding = longGrid.padding! as EdgeInsets;
      final longHeight = tester.getSize(find.byType(GridView)).height;

      expect(longPadding.bottom, desktopScrollbarGutter);
      expect(longHeight, shortHeight);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    'LargeScreenTrackList reserves zero extra scrollbar gutter on mobile',
    (tester) async {
      await _pumpTrackList(tester, totalCount: 20);
      final grid = tester.widget<GridView>(find.byType(GridView));
      final padding = grid.padding! as EdgeInsets;

      expect(padding.bottom, 0.0);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.android),
  );

  testWidgets(
    'LargeScreenTrackList clamps height to constraints.maxHeight on ultra-short viewports',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 240);
      addTearDown(tester.view.reset);

      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      final layoutManager = StartScreenLayoutManager();
      addTearDown(sizes.dispose);
      addTearDown(responsive.dispose);
      addTearDown(layoutManager.dispose);

      // 72px maxHeight minus 24px vertical padding leaves 48px inside
      // LayoutBuilder, smaller than a single 64px row + 14px scrollbar gutter.
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: sizes),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider.value(value: layoutManager),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: PageContentFrame(
              child: Align(
                alignment: Alignment.topLeft,
                child: ConstrainedBox(
                  constraints: const BoxConstraints(
                    maxWidth: 1280,
                    maxHeight: 72,
                  ),
                  child: LargeScreenTrackList(
                    totalCount: 10,
                    getItem: _sampleTrack,
                    queries: const QueryList(),
                    mode: null,
                    reloadData: () {},
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pump(const Duration(seconds: 1));

      expect(tester.takeException(), isNull);
      final listHeight =
          tester.getSize(find.byType(LargeScreenTrackList)).height;
      final gridHeight = tester.getSize(find.byType(GridView)).height;
      expect(listHeight, lessThanOrEqualTo(72.0));
      expect(gridHeight, lessThanOrEqualTo(48.0));
      expect(
        gridHeight,
        lessThan(largeTrackListCellSize + desktopScrollbarGutter),
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );
}
