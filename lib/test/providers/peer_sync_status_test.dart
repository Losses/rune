import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/library_manager.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('peer metadata retry status is tracked per library id', () async {
    final statuses = StreamController<PeerMetadataSyncStatusUpdated>.broadcast(
      sync: true,
    );
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      peerMetadataStatuses: statuses.stream,
    );
    addTearDown(statuses.close);
    addTearDown(manager.dispose);

    expect(manager.isPeerRetrying('lib'), isFalse);
    expect(manager.isPeerSyncing('lib'), isFalse);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        retrying: true,
      ),
    );
    expect(manager.isPeerRetrying('lib'), isTrue);
    expect(manager.isPeerSyncing('lib'), isTrue);
    expect(manager.isPeerRetrying('other'), isFalse);
    expect(manager.isPeerSyncing('other'), isFalse);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        retrying: false,
      ),
    );
    expect(manager.isPeerRetrying('lib'), isFalse);
    expect(manager.isPeerSyncing('lib'), isFalse);
  });

  test(
    'the initial peer sync shows scanning and completes on content change',
    () async {
      final statuses =
          StreamController<PeerMetadataSyncStatusUpdated>.broadcast(sync: true);
      final contents = StreamController<LibraryContentChanged>.broadcast(
        sync: true,
      );
      final routes = <String>[];
      final manager = LibraryManagerProvider(
        sendScanRequest: (_) {},
        navigate: routes.add,
        libraryContentChanges: contents.stream,
        peerMetadataStatuses: statuses.stream,
      );
      addTearDown(statuses.close);
      addTearDown(contents.close);
      addTearDown(manager.dispose);

      final wait = manager.trackPeerInitialSync(
        'record-1',
        libraryId: 'lib',
        ownerFingerprint: 'owner',
      );
      expect(routes, ['/scanning']);
      expect(manager.isPeerSyncing('lib'), isTrue);
      expect(manager.hasActiveInitializationWork, isTrue);
      expect(manager.getPeerInitialSync('record-1')?.status, TaskStatus.working);
      expect(manager.getPeerInitialSync('other-record'), isNull);

      contents.add(const LibraryContentChanged(path: 'Shared Music'));
      expect(await wait, TaskStatus.finished);
      expect(routes, ['/scanning', '/library']);
      expect(manager.getPeerInitialSync('record-1'), isNull);
      expect(manager.isPeerSyncing('lib'), isFalse);
      expect(manager.hasActiveInitializationWork, isFalse);
    },
  );

  test(
    'a retrying initial peer sync stays syncing until the pass completes',
    () async {
      final statuses =
          StreamController<PeerMetadataSyncStatusUpdated>.broadcast(sync: true);
      final routes = <String>[];
      final manager = LibraryManagerProvider(
        sendScanRequest: (_) {},
        navigate: routes.add,
        peerMetadataStatuses: statuses.stream,
      );
      addTearDown(statuses.close);
      addTearDown(manager.dispose);

      final wait = manager.trackPeerInitialSync(
        'record-1',
        libraryId: 'lib',
        ownerFingerprint: 'owner',
      );
      statuses.add(
        PeerMetadataSyncStatusUpdated(
          libraryId: 'lib',
          ownerFingerprint: 'owner',
          retrying: true,
        ),
      );
      expect(manager.getPeerInitialSync('record-1')?.retrying, isTrue);
      expect(manager.isPeerSyncing('lib'), isTrue);
      expect(manager.isPeerRetrying('lib'), isTrue);
      // Still working: the scanning page keeps its escape, and no navigation
      // happens yet.
      expect(routes, ['/scanning']);

      statuses.add(
        PeerMetadataSyncStatusUpdated(
          libraryId: 'lib',
          ownerFingerprint: 'owner',
          retrying: false,
        ),
      );
      expect(await wait, TaskStatus.finished);
      expect(routes, ['/scanning', '/library']);
      expect(manager.getPeerInitialSync('record-1'), isNull);
      expect(manager.isPeerRetrying('lib'), isFalse);
      expect(manager.isPeerSyncing('lib'), isFalse);
    },
  );

  test('cancelling the initial peer sync settles it without navigating', () async {
    final statuses = StreamController<PeerMetadataSyncStatusUpdated>.broadcast(
      sync: true,
    );
    final routes = <String>[];
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      navigate: routes.add,
      peerMetadataStatuses: statuses.stream,
    );
    addTearDown(statuses.close);
    addTearDown(manager.dispose);

    final wait = manager.trackPeerInitialSync(
      'record-1',
      libraryId: 'lib',
      ownerFingerprint: 'owner',
    );
    manager.cancelPeerInitialSync('record-1');
    expect(await wait, TaskStatus.cancelled);
    expect(routes, ['/scanning']);
    expect(manager.getPeerInitialSync('record-1'), isNull);
    expect(manager.isPeerSyncing('lib'), isFalse);
    // A late recovery does not navigate anywhere.
    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        retrying: false,
      ),
    );
    expect(routes, ['/scanning']);
  });

  test('clearAll settles a tracked initial peer sync as cancelled', () async {
    final manager = LibraryManagerProvider(sendScanRequest: (_) {}, navigate: (_) {});
    addTearDown(manager.dispose);

    final wait = manager.trackPeerInitialSync(
      'record-1',
      libraryId: 'lib',
      ownerFingerprint: 'owner',
    );
    manager.clearAll('record-1');
    expect(await wait, TaskStatus.cancelled);
    expect(manager.getPeerInitialSync('record-1'), isNull);
  });
}
