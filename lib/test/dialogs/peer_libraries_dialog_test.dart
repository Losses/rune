import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/library_registry.dart';
import '../../providers/responsive_providers.dart';
import '../../screens/settings_server/widgets/peer_libraries_dialog.dart';
import '../../utils/api/request_failure.dart';

void main() {
  testWidgets(
    'selected peer library exposes Add and reports errors in a dialog',
    (tester) async {
      await _pumpDialog(
        tester,
        _Harness(
          library: const PeerLibrary(
            libraryId: 'shared-library',
            alias: 'Shared Music',
            added: false,
            connection: DeviceConnectionLevel.view,
            sync: DeviceSyncLevel.pull,
            kind: PeerLibraryKind.native,
          ),
          addLibrary: (_, _) async => throw const RequestFailure(
            'AddRemoteLibraryRequest',
            RequestErrorKind.invalidInput,
            'Invalid library id',
          ),
        ),
      );

      await tester.tap(find.text('Shared Music'));
      await tester.pumpAndSettle();
      expect(find.text('Add'), findsOneWidget);

      await tester.tap(find.text('Add'));
      await tester.pumpAndSettle();
      expect(find.byType(ContentDialog), findsNWidgets(2));
      expect(
        find.text('The request is invalid.: Invalid library id'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'a peer library without sync access is not shared and cannot be added',
    (tester) async {
      var addCalls = 0;
      await _pumpDialog(
        tester,
        _Harness(
          library: const PeerLibrary(
            libraryId: 'unshared-library',
            alias: 'Unshared Music',
            added: false,
            connection: DeviceConnectionLevel.view,
            sync: DeviceSyncLevel.none,
            kind: PeerLibraryKind.native,
          ),
          addLibrary: (_, _) async {
            addCalls++;
            throw const RequestFailure(
              'AddRemoteLibraryRequest',
              RequestErrorKind.permissionDenied,
              'Not shared',
            );
          },
        ),
      );

      await tester.tap(find.text('Unshared Music'));
      await tester.pumpAndSettle();
      expect(find.text('Not Shared'), findsOneWidget);

      final addButton = find.widgetWithText(Button, 'Add');
      expect(tester.widget<Button>(addButton).onPressed, isNull);
      await tester.tap(addButton, warnIfMissed: false);
      await tester.pumpAndSettle();
      expect(addCalls, 0);
    },
  );

  testWidgets(
    'adding a peer library opens its record and tracks the initial sync',
    (tester) async {
      var closed = false;
      final calls = <String>[];
      const record = LibraryRecordSummary(
        recordId: 'replica-record',
        alias: 'Shared Music',
        shareSync: false,
        syncAccess: LibraryAccessSummary.read,
        kind: LibraryRecordKindSummaryReplica(
          libraryId: 'shared-library',
          ownerFingerprint: 'peer-fingerprint',
        ),
      );
      await _pumpDialog(
        tester,
        _Harness(
          library: const PeerLibrary(
            libraryId: 'shared-library',
            alias: 'Shared Music',
            added: false,
            connection: DeviceConnectionLevel.view,
            sync: DeviceSyncLevel.pull,
            kind: PeerLibraryKind.native,
          ),
          registry: _Libraries(const [record]),
          addLibrary: (_, _) async =>
              const AddRemoteLibraryResponse(recordId: 'replica-record'),
          close: () => closed = true,
          trackPeerInitialSync: (recordId, libraryId, owner) async =>
              calls.add('track:$recordId:$libraryId:$owner'),
        ),
      );

      await tester.tap(find.text('Shared Music'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Add'));
      await tester.pumpAndSettle();

      expect(closed, isTrue);
      expect(calls, ['track:replica-record:shared-library:peer-fingerprint']);
    },
  );

  testWidgets(
    'a remote service peer library can be added without sync access and '
    'opens without an initial sync',
    (tester) async {
      var addCalls = 0;
      var closed = false;
      final calls = <String>[];
      const record = LibraryRecordSummary(
        recordId: 'service-rec-1',
        alias: 'Streaming Library',
        shareSync: false,
        syncAccess: LibraryAccessSummary.read,
        kind: LibraryRecordKindSummaryRunePeerService(
          libraryId: 'remote-service-library',
          ownerFingerprint: 'peer-fingerprint',
        ),
      );
      const staleReplica = LibraryRecordSummary(
        recordId: 'unrelated-replica',
        alias: 'Unrelated Replica',
        shareSync: false,
        syncAccess: LibraryAccessSummary.read,
        kind: LibraryRecordKindSummaryReplica(
          libraryId: 'remote-service-library',
          ownerFingerprint: 'peer-fingerprint',
        ),
      );
      await _pumpDialog(
        tester,
        _Harness(
          library: const PeerLibrary(
            libraryId: 'remote-service-library',
            alias: 'Streaming Library',
            added: false,
            connection: DeviceConnectionLevel.none,
            sync: DeviceSyncLevel.none,
            kind: PeerLibraryKind.remoteService,
          ),
          registry: _Libraries(const [staleReplica, record]),
          addLibrary: (_, _) async {
            addCalls++;
            return const AddRemoteLibraryResponse(recordId: 'service-rec-1');
          },
          close: () => closed = true,
          trackPeerInitialSync: (recordId, libraryId, owner) async =>
              calls.add('track:$recordId:$libraryId:$owner'),
          showLibrary: () => calls.add('library'),
        ),
      );

      await tester.tap(find.text('Streaming Library'));
      await tester.pumpAndSettle();

      final addButton = find.widgetWithText(Button, 'Add');
      expect(tester.widget<Button>(addButton).onPressed, isNotNull);
      await tester.tap(addButton);
      await tester.pumpAndSettle();
      expect(addCalls, 1);
      expect(closed, isTrue);
      expect(calls, ['library']);
    },
  );

  testWidgets(
    'an added peer library opens the record of its own kind when a replica '
    'shares its library id',
    (tester) async {
      final calls = <String>[];
      final registry = _Libraries(const [
        LibraryRecordSummary(
          recordId: 'service-record',
          alias: 'Streaming Library',
          shareSync: false,
          syncAccess: LibraryAccessSummary.read,
          kind: LibraryRecordKindSummaryRunePeerService(
            libraryId: 'shared-id',
            ownerFingerprint: 'peer-fingerprint',
          ),
        ),
        // Listed last, so it would win a lookup by library id alone.
        LibraryRecordSummary(
          recordId: 'replica-record',
          alias: 'Replica',
          shareSync: false,
          syncAccess: LibraryAccessSummary.read,
          kind: LibraryRecordKindSummaryReplica(
            libraryId: 'shared-id',
            ownerFingerprint: 'peer-fingerprint',
          ),
        ),
      ]);
      await _pumpDialog(
        tester,
        _Harness(
          library: const PeerLibrary(
            libraryId: 'shared-id',
            alias: 'Streaming Library',
            added: true,
            connection: DeviceConnectionLevel.none,
            sync: DeviceSyncLevel.none,
            kind: PeerLibraryKind.remoteService,
          ),
          registry: registry,
          addLibrary: (_, _) async =>
              throw StateError('an added library is opened, not added'),
          showLibrary: () => calls.add('library'),
        ),
      );

      await tester.tap(find.text('Streaming Library'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();

      expect(registry.opened, ['service-record']);
      expect(calls, ['library']);
    },
  );
}

Future<void> _pumpDialog(WidgetTester tester, Widget harness) async {
  final registry = harness is _Harness
      ? harness.registry
      : _Libraries(const []);
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<LibraryRegistryProvider>.value(value: registry),
        ChangeNotifierProvider(
          create: (_) => ScreenSizeProvider.withWriter(null, (_) async {}),
        ),
      ],
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: harness,
      ),
    ),
  );
  await tester.pumpAndSettle();
}

class _Harness extends StatelessWidget {
  _Harness({
    required this.library,
    required this.addLibrary,
    LibraryRegistryProvider? registry,
    void Function()? close,
    this.trackPeerInitialSync,
    void Function()? showLibrary,
  }) : showLibrary = showLibrary ?? _noop,
       registry = registry ?? _Libraries(),
       close = close ?? _noop;

  final PeerLibrary library;
  final PeerLibraryAdder addLibrary;
  final LibraryRegistryProvider registry;
  final void Function() close;
  final PeerInitialSyncTracker? trackPeerInitialSync;
  final void Function() showLibrary;

  static void _noop() {}

  @override
  Widget build(BuildContext context) => PeerLibrariesDialog(
    client: const ClientSummary(
      alias: 'Bedroom',
      fingerprint: 'peer-fingerprint',
      deviceModel: 'Desktop',
      status: ClientStatus.approved,
    ),
    close: close,
    loadLibraries: (_) async =>
        ListPeerLibrariesResponse(libraries: [library], canControl: false),
    addLibrary: addLibrary,
    trackPeerInitialSync: trackPeerInitialSync,
    showLibrary: showLibrary,
  );
}

class _Libraries extends ChangeNotifier implements LibraryRegistryProvider {
  _Libraries([this._records = const []]);

  final List<LibraryRecordSummary> _records;
  final opened = <String>[];

  @override
  List<LibraryRecordSummary> get records => _records;

  @override
  Future<void> refresh() async {}

  @override
  Future<OpenLibraryResponse> open(String recordId) async {
    opened.add(recordId);
    return OpenLibraryResponse(
      callId: Uint64.fromBigInt(BigInt.one),
      recordId: recordId,
      generation: Uint64.fromBigInt(BigInt.one),
    );
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
