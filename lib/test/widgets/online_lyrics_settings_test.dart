import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/broadcast.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/providers/library_registry.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/main.dart' show cafeMode, rootNavigatorKey;
import 'package:rune/screens/lyrics/lyrics.dart';
import 'package:rune/screens/settings_library/settings_library.dart';
import 'package:rune/screens/settings_playback/widgets/online_lyrics_setting.dart';
import 'package:rune/providers/playing_item_capabilities.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/utils/api/online_lyrics.dart';
import 'package:rune/utils/api/request_failure.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/settings/settings_action_block.dart';
import 'package:rune/widgets/settings/settings_box_toggle.dart';
import 'package:rune/utils/playing_item.dart';

final _strings = lookupAppLocalizations(const Locale('en'));

const _alias = 'Streaming';

LibraryRecordSummary _appleRecord() => const LibraryRecordSummary(
  shareSync: false,
  recordId: 'streaming-record',
  alias: _alias,
  kind: LibraryRecordKindSummaryAppleMusic(),
  signedIn: true,
);

const _refused = RequestFailure(
  'SetOnlineLyricsRequest',
  RequestErrorKind.internal,
  'Could not save online lyrics setting',
);

class _Broadcast extends ChangeNotifier implements BroadcastProvider {
  @override
  List<ClientSummary> get users => const [];

  @override
  void fetchUsers() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _LibraryManager extends ChangeNotifier implements LibraryManagerProvider {
  @override
  bool isAppleMusicSyncing(String libraryId) => false;

  @override
  bool isSavingAppleMusicSyncMixes(String libraryId) => false;

  @override
  bool appleMusicSyncMixes(String libraryId, bool? recorded) =>
      recorded ?? false;

  @override
  dynamic noSuchMethod(Invocation invocation) => null;
}

class _FakePlaybackStatus extends ChangeNotifier
    implements PlaybackStatusProvider {
  _FakePlaybackStatus() {
    playbackStatus
      ..state = PlaybackState.playing
      ..duration = 120
      ..ready = true;
  }

  @override
  final playbackStatus = PlaybackStatusState();

  @override
  final progressNotifier = ValueNotifier((
    progressSeconds: 1.0,
    progressPercentage: 0.01,
  ));

  @override
  PlayingItem? get playingItem => const PlayingItem.subsonicTrack(
    libraryId: 'lib-1',
    trackId: 'track-1',
  );

  @override
  void dispose() {
    progressNotifier.dispose();
    super.dispose();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Future<StreamController<bool>> _pumpOnlineLyricsSetting(
  WidgetTester tester, {
  bool initial = false,
  required List<bool> saved,
  Object? Function()? failure,
}) async {
  final updates = StreamController<bool>.broadcast();
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  addTearDown(updates.close);
  addTearDown(responsive.dispose);
  addTearDown(sizes.dispose);

  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
        ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
      ],
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        locale: const Locale('en'),
        home: NavigationView(
          content: OnlineLyricsSetting(
            loadOnlineLyrics: () async => initial,
            saveOnlineLyrics: (enabled) async {
              saved.add(enabled);
              final error = failure?.call();
              if (error != null) throw error;
            },
            updates: updates.stream,
          ),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  await tester.pump(const Duration(seconds: 1));
  return updates;
}

bool _switchChecked(WidgetTester tester) =>
    tester.widget<ToggleSwitch>(find.byType(ToggleSwitch)).checked;

void main() {
  testWidgets(
    'OnlineLyricsSetting defaults off, displays Title Case title and LRCLIB subtitle, and saves toggles',
    (tester) async {
      final saved = <bool>[];
      await _pumpOnlineLyricsSetting(tester, initial: false, saved: saved);

      expect(find.byType(SettingsBoxToggle), findsOneWidget);
      expect(find.byType(SettingsActionBlock), findsNothing);
      expect(find.byIcon(Symbols.info), findsOneWidget);
      expect(find.byType(IconButton), findsOneWidget);
      expect(find.text(_strings.onlineLyrics), findsOneWidget);
      expect(find.text(_strings.onlineLyricsSubtitle), findsOneWidget);
      expect(_strings.onlineLyrics, 'Online lyrics');
      expect(_strings.onlineLyricsSubtitle, contains('LRCLIB'));
      expect(_strings.onlineLyricsSubtitle.endsWith('.'), isTrue);
      expect(_switchChecked(tester), isFalse);
      expect(saved, isEmpty);

      await tester.tap(find.byType(ToggleSwitch));
      await tester.pumpAndSettle();
      expect(saved, [true]);
      expect(_switchChecked(tester), isTrue);

      await tester.tap(find.byType(ToggleSwitch));
      await tester.pumpAndSettle();
      expect(saved, [true, false]);
      expect(_switchChecked(tester), isFalse);
    },
  );

  testWidgets(
    'OnlineLyricsSetting reverts switch and shows error dialog when save fails',
    (tester) async {
      final saved = <bool>[];
      await _pumpOnlineLyricsSetting(
        tester,
        initial: false,
        saved: saved,
        failure: () => _refused,
      );

      await tester.tap(find.byType(ToggleSwitch));
      await tester.pumpAndSettle();
      expect(saved, [true]);
      expect(_switchChecked(tester), isFalse);
      expect(find.byType(ContentDialog), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(ContentDialog),
          matching: find.text(_strings.onlineLyrics),
        ),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'OnlineLyricsSetting follows live hub updates such as factory reset',
    (tester) async {
      final saved = <bool>[];
      final updates = await _pumpOnlineLyricsSetting(
        tester,
        initial: true,
        saved: saved,
      );
      expect(_switchChecked(tester), isTrue);

      updates.add(false);
      await tester.pumpAndSettle();
      expect(_switchChecked(tester), isFalse);
    },
  );

  testWidgets(
    'SettingsLibraryPage no longer renders a per-library Lyrics button',
    (tester) async {
      final registry = LibraryRegistryProvider(
        loadRecords: () async => ListLibraryRecordsResponse(
          records: [_appleRecord()],
          invalidRecords: const [],
        ),
        recordsChanged: const Stream.empty(),
      );
      final broadcast = _Broadcast();
      final manager = _LibraryManager();
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(registry.dispose);
      addTearDown(broadcast.dispose);
      addTearDown(manager.dispose);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);
      await registry.ready;

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<LibraryRegistryProvider>.value(
              value: registry,
            ),
            ChangeNotifierProvider<BroadcastProvider>.value(value: broadcast),
            ChangeNotifierProvider<LibraryManagerProvider>.value(
              value: manager,
            ),
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: SettingsLibraryPage(
              loadLibraries: () async =>
                  const ListLocalLibrariesResponse(libraries: []),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.tap(find.text(_alias));
      await tester.pump();

      final row = find.ancestor(
        of: find.text(_alias),
        matching: find.byType(ListTile),
      );
      final buttons = tester
          .widgetList<Button>(
            find.descendant(of: row, matching: find.byType(Button)),
          )
          .map((button) => (button.child as Text).data)
          .toList();
      expect(buttons, [
        _strings.switchTo,
        _strings.removeLibrary,
        _strings.syncNow,
      ]);
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting ignores stale initial load after a live update',
    (tester) async {
      final loadCompleter = Completer<bool>();
      final updates = StreamController<bool>.broadcast();
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(updates.close);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyrics: () => loadCompleter.future,
                saveOnlineLyrics: (_) async {},
                updates: updates.stream,
              ),
            ),
          ),
        ),
      );
      await tester.pump();

      updates.add(true);
      await tester.pumpAndSettle();
      expect(_switchChecked(tester), isTrue);

      loadCompleter.complete(false);
      await tester.pumpAndSettle();
      expect(_switchChecked(tester), isTrue);
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting shows error dialog when initial load fails',
    (tester) async {
      final updates = StreamController<bool>.broadcast();
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(updates.close);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyrics: () async => throw _refused,
                saveOnlineLyrics: (_) async {},
                updates: updates.stream,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byType(ContentDialog), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'SettingsLibraryPage factory reset resets online lyrics once even with no records',
    (tester) async {
      cafeMode = false;
      var resets = 0;
      final registry = LibraryRegistryProvider(
        loadRecords: () async => const ListLibraryRecordsResponse(
          records: [],
          invalidRecords: [],
        ),
        recordsChanged: const Stream.empty(),
      );
      final broadcast = _Broadcast();
      final manager = _LibraryManager();
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(registry.dispose);
      addTearDown(broadcast.dispose);
      addTearDown(manager.dispose);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);
      await registry.ready;

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<LibraryRegistryProvider>.value(
              value: registry,
            ),
            ChangeNotifierProvider<BroadcastProvider>.value(value: broadcast),
            ChangeNotifierProvider<LibraryManagerProvider>.value(
              value: manager,
            ),
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            navigatorKey: rootNavigatorKey,
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            initialRoute: '/settings',
            routes: {
              '/': (_) => const SizedBox.shrink(),
              '/settings': (_) => SettingsLibraryPage(
                loadLibraries: () async =>
                    const ListLocalLibrariesResponse(libraries: []),
                onResetOnlineLyrics: () async => resets++,
              ),
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.widgetWithText(Button, _strings.resetLibrary));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, _strings.resetLibrary));
      await tester.pumpAndSettle();

      expect(resets, 1);
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'SettingsLibraryPage factory reset shows error dialog when resetting online lyrics fails',
    (tester) async {
      cafeMode = false;
      final registry = LibraryRegistryProvider(
        loadRecords: () async => const ListLibraryRecordsResponse(
          records: [],
          invalidRecords: [],
        ),
        recordsChanged: const Stream.empty(),
      );
      final broadcast = _Broadcast();
      final manager = _LibraryManager();
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(registry.dispose);
      addTearDown(broadcast.dispose);
      addTearDown(manager.dispose);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);
      await registry.ready;

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<LibraryRegistryProvider>.value(
              value: registry,
            ),
            ChangeNotifierProvider<BroadcastProvider>.value(value: broadcast),
            ChangeNotifierProvider<LibraryManagerProvider>.value(
              value: manager,
            ),
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            navigatorKey: rootNavigatorKey,
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            initialRoute: '/settings',
            routes: {
              '/': (_) => const SizedBox.shrink(),
              '/settings': (_) => SettingsLibraryPage(
                loadLibraries: () async =>
                    const ListLocalLibrariesResponse(libraries: []),
                onResetOnlineLyrics: () async => throw _refused,
              ),
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.widgetWithText(Button, _strings.resetLibrary));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, _strings.resetLibrary));
      await tester.pumpAndSettle();

      expect(find.byType(ContentDialog), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(ContentDialog),
          matching: find.text(_strings.onlineLyrics),
        ),
        findsOneWidget,
      );
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting opens cache sheet on info button, refreshes live, and clears in place',
    (tester) async {
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      final updates = StreamController<OnlineLyricsStatus>.broadcast();
      addTearDown(updates.close);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      var loadCalls = 0;
      var clearedCalls = 0;
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyricsStatus: () async {
                  loadCalls++;
                  if (loadCalls == 1) {
                    return const OnlineLyricsStatus(
                      enabled: false,
                      cachedTracks: 0,
                      cacheEntries: 0,
                      cacheSizeBytes: 0,
                    );
                  }
                  return const OnlineLyricsStatus(
                    enabled: false,
                    cachedTracks: 1,
                    cacheEntries: 2,
                    cacheSizeBytes: 1536,
                  );
                },
                saveOnlineLyrics: (_) async {},
                clearCache: () async {
                  clearedCalls++;
                  return const OnlineLyricsStatus(
                    enabled: false,
                    cacheGeneration: 1,
                  );
                },
                statusUpdates: updates.stream,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(loadCalls, 1);
      expect(find.byType(ContentDialog), findsNothing);
      expect(find.byType(SettingsActionBlock), findsNothing);

      // Opening the info sheet immediately fetches fresh disk stats.
      await tester.tap(find.byIcon(Symbols.info));
      await tester.pumpAndSettle();
      expect(loadCalls, 2);
      expect(find.byType(ContentDialog), findsOneWidget);
      expect(find.text(_strings.onlineLyricsCache), findsOneWidget);
      expect(
        find.text(_strings.clearOnlineLyricsCacheSubtitle),
        findsOneWidget,
      );
      expect(
        find.text(_strings.onlineLyricsCacheSummary(1, '1.5 KB')),
        findsOneWidget,
      );
      final clearButtonFinder = find.widgetWithText(
        FilledButton,
        _strings.clearOnlineLyricsCache,
      );
      expect(tester.widget<FilledButton>(clearButtonFinder).onPressed, isNotNull);

      // Entries-only state while toggle is OFF still enables Clear cache.
      updates.add(
        const OnlineLyricsStatus(
          enabled: false,
          cachedTracks: 0,
          cacheEntries: 3,
          cacheSizeBytes: 512,
        ),
      );
      await tester.pumpAndSettle();
      expect(
        find.text(_strings.onlineLyricsCacheEntriesSummary(3, '512 B')),
        findsOneWidget,
      );
      expect(tester.widget<FilledButton>(clearButtonFinder).onPressed, isNotNull);

      // Clicking Clear cache clears in place with no nested second confirmation dialog.
      await tester.tap(clearButtonFinder);
      await tester.pumpAndSettle();
      expect(clearedCalls, 1);
      expect(find.byType(ContentDialog), findsOneWidget);
      expect(find.text(_strings.onlineLyricsCacheEmpty), findsOneWidget);
      expect(tester.widget<FilledButton>(clearButtonFinder).onPressed, isNull);

      // Close sheet cleanly via Close button.
      await tester.tap(find.widgetWithText(Button, _strings.close));
      await tester.pumpAndSettle();
      expect(find.byType(ContentDialog), findsNothing);
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting cache sheet shows locale-formatted MB size in German',
    (tester) async {
      final deStrings = lookupAppLocalizations(const Locale('de'));
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('de'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyricsStatus: () async => const OnlineLyricsStatus(
                  enabled: true,
                  cachedTracks: 12,
                  cacheEntries: 12,
                  cacheSizeBytes: 1536 * 1024,
                ),
                saveOnlineLyrics: (_) async {},
                clearCache: () async => const OnlineLyricsStatus(enabled: true),
                statusUpdates: const Stream.empty(),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.byIcon(Symbols.info));
      await tester.pumpAndSettle();
      expect(
        find.text(deStrings.onlineLyricsCacheSummary(12, '1,5 MB')),
        findsOneWidget,
      );
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting shows error dialog and preserves stats when clear cache fails',
    (tester) async {
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyricsStatus: () async => const OnlineLyricsStatus(
                  enabled: true,
                  cachedTracks: 4,
                  cacheEntries: 5,
                  cacheSizeBytes: 2048,
                ),
                saveOnlineLyrics: (_) async {},
                clearCache: () async => throw _refused,
                statusUpdates: const Stream.empty(),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.byIcon(Symbols.info));
      await tester.pumpAndSettle();
      await tester.tap(
        find.widgetWithText(FilledButton, _strings.clearOnlineLyricsCache),
      );
      await tester.pumpAndSettle();

      expect(find.byType(ContentDialog), findsNWidgets(2));
      expect(
        find.text(_strings.onlineLyricsCacheSummary(4, '2.0 KB')),
        findsOneWidget,
      );
      // Dismiss error dialog; stats inside cache sheet remain preserved.
      await tester.tap(
        find.descendant(
          of: find.byType(ContentDialog).last,
          matching: find.byType(FilledButton),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        find.text(_strings.onlineLyricsCacheSummary(4, '2.0 KB')),
        findsOneWidget,
      );
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'OnlineLyricsSetting and cache sheet do not overflow at narrow desktop and mobile widths',
    (tester) async {
      for (final width in [220.0, 320.0]) {
        tester.view.physicalSize = Size(width, 720);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(() {
          tester.view.resetPhysicalSize();
          tester.view.resetDevicePixelRatio();
        });

        final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
        final responsive = ResponsiveProvider(sizes, () async => null);
        addTearDown(responsive.dispose);
        addTearDown(sizes.dispose);

        await tester.pumpWidget(
          MultiProvider(
            providers: [
              ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
              ChangeNotifierProvider<ResponsiveProvider>.value(
                value: responsive,
              ),
            ],
            child: FluentApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              locale: const Locale('en'),
              home: NavigationView(
                content: Align(
                  alignment: Alignment.topLeft,
                  child: SizedBox(
                    width: width,
                    child: OnlineLyricsSetting(
                      loadOnlineLyricsStatus: () async =>
                          const OnlineLyricsStatus(
                            enabled: true,
                            cachedTracks: 128,
                            cacheEntries: 140,
                            cacheSizeBytes: 1572864,
                          ),
                      saveOnlineLyrics: (_) async {},
                      clearCache: () async =>
                          const OnlineLyricsStatus(enabled: true),
                      statusUpdates: const Stream.empty(),
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull, reason: 'inline width=$width');

        await tester.tap(find.byIcon(Symbols.info));
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull, reason: 'dialog width=$width');

        await tester.tap(find.widgetWithText(Button, _strings.close));
        await tester.pumpAndSettle();
        await tester.pump(const Duration(seconds: 1));
      }
    },
  );

  testWidgets(
    'formatOnlineLyricsCacheSize formats bytes, KB, and MB cleanly across locales',
    (tester) async {
      expect(formatOnlineLyricsCacheSize(0), '0 B');
      expect(formatOnlineLyricsCacheSize(512), '512 B');
      expect(formatOnlineLyricsCacheSize(1536), '1.5 KB');
      expect(formatOnlineLyricsCacheSize(128 * 1024), '128 KB');
      expect(formatOnlineLyricsCacheSize(1536 * 1024), '1.5 MB');
      expect(formatOnlineLyricsCacheSize(128 * 1024 * 1024), '128 MB');
      expect(formatOnlineLyricsCacheSize(1536 * 1024, locale: 'en'), '1.5 MB');
      expect(formatOnlineLyricsCacheSize(1536 * 1024, locale: 'de'), '1,5 MB');
      for (final customLocale in const [
        'ja_Kana',
        'ja_Nise',
        'zh_Hant_LZH',
        'zh_Hant_NAN',
        'en_EO',
      ]) {
        expect(
          formatOnlineLyricsCacheSize(1536 * 1024, locale: customLocale),
          isNotEmpty,
          reason: 'locale=$customLocale',
        );
      }
    },
  );

  testWidgets(
    'OnlineLyricsSetting Retry inside cache sheet recovers both sheet and page switch',
    (tester) async {
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      var attempts = 0;
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: NavigationView(
              content: OnlineLyricsSetting(
                loadOnlineLyricsStatus: () async {
                  attempts++;
                  if (attempts <= 2) throw _refused;
                  return const OnlineLyricsStatus(
                    enabled: true,
                    cachedTracks: 2,
                    cacheEntries: 2,
                    cacheSizeBytes: 1536,
                  );
                },
                saveOnlineLyrics: (_) async {},
                clearCache: () async =>
                    const OnlineLyricsStatus(enabled: true),
                statusUpdates: const Stream.empty(),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      // Dismiss initial load error dialog.
      expect(find.byType(ContentDialog), findsOneWidget);
      await tester.tap(
        find.descendant(
          of: find.byType(ContentDialog),
          matching: find.byType(FilledButton),
        ),
      );
      await tester.pumpAndSettle();
      expect(attempts, 1);
      expect(tester.widget<ToggleSwitch>(find.byType(ToggleSwitch)).onChanged, isNull);

      // Open cache sheet; second attempt also fails and reveals Retry primary button.
      await tester.tap(find.byIcon(Symbols.info));
      await tester.pumpAndSettle();
      expect(attempts, 2);

      final retryButton = find.widgetWithText(FilledButton, _strings.retry);
      expect(retryButton, findsOneWidget);
      await tester.tap(retryButton);
      await tester.pumpAndSettle();

      expect(attempts, 3);
      expect(
        find.text(_strings.onlineLyricsCacheSummary(2, '1.5 KB')),
        findsOneWidget,
      );
      expect(find.widgetWithText(FilledButton, _strings.retry), findsNothing);

      // Parent toggle switch also recovered and is enabled + checked.
      expect(_switchChecked(tester), isTrue);
      expect(
        tester.widget<ToggleSwitch>(find.byType(ToggleSwitch)).onChanged,
        isNotNull,
      );
      await tester.pump(const Duration(seconds: 1));
    },
  );

  testWidgets(
    'LyricsPage reloads lyrics when cacheGeneration changes',
    (tester) async {
      var loads = 0;
      final statusUpdates = StreamController<OnlineLyricsStatus>.broadcast();
      final status = _FakePlaybackStatus();
      final capabilities = PlayingItemCapabilitiesProvider(
        changes: const Stream.empty(),
      );
      final scenes = VisualizerScenesProvider();
      final tiers = VisualizerTierProvider(autoLoad: false);
      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      addTearDown(statusUpdates.close);
      addTearDown(status.dispose);
      addTearDown(capabilities.dispose);
      addTearDown(scenes.dispose);
      addTearDown(tiers.dispose);
      addTearDown(responsive.dispose);
      addTearDown(sizes.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
            ChangeNotifierProvider<PlayingItemCapabilitiesProvider>.value(
              value: capabilities,
            ),
            ChangeNotifierProvider<VisualizerScenesProvider>.value(
              value: scenes,
            ),
            ChangeNotifierProvider<VisualizerTierProvider>.value(value: tiers),
            ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
            ChangeNotifierProvider<ResponsiveProvider>.value(value: responsive),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            locale: const Locale('en'),
            home: RevealEffectContext(
              child: LyricsPage(
                loadLyrics: (_) async {
                  loads++;
                  return [
                    LyricContentLine(
                      startTime: 0,
                      endTime: 2000,
                      sections: [
                        LyricContentLineSection(
                          startTime: 0,
                          endTime: 2000,
                          content: 'Load $loads',
                        ),
                      ],
                    ),
                  ];
                },
                onlineLyricsStatusUpdates: statusUpdates.stream,
                buildSceneSurface: (_) => const SizedBox.shrink(),
                loadScene: (_) {},
                sendSceneLyrics: (_) {},
              ),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(loads, 1);

      // First status update initializes tracking and triggers reload.
      statusUpdates.add(
        const OnlineLyricsStatus(enabled: true, cacheGeneration: 0),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(loads, 2);

      // Same enabled + cacheGeneration does not reload.
      statusUpdates.add(
        const OnlineLyricsStatus(enabled: true, cacheGeneration: 0),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(loads, 2);

      // Bumping cacheGeneration triggers reload even when enabled stays true.
      statusUpdates.add(
        const OnlineLyricsStatus(enabled: true, cacheGeneration: 1),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(loads, 3);
      await tester.pump(const Duration(seconds: 1));
    },
  );
}
