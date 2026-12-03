import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart' show MethodChannel;
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/library_open_state.dart';
import 'package:rune/providers/library_registry.dart';
import 'package:rune/utils/api/request_failure.dart';
import 'package:rune/utils/storage_key_manager.dart';

LibraryRecordSummary _record() => const LibraryRecordSummary(
  shareSync: false,
  recordId: 'record-1',
  alias: 'Music',
  kind: LibraryRecordKindSummaryLocal(libraryId: 'library-1', path: '/music'),
);

ListLibraryRecordsResponse _listed({OpenRecord? open}) =>
    ListLibraryRecordsResponse(
      records: [_record()],
      invalidRecords: const [],
      open: open,
      lastOpenRecord: open?.recordId,
    );

OpenLibraryResponse _opened(String recordId, int callId) => OpenLibraryResponse(
  callId: Uint64.fromBigInt(BigInt.from(callId)),
  recordId: recordId,
  generation: Uint64.fromBigInt(BigInt.from(9)),
);

void main() {
  test('startup restores the last library from pre-registry history', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final profile = await Directory.systemTemp.createTemp('rune-legacy');
    addTearDown(() => profile.delete(recursive: true));
    const channel = MethodChannel('plugins.flutter.io/path_provider');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (_) async => profile.path);
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

    final older = p.join(profile.path, 'Older Library');
    final empty = p.join(profile.path, 'Uninitialized Folder');
    final latest = p.join(profile.path, 'Latest Library');
    StorageKeyManager.initialize(null);
    await File(p.join(profile.path, 'rune.gs')).writeAsString(
      jsonEncode({
        'ci.not.rune#default:library_path': [older, empty, latest],
      }),
    );

    const emptyRegistry = ListLibraryRecordsResponse(
      records: [],
      invalidRecords: [],
      lastOpenRecord: null,
    );
    final registry = LibraryRegistryProvider(
      loadRecords: () async => emptyRegistry,
      registerLocal: (path, alias, mode) async {
        if (path == empty && mode == null) {
          return const RegisterLibraryResponse(
            outcome: RegisterLibraryOutcomeNeedsInitializeMode(),
          );
        }
        return RegisterLibraryResponse(
          outcome: const RegisterLibraryOutcomeRegistered(),
          record: LibraryRecordSummary(
            shareSync: false,
            recordId: path,
            alias: alias,
            kind: LibraryRecordKindSummaryLocal(libraryId: path, path: path),
          ),
        );
      },
      openRecord: (recordId, callId) async => _opened(recordId, callId),
    );
    addTearDown(registry.dispose);
    await registry.ready;
    await registry.migrateLegacyLocalHistory();
    expect(shouldOpenLibraryAtStartup(null, registry), isTrue);
    expect(registry.records.map((record) => record.alias), [
      'Older Library',
      'Latest Library',
    ]);
    final state = LibraryOpenStateProvider(null, registry);
    addTearDown(state.dispose);
    expect(await state.initialOpen, isTrue);
    expect(state.openLocalFolderPath, latest);

    final afterRemoval = LibraryRegistryProvider(
      loadRecords: () async => emptyRegistry,
      registerLocal: (_, _, _) async => fail('Removed library was reimported'),
    );
    addTearDown(afterRemoval.dispose);
    await afterRemoval.ready;
    await afterRemoval.migrateLegacyLocalHistory();
    expect(afterRemoval.records, isEmpty);
    expect(shouldOpenLibraryAtStartup(null, afterRemoval), isFalse);
  });

  test(
    'loads record/open identity and opens the requested record id',
    () async {
      final openResponses =
          StreamController<RustSignalPack<OpenLibraryResponse>>.broadcast();
      final requests = <OpenLibraryRequest>[];
      final provider = LibraryRegistryProvider(
        loadRecords: () async => _listed(
          open: OpenRecord(
            recordId: 'record-1',
            generation: Uint64.fromBigInt(BigInt.from(8)),
          ),
        ),
        openRecord: (recordId, callId) async {
          final response = await awaitResponse(
            'OpenLibraryRequest',
            openResponses.stream,
            responseCallId: (signal) => signal.message.callId?.toInt(),
            send: (requestCallId) {
              final request = OpenLibraryRequest(
                callId: requestCallId,
                recordId: recordId,
              );
              requests.add(request);
              scheduleMicrotask(
                () => openResponses.add(
                  RustSignalPack(
                    _opened(recordId, requestCallId.toInt()),
                    Uint8List(0),
                  ),
                ),
              );
            },
          );
          return response.message;
        },
      );
      addTearDown(provider.dispose);
      addTearDown(openResponses.close);

      await provider.ready;
      expect(provider.records.single.recordId, 'record-1');
      expect(provider.openRecordId, 'record-1');
      expect(provider.openGeneration, 8);

      await provider.open('record-1');
      expect(requests.map((request) => request.recordId), ['record-1']);
    },
  );

  test(
    'opening a newly added record refreshes records so openRecord is populated',
    () async {
      const added = LibraryRecordSummary(
        shareSync: false,
        recordId: 'replica-record-2',
        alias: 'Bedroom Library',
        kind: LibraryRecordKindSummaryReplica(
          libraryId: 'remote-lib-1',
          ownerFingerprint: 'peer-fp',
        ),
      );
      var loads = 0;
      final provider = LibraryRegistryProvider(
        loadRecords: () async {
          loads++;
          return ListLibraryRecordsResponse(
            records: loads == 1 ? [_record()] : [_record(), added],
            invalidRecords: const [],
            open: loads == 1
                ? null
                : OpenRecord(
                    recordId: added.recordId,
                    generation: Uint64.fromBigInt(BigInt.from(9)),
                  ),
            lastOpenRecord: loads == 1 ? null : added.recordId,
          );
        },
        openRecord: (recordId, callId) async => _opened(recordId, callId),
      );
      addTearDown(provider.dispose);

      await provider.ready;
      expect(provider.openRecord, isNull);

      await provider.open(added.recordId);
      expect(loads, 2);
      expect(provider.openRecord?.recordId, added.recordId);
    },
  );

  test(
    'a failing record-list reload after open does not turn open into a failure',
    () async {
      var loads = 0;
      final provider = LibraryRegistryProvider(
        loadRecords: () async {
          loads++;
          if (loads == 1) return _listed();
          throw StateError('list failed');
        },
        openRecord: (recordId, callId) async => _opened(recordId, callId),
      );
      addTearDown(provider.dispose);
      await provider.ready;

      final response = await provider.open('newly-added');
      expect(response.recordId, 'newly-added');
      expect(loads, 2);
      expect(provider.openRecordId, 'newly-added');
      expect(provider.openGeneration, 9);
    },
  );

  test(
    'closing while the post-open record-list reload is in flight keeps the library closed',
    () async {
      const added = LibraryRecordSummary(
        shareSync: false,
        recordId: 'replica-record-2',
        alias: 'Bedroom Library',
        kind: LibraryRecordKindSummaryReplica(
          libraryId: 'remote-lib-1',
          ownerFingerprint: 'peer-fp',
        ),
      );
      final reloadCompleter = Completer<ListLibraryRecordsResponse>();
      var loads = 0;
      final provider = LibraryRegistryProvider(
        loadRecords: () {
          loads++;
          if (loads == 1) return Future.value(_listed());
          return reloadCompleter.future;
        },
        openRecord: (recordId, callId) async => _opened(recordId, callId),
      );
      addTearDown(provider.dispose);
      await provider.ready;

      final openFuture = provider.open(added.recordId);
      await Future<void>.delayed(Duration.zero);
      provider.onClosed();
      reloadCompleter.complete(
        ListLibraryRecordsResponse(
          records: [_record(), added],
          invalidRecords: const [],
          open: null,
          lastOpenRecord: added.recordId,
        ),
      );
      await openFuture;

      expect(provider.openRecordId, isNull);
      expect(provider.openGeneration, isNull);
      expect(provider.records.map((r) => r.recordId), [
        'record-1',
        added.recordId,
      ]);
    },
  );

  test(
    'a newer open completing while an earlier post-open reload is in flight is not rolled back',
    () async {
      const added = LibraryRecordSummary(
        shareSync: false,
        recordId: 'replica-record-2',
        alias: 'Bedroom Library',
        kind: LibraryRecordKindSummaryReplica(
          libraryId: 'remote-lib-1',
          ownerFingerprint: 'peer-fp',
        ),
      );
      final reloadCompleter = Completer<ListLibraryRecordsResponse>();
      var loads = 0;
      final provider = LibraryRegistryProvider(
        loadRecords: () {
          loads++;
          if (loads == 1) return Future.value(_listed());
          return reloadCompleter.future;
        },
        openRecord: (recordId, callId) async => OpenLibraryResponse(
          callId: Uint64.fromBigInt(BigInt.from(callId)),
          recordId: recordId,
          generation: Uint64.fromBigInt(
            BigInt.from(recordId == added.recordId ? 5 : 6),
          ),
        ),
      );
      addTearDown(provider.dispose);
      await provider.ready;

      final firstOpen = provider.open(added.recordId);
      await Future<void>.delayed(Duration.zero);
      await provider.open('record-1');
      reloadCompleter.complete(
        ListLibraryRecordsResponse(
          records: [_record(), added],
          invalidRecords: const [],
          open: OpenRecord(
            recordId: added.recordId,
            generation: Uint64.fromBigInt(BigInt.from(5)),
          ),
          lastOpenRecord: added.recordId,
        ),
      );
      await firstOpen;

      expect(provider.openRecordId, 'record-1');
      expect(provider.openGeneration, 6);
    },
  );

  test(
    'removing the open record closes it before removing its record',
    () async {
      final sequence = <String>[];
      final provider = LibraryRegistryProvider(
        loadRecords: () async => _listed(
          open: OpenRecord(
            recordId: 'record-1',
            generation: Uint64.fromBigInt(BigInt.from(8)),
          ),
        ),
        closeRecord: () async {
          sequence.add('close');
        },
        removeRecord: (recordId) async {
          expect(recordId, 'record-1');
          sequence.add('remove');
          return const RemoveLibraryRecordResponse();
        },
      );
      addTearDown(provider.dispose);

      await provider.ready;
      await provider.remove('record-1');
      expect(sequence, ['close', 'remove']);
      expect(provider.records, isEmpty);
    },
  );

  test('a service registered again keeps its one record', () async {
    const apple = LibraryRecordSummary(
      shareSync: false,
      recordId: 'apple-record',
      alias: 'Apple Music',
      kind: LibraryRecordKindSummaryAppleMusic(),
      signedIn: true,
    );
    final services = <StreamingService>[];
    final provider = LibraryRegistryProvider(
      loadRecords: () async => _listed(),
      registerService: (service, alias, signIn) async {
        services.add(service);
        return const RegisterLibraryResponse(
          record: apple,
          outcome: RegisterLibraryOutcomeRegistered(),
        );
      },
    );
    addTearDown(provider.dispose);
    await provider.ready;

    for (var round = 0; round < 2; round++) {
      await provider.registerServiceLibrary(
        StreamingService.appleMusic,
        'Apple Music',
        const ServiceSignInPlatform(userToken: 'user'),
      );
    }

    expect(services, [
      StreamingService.appleMusic,
      StreamingService.appleMusic,
    ]);
    expect(provider.records.map((record) => record.recordId), [
      'record-1',
      'apple-record',
    ]);
  });

  test('a sign-in goes to the record it is for', () async {
    final signIns = <String>[];
    final provider = LibraryRegistryProvider(
      loadRecords: () async => _listed(),
      signInService: (recordId, signIn) async {
        final platform = signIn as ServiceSignInPlatform;
        signIns.add('$recordId ${platform.userToken}');
      },
    );
    addTearDown(provider.dispose);
    await provider.ready;

    await provider.signInServiceLibrary(
      'apple-record',
      const ServiceSignInPlatform(userToken: 'user'),
    );

    expect(signIns, ['apple-record user']);
  });

  testWidgets('folder registration asks for a mode, retries, then opens', (
    tester,
  ) async {
    final modes = <LibraryInitializeMode?>[];
    final steps = <String>[];
    final provider = LibraryRegistryProvider(
      loadRecords: () async => ListLibraryRecordsResponse(
        records: const [],
        invalidRecords: const [],
        lastOpenRecord: null,
      ),
      saveBookmark: (path) async => steps.add('bookmark $path'),
      registerLocal: (path, alias, mode) async {
        expect(path, '/new/music');
        expect(alias, 'Music');
        modes.add(mode);
        if (mode == null) {
          return const RegisterLibraryResponse(
            outcome: RegisterLibraryOutcomeNeedsInitializeMode(),
          );
        }
        return RegisterLibraryResponse(
          record: _record(),
          outcome: const RegisterLibraryOutcomeRegistered(),
        );
      },
      openRecord: (recordId, callId) async {
        steps.add('open $recordId');
        return _opened(recordId, callId);
      },
    );
    addTearDown(provider.dispose);
    await provider.ready;

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Builder(
          builder: (context) => FilledButton(
            onPressed: () => registerAndOpenLocalFolder(
              context,
              provider,
              '/new/music',
              'Music',
            ),
            child: const Text('Add folder'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('Add folder'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Local hard drive'));
    await tester.pumpAndSettle();

    expect(modes, [null, LibraryInitializeMode.portable]);
    expect(steps, ['bookmark /new/music', 'open record-1']);
  });

  test('open refreshes records when opening a newly added record', () async {
    var loadCount = 0;
    final record = _record();
    final provider = LibraryRegistryProvider(
      loadRecords: () async {
        loadCount++;
        return ListLibraryRecordsResponse(
          records: loadCount == 1 ? const [] : [record],
          invalidRecords: const [],
          open: loadCount == 1
              ? null
              : OpenRecord(
                  recordId: record.recordId,
                  generation: Uint64(BigInt.one),
                ),
          lastOpenRecord: loadCount == 1 ? null : record.recordId,
        );
      },
      openRecord: (recordId, callId) async => _opened(recordId, callId),
    );
    addTearDown(provider.dispose);
    await provider.ready;
    expect(provider.records, isEmpty);

    await provider.open(record.recordId);
    expect(loadCount, 2);
    expect(provider.openRecord?.recordId, record.recordId);
  });
}
