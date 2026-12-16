import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../l10n/app_localizations.dart';
import '../../providers/responsive_providers.dart';
import '../../utils/query_list.dart';
import '../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';
import '../../widgets/tile/rolling_cover_circles.dart';
import '../../widgets/track_list/small_screen_track_list.dart';
import '../../widgets/track_list/utils/internal_media_file.dart';

InternalMediaFile _track(int id) => InternalMediaFile(
  id: id,
  path: '/music/$id.flac',
  artist: 'Artist $id',
  album: 'Album $id',
  title: 'Track $id',
  duration: 180,
  coverArtPath: '',
  trackNumber: id,
);

void main() {
  testWidgets(
    'SmallScreenTrackList with non-null header renders header and items via SliverPrototypeExtentList',
    (tester) async {
      final items = List.generate(6, (i) => _track(i + 1));

      final screenSize = ScreenSizeProvider(null, false);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: screenSize),
            ChangeNotifierProvider<ResponsiveProvider>(
              create: (_) => ResponsiveProvider(screenSize),
            ),
            ChangeNotifierProvider<StartScreenLayoutManager>(
              create: (_) => StartScreenLayoutManager(),
            ),
          ],
          child: FluentApp(
            locale: const Locale('en'),
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: RevealEffectContext(
              child: PageContentFrame(
                child: SmallScreenTrackList(
                  totalCount: items.length,
                  getItem: (index) => items[index],
                  queries: const QueryList([('lib::all', 'true')]),
                  mode: null,
                  reloadData: () {},
                  header: const SizedBox(
                    height: 80,
                    child: Center(child: Text('Album Header')),
                  ),
                ),
              ),
            ),
          ),
        ),
      );

      expect(find.text('Album Header'), findsOneWidget);
      expect(find.byType(SliverPrototypeExtentList), findsOneWidget);
      expect(find.text('Track 1'), findsOneWidget);
      expect(find.text('Track 6'), findsOneWidget);
    },
  );

  testWidgets(
    'RollingCoverCircles stops rest timer when TickerMode is disabled',
    (tester) async {
      Widget buildCircles({required bool tickerEnabled}) {
        return FluentApp(
          home: TickerMode(
            enabled: tickerEnabled,
            child: const SizedBox(
              width: 120,
              height: 120,
              child: RollingCoverCircles(
                paths: [],
                cells: 2,
                size: 120,
                background: Color(0xFF000000),
                fillers: [Color(0xFF111111), Color(0xFF222222)],
              ),
            ),
          ),
        );
      }

      await tester.pumpWidget(buildCircles(tickerEnabled: true));
      final state = tester.state<RollingCoverCirclesState>(
        find.byType(RollingCoverCircles),
      );
      expect(state.move, isNull);

      // Disabling TickerMode cancels any pending rest timer and stays idle past rollingRestMax.
      await tester.pumpWidget(buildCircles(tickerEnabled: false));
      await tester.pump(rollingRestMax + const Duration(seconds: 1));
      expect(state.move, isNull);
      expect(state.fade, isNull);
    },
  );
}
