import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/broadcast.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/providers/library_registry.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/main.dart' show cafeMode, rootNavigatorKey;
import 'package:rune/screens/settings_library/settings_library.dart';
import 'package:rune/screens/settings_playback/widgets/online_lyrics_setting.dart';
import 'package:rune/utils/api/request_failure.dart';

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

      expect(find.text(_strings.onlineLyrics), findsOneWidget);
      expect(find.text(_strings.onlineLyricsSubtitle), findsOneWidget);
      expect(_strings.onlineLyrics, 'Online Lyrics');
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
}
