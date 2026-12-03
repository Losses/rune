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
      expect(find.text('The request is invalid.'), findsOneWidget);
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
}

Future<void> _pumpDialog(WidgetTester tester, Widget harness) async {
  final registry = harness is _Harness ? harness.registry : _Libraries(const []);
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
  }) : registry = registry ?? _Libraries(),
       close = close ?? _noop;

  final PeerLibrary library;
  final PeerLibraryAdder addLibrary;
  final LibraryRegistryProvider registry;
  final void Function() close;
  final PeerInitialSyncTracker? trackPeerInitialSync;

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
  );
}

class _Libraries extends ChangeNotifier implements LibraryRegistryProvider {
  _Libraries([this._records = const []]);

  final List<LibraryRecordSummary> _records;

  @override
  List<LibraryRecordSummary> get records => _records;

  @override
  Future<void> refresh() async {}

  @override
  Future<OpenLibraryResponse> open(String recordId) async => OpenLibraryResponse(
    callId: Uint64.fromBigInt(BigInt.one),
    recordId: recordId,
    generation: Uint64.fromBigInt(BigInt.one),
  );

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
