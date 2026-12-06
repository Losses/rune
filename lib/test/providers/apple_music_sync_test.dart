import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/library_manager.dart';

const _summary = AppleMusicSyncSummary(
  likesPushed: 0,
  unlikesPushed: 0,
  likesPulled: 0,
  unlikesPulled: 0,
  playlistsCreated: 0,
  playlistsPulled: 0,
  playlistsRemoved: 0,
  playlistsUpdated: 0,
  tracksPushed: 0,
  tracksPulled: 0,
  tracksRemoved: 0,
  holdingTracksPushed: 0,
  unsyncedTracks: 0,
  failedItems: 0,
  localOnlyRemovals: 0,
  localOnlyReorders: 0,
  localOnlyRenames: 0,
  localOnlyRegroups: 0,
  localOnlyDeletedPlaylists: 0,
  localOnlyKeptPlaylists: 0,
  readOnlyPlaylistEdits: 0,
  localOnlyLikes: 0,
  accountChanged: false,
  unconfirmedTracks: 0,
  waitingPlaylists: [],
  mismatchedPlaylists: [],
  waitingFolders: [],
  waitingMixesPlaylist: false,
);

SyncAppleMusicLibraryResponse _response([AppleMusicSyncFailure? failure]) =>
    SyncAppleMusicLibraryResponse(failure: failure, summary: _summary);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late List<String> requested;
  late Map<String, Completer<SyncAppleMusicLibraryResponse>> pending;
  late LibraryManagerProvider manager;
  late int notifications;
  late List<(String, bool)> saved;
  late List<Completer<void>> saving;

  setUp(() {
    requested = [];
    pending = {};
    notifications = 0;
    saved = [];
    saving = [];
    manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
      syncAppleMusicLibrary: (libraryId) {
        requested.add(libraryId);
        return (pending[libraryId] = Completer<SyncAppleMusicLibraryResponse>())
            .future;
      },
      setAppleMusicSyncMixes: (libraryId, enabled) {
        saved.add((libraryId, enabled));
        final done = Completer<void>();
        saving.add(done);
        return done.future;
      },
    )..addListener(() => notifications++);
  });
  tearDown(() => manager.dispose());

  test('an Apple Music sync is tracked from its start to its end', () async {
    expect(manager.isAppleMusicSyncing('a'), isFalse);

    final sync = manager.syncAppleMusicLibrary('a');
    expect(manager.isAppleMusicSyncing('a'), isTrue);
    expect(manager.isAppleMusicSyncing('b'), isFalse);
    // A share sync of the same id is another thing.
    expect(manager.isShareSyncing('a'), isFalse);
    expect(notifications, 1);

    final response = _response(AppleMusicSyncFailure.refused);
    pending['a']!.complete(response);
    expect(await sync, same(response));
    expect(manager.isAppleMusicSyncing('a'), isFalse);
    expect(notifications, 2);
  });

  test('a second call for a syncing library joins the running sync', () async {
    final first = manager.syncAppleMusicLibrary('a');
    final second = manager.syncAppleMusicLibrary('a');
    final other = manager.syncAppleMusicLibrary('b');

    expect(second, same(first));
    expect(other, isNot(same(first)));
    expect(requested, ['a', 'b']);

    pending['a']!.complete(_response());
    expect((await first).failure, isNull);
    expect(manager.isAppleMusicSyncing('a'), isFalse);
    expect(manager.isAppleMusicSyncing('b'), isTrue);

    final again = manager.syncAppleMusicLibrary('a');
    expect(again, isNot(same(first)));
    expect(requested, ['a', 'b', 'a']);
    pending['a']!.complete(_response());
    pending['b']!.complete(_response());
    await Future.wait([again, other]);
  });

  test(
    'a refused sync request ends the tracking and reports the error',
    () async {
      final sync = manager.syncAppleMusicLibrary('a');
      final error = TimeoutException('no answer');

      pending['a']!.completeError(error);

      await expectLater(sync, throwsA(same(error)));
      expect(manager.isAppleMusicSyncing('a'), isFalse);
      expect(notifications, 2);
    },
  );

  test('a sync that ends after the provider is gone is ignored', () async {
    final unlistened = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
      syncAppleMusicLibrary: (libraryId) =>
          (pending[libraryId] = Completer<SyncAppleMusicLibraryResponse>())
              .future,
    );
    final sync = unlistened.syncAppleMusicLibrary('a');
    unlistened.dispose();

    pending['a']!.complete(_response());

    expect((await sync).failure, isNull);
  });

  test('a sync flow counts as syncing from its start to its end', () async {
    final step = Completer<void>();
    var runs = 0;
    Future<void> flow() async {
      runs++;
      await step.future;
    }

    final first = manager.runAppleMusicSync('a', flow);
    expect(manager.isAppleMusicSyncing('a'), isTrue);
    expect(manager.isAppleMusicSyncing('b'), isFalse);
    // A click while it runs joins it.
    expect(manager.runAppleMusicSync('a', flow), same(first));
    expect(runs, 1);

    step.complete();
    await first;
    expect(manager.isAppleMusicSyncing('a'), isFalse);

    // A flow that throws ends too.
    final failing = manager.runAppleMusicSync('a', () async {
      throw StateError('no');
    });
    await expectLater(failing, throwsStateError);
    expect(manager.isAppleMusicSyncing('a'), isFalse);
  });

  test('whether mixes sync shows what is saved, and goes back when a save '
      'fails', () async {
    expect(manager.appleMusicSyncMixes('a', null), isFalse);
    expect(manager.appleMusicSyncMixes('a', true), isTrue);

    final save = manager.setAppleMusicSyncMixes('a', true, recorded: false);
    expect(manager.isSavingAppleMusicSyncMixes('a'), isTrue);
    expect(manager.appleMusicSyncMixes('a', false), isTrue);
    // A second change while one is saved is not made.
    await manager.setAppleMusicSyncMixes('a', false);
    expect(saved, [('a', true)]);

    saving.removeAt(0).complete();
    await save;
    expect(manager.isSavingAppleMusicSyncMixes('a'), isFalse);
    // Saved here, it is shown before the record catches up.
    expect(manager.appleMusicSyncMixes('a', false), isTrue);

    final failed = manager.setAppleMusicSyncMixes('a', false, recorded: false);
    saving.removeAt(0).completeError(TimeoutException('no answer'));
    await expectLater(failed, throwsA(isA<TimeoutException>()));
    expect(manager.isSavingAppleMusicSyncMixes('a'), isFalse);
    expect(manager.appleMusicSyncMixes('a', false), isTrue);
  });

  test('a choice saved here yields once the record changes', () async {
    final save = manager.setAppleMusicSyncMixes('a', true, recorded: false);
    saving.removeAt(0).complete();
    await save;
    // The hub has not told the record yet.
    expect(manager.appleMusicSyncMixes('a', false), isTrue);
    // It tells it.
    expect(manager.appleMusicSyncMixes('a', true), isTrue);
    // Records taken over tell another choice, which stands.
    expect(manager.appleMusicSyncMixes('a', false), isFalse);
    expect(manager.appleMusicSyncMixes('a', null), isFalse);
  });
}
