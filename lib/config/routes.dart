import 'package:fluent_ui/fluent_ui.dart';

import '../utils/build_collection_query.dart';
import '../utils/query_list.dart';
import '../utils/router/query_tracks_parameter.dart';
import '../utils/router/artist_section_parameter.dart';
import '../screens/artist/artist_detail.dart';
import '../screens/artist/artist_section_albums_provider.dart';
import '../screens/settings_laboratory/tvos_probes/tvos_probe_page.dart';
import '../screens/settings_laboratory/tvos_probes/tvos_probes_gate.dart';

import '../routes/home.dart' as home;
import '../routes/mixes.dart' as mixes;
import '../routes/tracks.dart' as tracks;
import '../routes/lyrics.dart' as lyrics;
import '../routes/search.dart' as search;
import '../routes/welcome.dart' as welcome;
import '../routes/settings.dart' as settings;
import '../routes/cover_wall.dart' as cover_wall;
import '../routes/collections.dart' as collections;
import '../routes/query_tracks.dart' as query_tracks;
import '../routes/library_home.dart' as library_home;

import '../screens/history/history_activity.dart';
import '../screens/history/history_calendar.dart';
import '../screens/history/history_clock.dart';
import '../screens/history/history_cosmos.dart';
import '../screens/history/history_entity.dart';
import '../screens/history/history_habits.dart';
import '../screens/history/history_home.dart';
import '../screens/history/history_taste.dart';
import '../screens/history/history_timeline.dart';
import '../screens/history/history_top_charts.dart';
import 'route_paths.dart';

import '../bindings/bindings.dart';
import '../utils/router/router_transition_parameter.dart';

final Map<String, WidgetBuilder> routes = {
  '/': (context) => const home.HomePage(),
  '/scanning': (context) => const welcome.ScanningPage(),
  '/library': (context) => const library_home.LibraryHomePage(),
  '/artists': (context) => const collections.CollectionPage(
        key: ValueKey("Artists"),
        collectionType: CollectionType.artist,
      ),
  '/artists/detail': (context) {
    final arguments = getQueryTracksParameter();
    if (arguments is! QueryTracksParameter) {
      throw "Invalid router parameters";
    }

    return artistDetailPage(context, arguments);
  },
  '/artists/section': (context) {
    final arguments = getArtistSectionParameter();
    if (arguments is! ArtistSectionParameter) {
      throw "Invalid router parameters";
    }

    return query_tracks.QueryTracksPage(
      queries: arguments.queries,
      title: null,
      mode: null,
    );
  },
  '/artists/albums': (context) {
    final arguments = getArtistSectionParameter();
    if (arguments is! ArtistSectionParameter) {
      throw "Invalid router parameters";
    }

    return collections.CollectionPage(
      collectionType: CollectionType.album,
      createProvider: () => ArtistSectionAlbumsProvider(
        queries: arguments.queries,
        title: arguments.title,
      ),
    );
  },
  '/albums': (context) => const collections.CollectionPage(
        key: ValueKey("Albums"),
        collectionType: CollectionType.album,
      ),
  '/albums/detail': (context) {
    final arguments = getQueryTracksParameter();
    if (arguments is! QueryTracksParameter) {
      throw "Invalid router parameters";
    }

    return query_tracks.QueryTracksPage(
      queries: QueryList(buildAlbumTrackQuery(arguments.id)),
      title: arguments.title,
      mode: null,
    );
  },
  '/genres': (context) => const collections.CollectionPage(
        key: ValueKey("Genres"),
        collectionType: CollectionType.genre,
      ),
  '/genres/detail': (context) {
    final arguments = getQueryTracksParameter();
    if (arguments is! QueryTracksParameter) {
      throw "Invalid router parameters";
    }

    return query_tracks.QueryTracksPage(
      queries: QueryList(
        [
          ("lib::genre", arguments.id.toString()),
          ("sort::track_number", "true")
        ],
      ),
      title: arguments.title,
      mode: null,
    );
  },
  '/playlists': (context) => const collections.CollectionPage(
        key: ValueKey("Playlists"),
        collectionType: CollectionType.playlist,
      ),
  '/playlists/detail': (context) {
    final arguments = getQueryTracksParameter();
    if (arguments is! QueryTracksParameter) {
      throw "Invalid router parameters";
    }

    return query_tracks.QueryTracksPage(
      queries: QueryList(
        [("lib::playlist", arguments.id.toString())],
      ),
      title: arguments.title,
      mode: null,
    );
  },
  '/mixes': (context) => const collections.CollectionPage(
        key: ValueKey("Mixes"),
        collectionType: CollectionType.mix,
      ),
  '/mixes/detail': (context) {
    final arguments = getQueryTracksParameter();
    if (arguments is! QueryTracksParameter) {
      throw "Invalid router parameters";
    }

    return mixes.MixTrackesPage(
      mixId: arguments.id,
      title: arguments.title,
    );
  },
  '/tracks': (context) => const tracks.TracksPage(),
  '/settings': (context) => const settings.SettingsHomePage(),
  '/settings/library': (context) => const settings.SettingsLibraryPage(),
  '/settings/device-access': (context) {
    final client = getRouterTransitionParameter()?.parameters;
    if (client is! ClientSummary) throw 'Invalid router parameters';
    return settings.SettingsDeviceAccessPage(client: client);
  },
  '/settings/devices': (context) => const settings.SettingsDevicesPage(),
  '/settings/neighbors': (context) => const settings.SettingsDevicesPage(),
  '/settings/server': (context) => const settings.SettingsDevicesPage(),
  '/settings/system': (context) => const settings.SettingsAnalysis(),
  '/settings/theme': (context) => const settings.SettingsTheme(),
  '/settings/language': (context) => const settings.SettingsAnalysis(),
  '/settings/playback': (context) => const settings.SettingsPlayback(),
  '/settings/log': (context) => const settings.SettingsLogPage(),
  '/settings/about': (context) => const settings.SettingsAboutPage(),
  // '/settings/test': (context) => const settings.SettingsTestPage(),
  '/settings/library_home': (context) => const settings.SettingsTheme(),
  '/settings/media_controller': (context) => const settings.SettingsTheme(),
  '/settings/assistant': (context) => const settings.SettingsAssistantPage(),
  '/settings/laboratory': (context) => const settings.SettingsLaboratory(),
  if (tvosProbesEnabled) tvosProbesRoute: (context) => const TvosProbePage(),
  '/search': (context) => const search.SearchPage(),
  '/cover_wall': (context) => const cover_wall.CoverWallPage(),
  '/lyrics': (context) => const lyrics.LyricsPage(),
  historyRoute: (context) => const HistoryHomePage(),
  historyActivityRoute: (context) => const HistoryActivityPage(),
  historyTopChartsRoute: (context) => const HistoryTopChartsPage(),
  historyCalendarRoute: (context) => const HistoryCalendarPage(),
  historyClockRoute: (context) => const HistoryClockPage(),
  historyTasteRoute: (context) => const HistoryTastePage(),
  historyHabitsRoute: (context) => const HistoryHabitsPage(),
  historyCosmosRoute: (context) => const HistoryCosmosPage(),
  historyTimelineRoute: (context) => const HistoryTimelinePage(),
  historyEntityRoute: (context) => const HistoryEntityPage(),
};
