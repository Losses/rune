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
  failedItemDetails: [],
  failedItemDetailsOmitted: 0,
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
  late StreamController<AppleMusicSyncProgressUpdated> progresses;

  setUp(() {
    progresses = StreamController<AppleMusicSyncProgressUpdated>.broadcast(
      sync: true,
    );
    requested = [];
    pending = {};
    notifications = 0;
    saved = [];
    saving = [];
    manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
      appleMusicSyncProgresses: progresses.stream,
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
  tearDown(() {
    manager.dispose();
    progresses.close();
  });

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

  group('the progress of an Apple Music sync', () {
    AppleMusicSyncProgressUpdated progress(String libraryId, double value) =>
        AppleMusicSyncProgressUpdated(libraryId: libraryId, progress: value);

    test('is kept only while a sync started here runs', () async {
      // No sync runs: a signal is of one that ended.
      progresses.add(progress('a', 0.2));
      expect(manager.appleMusicSyncProgress('a'), isNull);
      expect(notifications, 0);

      final sync = manager.syncAppleMusicLibrary('a');
      expect(manager.appleMusicSyncProgress('a'), isNull);
      progresses.add(progress('a', 0.4));
      expect(manager.appleMusicSyncProgress('a'), 0.4);
      // Another library's is not this one's.
      expect(manager.appleMusicSyncProgress('b'), isNull);
      progresses.add(progress('b', 0.9));
      expect(manager.appleMusicSyncProgress('b'), isNull);

      pending['a']!.complete(_response());
      await sync;
      expect(manager.appleMusicSyncProgress('a'), isNull);
    });

    test(
      'is ignored while the flow waits with no sync request in flight',
      () async {
        final step = Completer<void>();
        final flow = manager.runAppleMusicSync('a', () async {
          final first = manager.syncAppleMusicLibrary('a');
          pending['a']!.complete(
            _response(AppleMusicSyncFailure.signInRequired),
          );
          await first;
          // The flow waits for a sign-in: a late signal is of the sync that ended.
          expect(manager.isAppleMusicSyncing('a'), isTrue);
          progresses.add(progress('a', 0.8));
          expect(manager.appleMusicSyncProgress('a'), isNull);
          await step.future;
        });
        await Future<void>.delayed(Duration.zero);
        step.complete();
        await flow;
      },
    );

    test('is told to the listeners only when it changes', () {
      manager.syncAppleMusicLibrary('a');
      final before = notifications;

      progresses.add(progress('a', 0.4));
      expect(notifications, before + 1);
      progresses.add(progress('a', 0.4));
      expect(notifications, before + 1);
      progresses.add(progress('a', 0.5));
      expect(notifications, before + 2);
    });

    test('is cleared when the flow ends, and again at each retry', () async {
      final step = Completer<void>();
      final flow = manager.runAppleMusicSync('a', () async {
        final first = manager.syncAppleMusicLibrary('a');
        progresses.add(progress('a', 0.6));
        expect(manager.appleMusicSyncProgress('a'), 0.6);
        pending['a']!.complete(_response(AppleMusicSyncFailure.signInRequired));
        await first;
        // What the sync that ended told is gone, though the flow goes on.
        expect(manager.isAppleMusicSyncing('a'), isTrue);
        expect(manager.appleMusicSyncProgress('a'), isNull);
        // The retry after a sign-in starts from nothing.
        final retry = manager.syncAppleMusicLibrary('a');
        expect(manager.appleMusicSyncProgress('a'), isNull);
        progresses.add(progress('a', 0.1));
        expect(manager.appleMusicSyncProgress('a'), 0.1);
        pending['a']!.complete(_response());
        await retry;
        await step.future;
      });

      await Future<void>.delayed(Duration.zero);
      expect(manager.isAppleMusicSyncing('a'), isTrue);
      step.complete();
      await flow;

      expect(manager.isAppleMusicSyncing('a'), isFalse);
      expect(manager.appleMusicSyncProgress('a'), isNull);
      // A late signal of the sync that ended is not kept.
      progresses.add(progress('a', 0.9));
      expect(manager.appleMusicSyncProgress('a'), isNull);
    });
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
