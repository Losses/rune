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

const _syncing = 'Syncing';

/// A remote peer replica library.
const _replica = LibraryRecordSummary(
  recordId: 'replica-1',
  alias: 'Shared Music',
  shareSync: false,
  syncAccess: LibraryAccessSummary.read,
  kind: LibraryRecordKindSummaryReplica(
    libraryId: 'catalog',
    ownerFingerprint: 'owner',
  ),
);

class _Broadcast extends ChangeNotifier implements BroadcastProvider {
  @override
  List<ClientSummary> get users => const [];

  @override
  void fetchUsers() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Future<void> _pumpPage(
  WidgetTester tester, {
  required LibraryRecordSummary record,
  required LibraryManagerProvider manager,
}) async {
  final registry = LibraryRegistryProvider(
    loadRecords: () async => ListLibraryRecordsResponse(
      records: [record],
      invalidRecords: const [],
    ),
  );
  final broadcast = _Broadcast();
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
        ChangeNotifierProvider<LibraryRegistryProvider>.value(value: registry),
        ChangeNotifierProvider<BroadcastProvider>.value(value: broadcast),
        ChangeNotifierProvider<LibraryManagerProvider>.value(value: manager),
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

Future<void> _tap(WidgetTester tester, Finder target) async {
  await tester.tap(target);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 100));
}

void main() {
  testWidgets('a retrying replica shows an inline syncing button', (
    tester,
  ) async {
    final statuses = StreamController<PeerMetadataSyncStatusUpdated>.broadcast(
      sync: true,
    );
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
      peerMetadataStatuses: statuses.stream,
    );
    addTearDown(statuses.close);
    await _pumpPage(tester, record: _replica, manager: manager);

    await _tap(tester, find.text(_replica.alias));
    expect(_inRow(_replica, find.byType(ProgressButton)), findsNothing);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'catalog',
        ownerFingerprint: 'owner',
        retrying: true,
      ),
    );
    await tester.pump();
    await tester.pump();
    final button = _inRow(_replica, find.byType(ProgressButton));
    expect(button, findsOneWidget);
    expect(tester.widget<ProgressButton>(button).title, _syncing);
    expect(tester.widget<ProgressButton>(button).progress, isNull);
    final running = find.descendant(
      of: button,
      matching: find.byType(Button),
    );
    expect(tester.widget<Button>(running).onPressed, isNull);

    statuses.add(
      PeerMetadataSyncStatusUpdated(
        libraryId: 'catalog',
        ownerFingerprint: 'owner',
        retrying: false,
      ),
    );
    await tester.pump();
    await tester.pump();
    expect(_inRow(_replica, find.byType(ProgressButton)), findsNothing);
  });

  testWidgets('a replica with a tracked initial sync shows the syncing button', (
    tester,
  ) async {
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
      navigate: (_) {},
    );
    final syncFuture = manager.trackPeerInitialSync(
      _replica.recordId,
      libraryId: 'catalog',
      ownerFingerprint: 'owner',
    );
    await _pumpPage(tester, record: _replica, manager: manager);

    await _tap(tester, find.text(_replica.alias));
    final button = _inRow(_replica, find.byType(ProgressButton));
    expect(button, findsOneWidget);
    expect(tester.widget<ProgressButton>(button).title, _syncing);

    manager.cancelPeerInitialSync(_replica.recordId);
    expect(await syncFuture, TaskStatus.cancelled);
    await tester.pump();
    await tester.pump();
    expect(_inRow(_replica, find.byType(ProgressButton)), findsNothing);
  });

  testWidgets('an idle replica row shows no sync button', (tester) async {
    final manager = LibraryManagerProvider(
      sendScanRequest: (_) {},
      libraryTaskStates: const Stream.empty(),
      requestFailures: const Stream.empty(),
    );
    await _pumpPage(tester, record: _replica, manager: manager);

    await _tap(tester, find.text(_replica.alias));
    expect(_inRow(_replica, find.byType(ProgressButton)), findsNothing);
    expect(find.text(_syncing), findsNothing);
  });
}
