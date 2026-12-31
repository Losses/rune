import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart' show MethodChannel;
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/library_open_state.dart';
import '../../providers/library_registry.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/storage_key_manager.dart';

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

class _LegacyLibraryHub {
  final records = <String, LibraryRecordSummary>{};
  final needsInitialization = <String>{};
  final registrationFailures = <String, Exception>{};
  final adoptLegacyRedirectCalls = <String, bool>{};
  String? lastOpen;
  Exception? openFailure;

  Future<LibraryRegistryProvider> start() async {
    final registry = LibraryRegistryProvider(
      loadRecords: () async => ListLibraryRecordsResponse(
        records: records.values.toList(),
        invalidRecords: const [],
        lastOpenRecord: lastOpen,
      ),
      registerLocal: (path, alias, mode, {adoptLegacyRedirect = false}) async {
        expect(mode, isNull, reason: 'Migration must not initialize folders');
        adoptLegacyRedirectCalls[path] = adoptLegacyRedirect;
        if (registrationFailures[path] case final error?) throw error;
        if (needsInitialization.contains(path)) {
          return const RegisterLibraryResponse(
            outcome: RegisterLibraryOutcomeNeedsInitializeMode(),
          );
        }
        final record = LibraryRecordSummary(
          shareSync: false,
          recordId: path,
          alias: alias,
          kind: LibraryRecordKindSummaryLocal(libraryId: path, path: path),
        );
        records[path] = record;
        return RegisterLibraryResponse(
          outcome: const RegisterLibraryOutcomeRegistered(),
          record: record,
        );
      },
      openRecord: (recordId, callId) async {
        if (openFailure case final error?) throw error;
        expect(records, contains(recordId));
        lastOpen = recordId;
        return _opened(recordId, callId);
      },
    );
    addTearDown(registry.dispose);
    await registry.ready;
    await registry.migrateLegacyLocalHistory();
    return registry;
  }
}

void main() {
  group('legacy local library startup', () {
    TestWidgetsFlutterBinding.ensureInitialized();
    const channel = MethodChannel('plugins.flutter.io/path_provider');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    late Directory profile;
    late String older, latest, empty, slow, busy, missing, normA, normB, normASlash, normADot;

    setUpAll(() async {
      profile = await Directory.systemTemp.createTemp('rune-legacy');
      messenger.setMockMethodCallHandler(channel, (_) async => profile.path);
      older = p.join(profile.path, 'Older Library');
      latest = p.join(profile.path, 'Latest Library');
      empty = p.join(profile.path, 'Uninitialized Folder');
      slow = p.join(profile.path, 'Slow Library');
      busy = p.join(profile.path, 'Busy Library');
      missing = p.join(profile.path, 'Disconnected Drive');
      normA = p.join(profile.path, 'music', 'a');
      normB = p.join(profile.path, 'music', 'b');
      normASlash = '$normA${p.separator}';
      normADot = p.join(profile.path, 'music', '.', 'a');
      await Directory(empty).create();
      await File(p.join(profile.path, 'rune.gs')).writeAsString(
        jsonEncode({
          'ci.not.rune#legacy-fallback:library_path': [older, latest, empty],
          'ci.not.rune#legacy-partial:library_path': [
            older,
            slow,
            busy,
            latest,
            missing,
          ],
          'ci.not.rune#legacy-open:library_path': [older, latest],
          'ci.not.rune#legacy-norm:library_path': [
            normASlash,
            normB,
            normA,
            normADot,
          ],
        }),
      );
    });

    tearDownAll(() async {
      messenger.setMockMethodCallHandler(channel, null);
      StorageKeyManager.initialize(null);
      await profile.delete(recursive: true);
    });

    test(
      'opens the newest usable library without initializing a folder',
      () async {
        StorageKeyManager.initialize('legacy-fallback');
        final hub = _LegacyLibraryHub()..needsInitialization.add(empty);
        final registry = await hub.start();
        expect(shouldOpenLibraryAtStartup(null, registry), isTrue);
        expect(hub.adoptLegacyRedirectCalls[older], isTrue);
        expect(hub.adoptLegacyRedirectCalls[latest], isTrue);
        expect(hub.adoptLegacyRedirectCalls[empty], isTrue);
        expect(registry.records.map((record) => record.alias), [
          'Older Library',
          'Latest Library',
        ]);
        final state = LibraryOpenStateProvider(null, registry);
        addTearDown(state.dispose);
        expect(await state.initialOpen, isTrue);
        expect(state.openLocalFolderPath, latest);

        hub.records.clear();
        hub.lastOpen = null;
        final afterRemoval = await hub.start();
        expect(afterRemoval.records, isEmpty);
        expect(shouldOpenLibraryAtStartup(null, afterRemoval), isFalse);
      },
    );

    test(
      'retries unfinished paths after a partial import and a restart',
      () async {
        StorageKeyManager.initialize('legacy-partial');
        final hub = _LegacyLibraryHub()..needsInitialization.add(missing);
        hub.registrationFailures[slow] = TimeoutException('put on hold');
        hub.registrationFailures[busy] = const RequestFailure(
          'RegisterLocalLibraryRequest',
          RequestErrorKind.unavailable,
          'storage busy',
        );

        final first = await hub.start();
        expect(first.records.map((record) => record.recordId), [older, latest]);
        final firstOpen = LibraryOpenStateProvider(null, first);
        addTearDown(firstOpen.dispose);
        expect(await firstOpen.initialOpen, isTrue);
        expect(firstOpen.openLocalFolderPath, latest);

        // The user removes one of the imported records before restarting.
        hub.records.remove(older);
        hub.registrationFailures.clear();
        hub.needsInitialization.clear();
        final restarted = await hub.start();
        expect(
          restarted.records.map((record) => record.recordId),
          unorderedEquals([slow, busy, latest, missing]),
        );
        final reopened = LibraryOpenStateProvider(null, restarted);
        addTearDown(reopened.dispose);
        expect(await reopened.initialOpen, isTrue);
        expect(reopened.openLocalFolderPath, latest);
      },
    );

    test(
      'retries the startup selection after an initial open failure',
      () async {
        StorageKeyManager.initialize('legacy-open');
        final hub = _LegacyLibraryHub()
          ..openFailure = TimeoutException('could not open this time');
        final first = await hub.start();
        final failed = LibraryOpenStateProvider(null, first);
        addTearDown(failed.dispose);
        expect(await failed.initialOpen, isFalse);
        expect(failed.initialOpenFailure, isA<TimeoutException>());
        expect(hub.lastOpen, isNull);

        hub.openFailure = null;
        final restarted = await hub.start();
        expect(shouldOpenLibraryAtStartup(null, restarted), isTrue);
        final state = LibraryOpenStateProvider(null, restarted);
        addTearDown(state.dispose);
        expect(await state.initialOpen, isTrue);
        expect(state.openLocalFolderPath, latest);
        expect(hub.lastOpen, latest);
      },
    );

    test(
      'deduplicates normalized paths and matches registered records',
      () async {
        StorageKeyManager.initialize('legacy-norm');
        final registeredOrder = <String>[];
        final records = <LibraryRecordSummary>[];
        final registry = LibraryRegistryProvider(
          loadRecords: () async => ListLibraryRecordsResponse(
            records: records,
            invalidRecords: const [],
            lastOpenRecord: null,
          ),
          registerLocal:
              (path, alias, mode, {adoptLegacyRedirect = false}) async {
                expect(mode, isNull);
                expect(adoptLegacyRedirect, isTrue);
                registeredOrder.add(path);
                final record = LibraryRecordSummary(
                  shareSync: false,
                  recordId: 'rec-${registeredOrder.length}',
                  alias: alias,
                  kind: LibraryRecordKindSummaryLocal(
                    libraryId: 'lib-${registeredOrder.length}',
                    path: p.normalize(path),
                  ),
                );
                records.add(record);
                return RegisterLibraryResponse(
                  outcome: const RegisterLibraryOutcomeRegistered(),
                  record: record,
                );
              },
        );
        addTearDown(registry.dispose);
        await registry.ready;
        await registry.migrateLegacyLocalHistory();

        // Newest-first deduplication keeps normADot (replacing normASlash and
        // normA) after normB in chronological order.
        expect(registeredOrder, [normB, normADot]);
        expect(registry.records, hasLength(2));
        expect(registry.lastOpenRecordId, 'rec-2');
      },
    );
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
      registerLocal: (path, alias, mode, {adoptLegacyRedirect = false}) async {
        expect(path, '/new/music');
        expect(alias, 'Music');
        expect(adoptLegacyRedirect, isFalse);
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

  test(
    'canonicalizeLegacyLocalPath normalizes Windows separators, casing, trailing slashes, and prefixes',
    () {
      const expected = r'd:\music\lossless';
      expect(
        canonicalizeLegacyLocalPath(r'D:\Music\Lossless', isWindows: true),
        expected,
      );
      expect(
        canonicalizeLegacyLocalPath(r'd:/music/lossless/', isWindows: true),
        expected,
      );
      expect(
        canonicalizeLegacyLocalPath(r'\\?\D:\MUSIC\Lossless\', isWindows: true),
        expected,
      );
      expect(
        canonicalizeLegacyLocalPath(
          r'\\?\UNC\Server\Share\Music\',
          isWindows: true,
        ),
        r'\\server\share\music',
      );
      expect(
        canonicalizeLegacyLocalPath(
          r'\\?\Unc\Server\Share\Music\',
          isWindows: true,
        ),
        r'\\server\share\music',
      );
      expect(
        canonicalizeLegacyLocalPath('/mnt/music/../music/flacs/', isWindows: false),
        '/mnt/music/flacs',
      );
    },
  );
}
