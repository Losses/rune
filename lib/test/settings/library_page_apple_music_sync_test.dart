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
import 'package:rune/screens/settings_library/settings_library.dart';
import 'package:rune/screens/settings_library/widgets/progress_button.dart';
import 'package:rune/utils/device_sign_in.dart';
import 'package:rune/utils/hosted_player/apple_music_host.dart';
import 'package:rune/utils/hosted_player/hosted_player.dart';
import 'package:rune/utils/hosted_player/platform_hosts.dart';

final _strings = lookupAppLocalizations(const Locale('en'));

const _recordId = 'apple-record';

const _signedIn = LibraryRecordSummary(
  recordId: _recordId,
  alias: 'Apple Music',
  shareSync: false,
  kind: LibraryRecordKindSummaryAppleMusic(),
  signedIn: true,
);

const _notSignedIn = LibraryRecordSummary(
  recordId: _recordId,
  alias: 'Apple Music',
  shareSync: false,
  kind: LibraryRecordKindSummaryAppleMusic(),
  signedIn: false,
);

const _local = LibraryRecordSummary(
  recordId: 'local-1',
  alias: 'Local',
  shareSync: false,
  kind: LibraryRecordKindSummaryLocal(
    libraryId: 'library-local',
    path: '/music/Local',
  ),
);

const _authorization = HostAuthorization(
  token: 'user-token',
  developerToken: 'developer-token',
);

const _refused = HostAuthorizationFailed(HostAuthorizationFailure.refused);

/// A failure that may pass by itself, as without a network.
const _noToken = HostAuthorizationFailed(HostAuthorizationFailure.noToken);

const _mixesSynced = LibraryRecordSummary(
  recordId: _recordId,
  alias: 'Apple Music',
  shareSync: false,
  kind: LibraryRecordKindSummaryAppleMusic(),
  signedIn: true,
  syncMixes: true,
);

/// A host whose answer waits for the test.
class _PendingHost implements AuthorizingHost {
  final answer = Completer<HostAuthorizationResult>();
  final calls = <bool>[];

  @override
  Future<HostAuthorizationResult> authorize({bool interactive = false}) {
    calls.add(interactive);
    return answer.future;
  }

  @override
  Stream<void> get accessLost => const Stream.empty();

  @override
  void handle(
    Map<String, dynamic> command,
    void Function(Map<String, dynamic>) emit,
  ) {}
}

AppleMusicSyncSummary _summary({
  int failedItems = 0,
  int localOnlyRemovals = 0,
  int localOnlyRenames = 0,
}) => AppleMusicSyncSummary(
  likesPushed: 4,
  unlikesPushed: 0,
  likesPulled: 2,
  unlikesPulled: 0,
  playlistsCreated: 1,
  playlistsPulled: 3,
  playlistsRemoved: 0,
  playlistsUpdated: 0,
  tracksPushed: 10,
  tracksPulled: 20,
  tracksRemoved: 0,
  holdingTracksPushed: 0,
  unsyncedTracks: 0,
  failedItems: failedItems,
  localOnlyRemovals: localOnlyRemovals,
  localOnlyReorders: 0,
  localOnlyRenames: localOnlyRenames,
  localOnlyRegroups: 0,
  localOnlyDeletedPlaylists: 0,
  localOnlyKeptPlaylists: 0,
  readOnlyPlaylistEdits: 0,
  localOnlyLikes: 0,
  accountChanged: false,
  unconfirmedTracks: 0,
  waitingPlaylists: const [],
  mismatchedPlaylists: const [],
  waitingFolders: const [],
  waitingMixesPlaylist: false,
);

SyncAppleMusicLibraryResponse _ended({
  AppleMusicSyncFailure? failure,
  AppleMusicSyncSummary? summary,
}) => SyncAppleMusicLibraryResponse(
  failure: failure,
  summary: summary ?? _summary(),
);

class _Broadcast extends ChangeNotifier implements BroadcastProvider {
  @override
  List<ClientSummary> get users => const [];

  @override
  void fetchUsers() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// A host that answers each call with the next of [results]. The last one
/// repeats.
class _Host implements AuthorizingHost {
  _Host(this.results);

  final List<HostAuthorizationResult> results;
  final calls = <bool>[];

  @override
  Future<HostAuthorizationResult> authorize({bool interactive = false}) async {
    calls.add(interactive);
    return results[(calls.length - 1).clamp(0, results.length - 1)];
  }

  @override
  Stream<void> get accessLost => const Stream.empty();

  @override
  void handle(
    Map<String, dynamic> command,
    void Function(Map<String, dynamic>) emit,
  ) {}
}

/// A hub whose Apple Music syncs end when the test says so, and which notes the
/// sign-ins and syncs it is asked for in [events], in order.
class _Hub {
  final events = <String>[];
  final _pending = <Completer<SyncAppleMusicLibraryResponse>>[];
  final _saving = <Completer<void>>[];

  late final manager = LibraryManagerProvider(
    sendScanRequest: (_) {},
    libraryTaskStates: const Stream.empty(),
    requestFailures: const Stream.empty(),
    syncAppleMusicLibrary: (libraryId) {
      events.add('sync $libraryId');
      final pending = Completer<SyncAppleMusicLibraryResponse>();
      _pending.add(pending);
      return pending.future;
    },
    setAppleMusicSyncMixes: (libraryId, enabled) {
      events.add('sync mixes $libraryId $enabled');
      final saving = Completer<void>();
      _saving.add(saving);
      return saving.future;
    },
  );

  /// Ends the save of whether mixes sync that was asked for first.
  void saved([Object? error]) {
    final saving = _saving.removeAt(0);
    error == null ? saving.complete() : saving.completeError(error);
  }

  /// Ends the sync that was asked for first and has not ended yet.
  void end(SyncAppleMusicLibraryResponse response) =>
      _pending.removeAt(0).complete(response);

  void fail(Object error) => _pending.removeAt(0).completeError(error);
}

Future<void> _pumpPage(
  WidgetTester tester,
  _Hub hub, {
  required List<LibraryRecordSummary> records,
  AuthorizingHost? host,
}) async {
  final registry = LibraryRegistryProvider(
    loadRecords: () async =>
        ListLibraryRecordsResponse(records: records, invalidRecords: const []),
    signInService: (recordId, _) async => hub.events.add('sign in $recordId'),
  );
  final signIns = DeviceSignIns(
    registry,
    methods: platformSignInMethods,
    hosts: {AppleMusicHost.family: ?host},
  );
  final broadcast = _Broadcast();
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  final responsive = ResponsiveProvider(sizes, () async => null);
  addTearDown(registry.dispose);
  addTearDown(broadcast.dispose);
  addTearDown(hub.manager.dispose);
  addTearDown(responsive.dispose);
  addTearDown(sizes.dispose);
  await registry.ready;

  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<LibraryRegistryProvider>.value(value: registry),
        Provider<DeviceSignIns>.value(value: signIns),
        ChangeNotifierProvider<BroadcastProvider>.value(value: broadcast),
        ChangeNotifierProvider<LibraryManagerProvider>.value(
          value: hub.manager,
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
  // Lets the screen size provider's debounce fire while the page is mounted.
  await tester.pump(const Duration(seconds: 1));
  await tester.pump();
}

Finder _row(LibraryRecordSummary record) =>
    find.ancestor(of: find.text(record.alias), matching: find.byType(ListTile));

Finder _inRow(LibraryRecordSummary record, Finder matching) =>
    find.descendant(of: _row(record), matching: matching);

Finder _inDialog(Finder matching) =>
    find.descendant(of: find.byType(ContentDialog), matching: matching);

/// Taps [target] and lets the tapped control finish showing the press, which
/// Fluent controls end on a timer.
Future<void> _tap(WidgetTester tester, Finder target) async {
  await tester.tap(target);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 100));
}

/// Selects a library's row, which shows its actions.
Future<void> _select(WidgetTester tester, LibraryRecordSummary record) async {
  await tester.ensureVisible(find.text(record.alias));
  await _tap(tester, find.text(record.alias));
}

/// Selects the Apple Music row and presses its Sync Now.
Future<void> _syncNow(WidgetTester tester, LibraryRecordSummary record) async {
  await _select(tester, record);
  await _tap(tester, _inRow(record, find.text(_strings.syncNow)));
}

/// Lets the sign-in and the sync it leads to start. A running sync's progress
/// ring never settles.
Future<void> _pumpWhileSyncing(WidgetTester tester) async {
  for (var i = 0; i < 5; i++) {
    await tester.pump();
  }
}

/// Checks that the sync has ended and its row offers Sync Now again.
void _expectIdle(LibraryRecordSummary record) {
  expect(find.byType(ProgressButton), findsNothing);
  expect(
    _inRow(record, find.widgetWithText(Button, _strings.syncNow)),
    findsOneWidget,
  );
}

void main() {
  testWidgets('only an Apple Music library has its own Sync Now', (
    tester,
  ) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_local, _signedIn]);

    await _select(tester, _local);
    expect(find.text(_strings.syncNow), findsNothing);

    await _select(tester, _signedIn);
    expect(
      _inRow(_signedIn, find.widgetWithText(Button, _strings.syncNow)),
      findsOneWidget,
    );
  });

  testWidgets(
    'the sync button shows progress until a sync that did everything ends, '
    'which shows nothing',
    (tester) async {
      final hub = _Hub();
      final host = _Host([_authorization]);
      await _pumpPage(tester, hub, records: const [_signedIn], host: host);

      await _syncNow(tester, _signedIn);

      // A library that says it is signed in syncs at once.
      expect(hub.events, ['sync $_recordId']);
      expect(host.calls, isEmpty);
      expect(find.text(_strings.syncNow), findsNothing);
      final progress = _inRow(_signedIn, find.byType(ProgressButton));
      expect(progress, findsOneWidget);
      expect(tester.widget<ProgressButton>(progress).title, _strings.syncing);
      expect(tester.widget<ProgressButton>(progress).progress, isNull);
      final running = find.descendant(
        of: progress,
        matching: find.byType(Button),
      );
      expect(tester.widget<Button>(running).onPressed, isNull);
      await _tap(tester, progress);
      expect(hub.events, ['sync $_recordId']);

      hub.end(_ended());
      await tester.pumpAndSettle();

      expect(find.byType(ContentDialog), findsNothing);
      _expectIdle(_signedIn);
      final idle = _inRow(
        _signedIn,
        find.widgetWithText(Button, _strings.syncNow),
      );
      expect(tester.widget<Button>(idle).onPressed, isNotNull);
    },
  );

  testWidgets('a library that is not signed in signs in, then syncs', (
    tester,
  ) async {
    final hub = _Hub();
    final host = _Host([_authorization]);
    await _pumpPage(tester, hub, records: const [_notSignedIn], host: host);

    await _syncNow(tester, _notSignedIn);
    await tester.pump();

    expect(host.calls, [false]);
    expect(hub.events, ['sign in $_recordId', 'sync $_recordId']);
    expect(find.byType(ContentDialog), findsNothing);

    hub.end(_ended());
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsNothing);
    _expectIdle(_notSignedIn);
  });

  testWidgets(
    'a sign-in the user closes leaves the library unsynced, with nothing more '
    'to say',
    (tester) async {
      final hub = _Hub();
      final host = _Host([_refused]);
      await _pumpPage(tester, hub, records: const [_notSignedIn], host: host);

      await _syncNow(tester, _notSignedIn);
      // The sync runs while the sign-in tells why it did not work, so its
      // progress ring never settles.
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }

      expect(_inRow(_notSignedIn, find.byType(ProgressButton)), findsOneWidget);
      expect(host.calls, [false, true]);
      expect(_inDialog(find.text(_strings.loginFailed)), findsOneWidget);
      expect(
        _inDialog(find.text(_strings.appleMusicAccessDenied)),
        findsOneWidget,
      );
      await tester.tap(find.widgetWithText(Button, _strings.close));
      await tester.pumpAndSettle();

      expect(find.byType(ContentDialog), findsNothing);
      expect(hub.events, isEmpty);
      _expectIdle(_notSignedIn);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets('a sync whose sign-in was rejected signs in and runs again', (
    tester,
  ) async {
    final hub = _Hub();
    final host = _Host([_authorization]);
    await _pumpPage(tester, hub, records: const [_signedIn], host: host);

    await _syncNow(tester, _signedIn);
    hub.end(_ended(failure: AppleMusicSyncFailure.signInRequired));
    await _pumpWhileSyncing(tester);

    expect(host.calls, [false]);
    expect(hub.events, [
      'sync $_recordId',
      'sign in $_recordId',
      'sync $_recordId',
    ]);
    expect(find.byType(ContentDialog), findsNothing);
    expect(_inRow(_signedIn, find.byType(ProgressButton)), findsOneWidget);

    hub.end(_ended());
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsNothing);
    _expectIdle(_signedIn);
  });

  testWidgets('a sync rejected again after signing in shows why, once', (
    tester,
  ) async {
    final hub = _Hub();
    final host = _Host([_authorization]);
    await _pumpPage(tester, hub, records: const [_signedIn], host: host);

    await _syncNow(tester, _signedIn);
    hub.end(_ended(failure: AppleMusicSyncFailure.signInRequired));
    await _pumpWhileSyncing(tester);
    hub.end(_ended(failure: AppleMusicSyncFailure.signInRequired));
    await tester.pumpAndSettle();

    expect(hub.events, [
      'sync $_recordId',
      'sign in $_recordId',
      'sync $_recordId',
    ]);
    expect(find.byType(ContentDialog), findsOneWidget);
    expect(_inDialog(find.text(_strings.syncNow)), findsOneWidget);
    expect(
      _inDialog(find.text(_strings.appleMusicSyncSignInRequired)),
      findsOneWidget,
    );
    _expectIdle(_signedIn);
  });

  testWidgets('without a sign-in on this device a rejected sync shows why', (
    tester,
  ) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_notSignedIn]);

    await _syncNow(tester, _notSignedIn);
    expect(hub.events, ['sync $_recordId']);
    hub.end(_ended(failure: AppleMusicSyncFailure.signInRequired));
    await tester.pumpAndSettle();

    expect(hub.events, ['sync $_recordId']);
    expect(
      _inDialog(find.text(_strings.appleMusicSyncSignInRequired)),
      findsOneWidget,
    );
  });

  testWidgets('a sync that fails shows why in a dialog', (tester) async {
    final hub = _Hub();
    await _pumpPage(
      tester,
      hub,
      records: const [_signedIn],
      host: _Host([_authorization]),
    );

    await _syncNow(tester, _signedIn);
    // A failed sync counts what it did before it stopped, which is not told.
    hub.end(
      _ended(
        failure: AppleMusicSyncFailure.unavailable,
        summary: _summary(localOnlyRenames: 2),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsOneWidget);
    expect(_inDialog(find.text(_strings.syncNow)), findsOneWidget);
    expect(
      _inDialog(find.text(_strings.appleMusicUnreachable)),
      findsOneWidget,
    );
    expect(find.text(_strings.appleMusicSyncFinished), findsNothing);
    expect(hub.events, ['sync $_recordId']);
    _expectIdle(_signedIn);
  });

  testWidgets('a sync request that is refused shows the request error', (
    tester,
  ) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_signedIn]);

    await _syncNow(tester, _signedIn);
    hub.fail(TimeoutException('the hub did not answer'));
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsOneWidget);
    expect(
      _inDialog(find.textContaining('the hub did not answer')),
      findsOneWidget,
    );
    _expectIdle(_signedIn);
  });

  testWidgets('a sync that ended tells what stays in Rune only', (
    tester,
  ) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_signedIn]);

    await _syncNow(tester, _signedIn);
    hub.end(
      _ended(
        summary: _summary(
          localOnlyRemovals: 2,
          localOnlyRenames: 1,
          failedItems: 4,
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsOneWidget);
    expect(
      _inDialog(find.text(_strings.appleMusicSyncFinished)),
      findsOneWidget,
    );
    expect(
      _inDialog(
        find.text(
          '${_strings.appleMusicSyncLocalOnlyIntro}\n'
          '\n'
          '2 songs you removed from playlists in Rune are still on Apple '
          'Music.\n'
          '1 playlist you renamed in Rune keeps its old name on Apple Music.\n'
          '4 items could not be synced and will be tried again at the next '
          'sync.',
        ),
      ),
      findsOneWidget,
    );
    _expectIdle(_signedIn);

    await tester.tap(find.widgetWithText(Button, _strings.close));
    await tester.pumpAndSettle();
    expect(find.byType(ContentDialog), findsNothing);
  });

  testWidgets('the button shows Syncing while the library signs in, and the '
      'hub is asked once the sign-in ends', (tester) async {
    final hub = _Hub();
    final host = _PendingHost();
    await _pumpPage(tester, hub, records: const [_notSignedIn], host: host);

    await _syncNow(tester, _notSignedIn);
    await _pumpWhileSyncing(tester);

    expect(host.calls, [false]);
    expect(hub.events, isEmpty);
    final progress = _inRow(_notSignedIn, find.byType(ProgressButton));
    expect(progress, findsOneWidget);
    final running = find.descendant(
      of: progress,
      matching: find.byType(Button),
    );
    expect(tester.widget<Button>(running).onPressed, isNull);

    host.answer.complete(_authorization);
    await _pumpWhileSyncing(tester);
    expect(hub.events, ['sign in $_recordId', 'sync $_recordId']);
    expect(_inRow(_notSignedIn, find.byType(ProgressButton)), findsOneWidget);

    hub.end(_ended());
    await tester.pumpAndSettle();
    _expectIdle(_notSignedIn);
  });

  testWidgets('a sign-in that fails for a reason that may pass is told, and '
      'the hub is not asked to sync', (tester) async {
    final hub = _Hub();
    await _pumpPage(
      tester,
      hub,
      records: const [_notSignedIn],
      host: _Host([_noToken]),
    );

    await _syncNow(tester, _notSignedIn);
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsOneWidget);
    expect(_inDialog(find.text(_strings.syncNow)), findsOneWidget);
    expect(hub.events.where((event) => event.startsWith('sync ')), isEmpty);
    // The sync ended with the sign-in: only what it tells is left.
    _expectIdle(_notSignedIn);
  });

  testWidgets('the Apple Music row shows whether mixes sync, and saves a '
      'change', (tester) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_local, _signedIn]);

    await _select(tester, _local);
    expect(find.text(_strings.appleMusicSyncMixes), findsNothing);

    await _select(tester, _signedIn);
    final toggle = _inRow(_signedIn, find.byType(ToggleSwitch));
    expect(toggle, findsOneWidget);
    expect(
      _inRow(_signedIn, find.text(_strings.appleMusicSyncMixes)),
      findsOneWidget,
    );
    // Off until the user turns it on.
    expect(tester.widget<ToggleSwitch>(toggle).checked, isFalse);

    await _tap(tester, toggle);
    expect(hub.events, ['sync mixes $_recordId true']);
    // Shown as asked, and not to be changed again, while it is saved.
    expect(tester.widget<ToggleSwitch>(toggle).checked, isTrue);
    expect(tester.widget<ToggleSwitch>(toggle).onChanged, isNull);

    hub.saved();
    await tester.pumpAndSettle();
    expect(tester.widget<ToggleSwitch>(toggle).checked, isTrue);
    expect(tester.widget<ToggleSwitch>(toggle).onChanged, isNotNull);
  });

  testWidgets('a library whose record says mixes sync shows it, and a save '
      'that fails is told and goes back', (tester) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_mixesSynced]);

    await _select(tester, _mixesSynced);
    final toggle = _inRow(_mixesSynced, find.byType(ToggleSwitch));
    expect(tester.widget<ToggleSwitch>(toggle).checked, isTrue);

    await _tap(tester, toggle);
    expect(hub.events, ['sync mixes $_recordId false']);
    hub.saved(TimeoutException('the hub did not answer'));
    await tester.pumpAndSettle();

    expect(find.byType(ContentDialog), findsOneWidget);
    expect(_inDialog(find.text(_strings.appleMusicSyncMixes)), findsOneWidget);
    expect(tester.widget<ToggleSwitch>(toggle).checked, isTrue);
  });

  testWidgets('whether mixes sync cannot be changed while the library syncs', (
    tester,
  ) async {
    final hub = _Hub();
    await _pumpPage(tester, hub, records: const [_signedIn]);

    await _syncNow(tester, _signedIn);
    final toggle = _inRow(_signedIn, find.byType(ToggleSwitch));
    expect(tester.widget<ToggleSwitch>(toggle).onChanged, isNull);

    hub.end(_ended());
    await tester.pumpAndSettle();
    expect(tester.widget<ToggleSwitch>(toggle).onChanged, isNotNull);
  });
}
