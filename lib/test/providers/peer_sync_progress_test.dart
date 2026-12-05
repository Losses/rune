import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/l10n/app_localizations_en.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/providers/library_open_state.dart';
import 'package:rune/screens/settings_library/widgets/peer_sync_button.dart';
import 'package:rune/screens/settings_library/widgets/progress_button.dart';
import 'package:rune/screens/welcome/scanning.dart';

final _s = AppLocalizationsEn();

class _FakeLibraryPath extends ChangeNotifier
    implements LibraryOpenStateProvider {
  @override
  LibraryRecordSummary? get openRecord => const LibraryRecordSummary(
    shareSync: false,
    recordId: 'test-record',
    alias: 'Test',
    kind: LibraryRecordKindSummaryLocal(
      libraryId: 'test-library',
      path: '/test/library',
    ),
  );
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('measured peer sync progress is exposed and cleared when the pass ends', () async {
    final statuses = StreamController<PeerMetadataSyncStatusUpdated>.broadcast(
      sync: true,
    );
    final progresses =
        StreamController<PeerMetadataSyncProgressUpdated>.broadcast(sync: true);
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      peerMetadataStatuses: statuses.stream,
      peerMetadataProgresses: progresses.stream,
    );
    addTearDown(statuses.close);
    addTearDown(progresses.close);
    addTearDown(manager.dispose);

    expect(manager.getPeerSyncProgress('lib'), isNull);
    expect(manager.isPeerSyncing('lib'), isFalse);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(120)),
        total: Uint64(BigInt.from(500)),
      ),
    );
    expect(manager.getPeerSyncProgress('lib')?.applied, 120);
    expect(manager.getPeerSyncProgress('lib')?.total, 500);
    expect(manager.isPeerSyncing('lib'), isTrue);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(300)),
        total: Uint64(BigInt.from(500)),
      ),
    );
    expect(manager.getPeerSyncProgress('lib')?.applied, 300);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        retrying: false,
      ),
    );
    expect(manager.getPeerSyncProgress('lib'), isNull);
    expect(manager.isPeerSyncing('lib'), isFalse);
  });

  test('measured peer sync progress counts as active initialization work', () async {
    final statuses = StreamController<PeerMetadataSyncStatusUpdated>.broadcast(
      sync: true,
    );
    final progresses =
        StreamController<PeerMetadataSyncProgressUpdated>.broadcast(sync: true);
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      peerMetadataStatuses: statuses.stream,
      peerMetadataProgresses: progresses.stream,
    );
    addTearDown(statuses.close);
    addTearDown(progresses.close);
    addTearDown(manager.dispose);

    expect(manager.hasActiveInitializationWork, isFalse);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(120)),
        total: Uint64(BigInt.from(500)),
      ),
    );
    expect(manager.hasActiveInitializationWork, isTrue);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'lib',
        ownerFingerprint: 'owner',
        retrying: false,
      ),
    );
    expect(manager.hasActiveInitializationWork, isFalse);
  });

  testWidgets('the scanning page shows the measured peer sync count', (
    tester,
  ) async {
    final progresses =
        StreamController<PeerMetadataSyncProgressUpdated>.broadcast(sync: true);
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      navigate: (_) {},
      peerMetadataProgresses: progresses.stream,
    );
    addTearDown(progresses.close);
    addTearDown(manager.dispose);
    manager.trackPeerInitialSync(
      'test-record',
      libraryId: 'peer-lib',
      ownerFingerprint: 'owner',
    );

    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<LibraryOpenStateProvider>(
            create: (_) => _FakeLibraryPath(),
          ),
          ChangeNotifierProvider<LibraryManagerProvider>.value(value: manager),
        ],
        child: FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: const ScanningPage(),
        ),
      ),
    );
    await tester.pump();
    expect(find.text(_s.syncing), findsOneWidget);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'peer-lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(120)),
        total: Uint64(BigInt.from(500)),
      ),
    );
    await tester.pump();
    expect(find.text(_s.peerMetadataSyncProgress(120, 500)), findsOneWidget);
    expect(tester.widget<ProgressRing>(find.byType(ProgressRing)).value, 24);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'peer-lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(120)),
      ),
    );
    await tester.pump();
    expect(find.text(_s.peerMetadataSyncApplied(120)), findsOneWidget);
    expect(tester.widget<ProgressRing>(find.byType(ProgressRing)).value, isNull);

    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(milliseconds: 100));
  });

  testWidgets('the peer sync button shows the measured fraction', (tester) async {
    final progresses =
        StreamController<PeerMetadataSyncProgressUpdated>.broadcast(sync: true);
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      peerMetadataProgresses: progresses.stream,
    );
    addTearDown(progresses.close);
    addTearDown(manager.dispose);

    await tester.pumpWidget(
      ChangeNotifierProvider<LibraryManagerProvider>.value(
        value: manager,
        child: FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: const ScaffoldPage(
            content: PeerSyncButton(libraryId: 'peer-lib'),
          ),
        ),
      ),
    );
    await tester.pump();
    expect(find.byType(ProgressButton), findsNothing);

    progresses.add(
      PeerMetadataSyncProgressUpdated(
        libraryId: 'peer-lib',
        ownerFingerprint: 'owner',
        applied: Uint64(BigInt.from(120)),
        total: Uint64(BigInt.from(500)),
      ),
    );
    await tester.pump();
    final button = find.byType(ProgressButton);
    expect(button, findsOneWidget);
    expect(tester.widget<ProgressButton>(button).progress, 0.24);

    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(milliseconds: 100));
  });
}