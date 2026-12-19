import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/router/navigation.dart';
import '../utils/navigation/navigation_item.dart';
import '../providers/router_path.dart';
import '../screens/settings_laboratory/tvos_probes/tvos_probes_gate.dart';
import '../utils/l10n.dart';
import 'route_paths.dart';

final List<NavigationItem> navigationItems = [
  NavigationItem(
    (context) => S.of(context).rune,
    '/',
    onTap: (context) {
      final path = $router.path;

      if (path != '/library') {
        if ($hasLibraryNavigator) {
          $replace('/library');
        } else if ($$hasRootNavigator) {
          $$replace('/library');
        }
      }
    },
    children: [
      NavigationItem(
        (context) => S.of(context).library,
        '/library',
        shortcuts: [
          const SingleActivator(LogicalKeyboardKey.home),
          const SingleActivator(alt: true, LogicalKeyboardKey.keyL)
        ],
        children: [
          NavigationItem(
            (context) => S.of(context).search,
            '/search',
            zuneOnly: true,
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyS)
            ],
          ),
          NavigationItem(
            (context) => S.of(context).artists,
            '/artists',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyR)
            ],
            children: [
              NavigationItem(
                // Above the pages of its sections the header names the artist,
                // see headerParent.
                (context) => S.of(context).artistQuery,
                '/artists/detail',
                hidden: true,
                children: [
                  NavigationItem(
                    (context) => S.of(context).artistQuery,
                    '/artists/section',
                    hidden: true,
                  ),
                  NavigationItem(
                    (context) => S.of(context).artistQuery,
                    '/artists/albums',
                    hidden: true,
                  ),
                ],
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).albums,
            '/albums',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyA)
            ],
            children: [
              NavigationItem(
                (context) => S.of(context).artistQuery,
                '/albums/detail',
                hidden: true,
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).genres,
            '/genres',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyG)
            ],
            children: [
              NavigationItem(
                (context) => S.of(context).genreQuery,
                '/genres/detail',
                hidden: true,
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).playlists,
            '/playlists',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyP)
            ],
            children: [
              NavigationItem(
                (context) => S.of(context).playlistQuery,
                '/playlists/detail',
                hidden: true,
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).mixes,
            '/mixes',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyM)
            ],
            children: [
              NavigationItem(
                (context) => S.of(context).mixQuery,
                '/mixes/detail',
                hidden: true,
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).tracks,
            '/tracks',
            shortcuts: [
              const SingleActivator(alt: true, LogicalKeyboardKey.keyT)
            ],
          ),
        ],
      ),
      NavigationItem(
        (context) => S.of(context).history,
        historyRoute,
        shortcuts: [
          const SingleActivator(alt: true, LogicalKeyboardKey.keyH)
        ],
        children: [
          NavigationItem(
            (context) => S.of(context).historyActivity,
            historyActivityRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyTopCharts,
            historyTopChartsRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyCalendar,
            historyCalendarRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyClock,
            historyClockRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyTaste,
            historyTasteRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyHabits,
            historyHabitsRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyCosmos,
            historyCosmosRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyTimeline,
            historyTimelineRoute,
          ),
          NavigationItem(
            (context) => S.of(context).historyEntity,
            historyEntityRoute,
            hidden: true,
          ),
        ],
      ),
      NavigationItem(
        (context) => S.of(context).settings,
        '/settings',
        shortcuts: [
          const SingleActivator(
            control: true,
            alt: true,
            LogicalKeyboardKey.keyS,
          )
        ],
        children: [
          NavigationItem(
            (context) => S.of(context).library,
            '/settings/library',
          ),
          NavigationItem(
            (context) => S.of(context).devices,
            '/settings/devices',
            children: [
              NavigationItem(
                (context) => S.of(context).customizeDevice,
                '/settings/device-access',
                hidden: true,
              ),
            ],
          ),
          NavigationItem(
            (context) => S.of(context).playback,
            '/settings/playback',
          ),
          NavigationItem(
            (context) => S.of(context).theme,
            '/settings/theme',
          ),
          NavigationItem(
            (context) => S.of(context).assistant,
            '/settings/assistant',
          ),
          NavigationItem(
            (context) => S.of(context).system,
            '/settings/system',
          ),
          NavigationItem(
            (context) => S.of(context).log,
            '/settings/log',
          ),
          NavigationItem(
            (context) => S.of(context).about,
            '/settings/about',
          ),
          NavigationItem(
            (context) => S.of(context).laboratory,
            '/settings/laboratory',
            mysteriousOnly: true,
          ),
          if (tvosProbesEnabled)
            NavigationItem((context) => 'tvOS probes', tvosProbesRoute),
          // NavigationItem((_) => 'Test', '/settings/test'),
        ],
      ),
    ],
  ),
  // We must keep this here to make page transition parsing works correctly!
  NavigationItem((context) => S.of(context).search, '/search'),
];
