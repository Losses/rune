import 'dart:async';
import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:path/path.dart' as p;
import 'package:rinf/rinf.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../utils/api/ensure_node_initialized.dart';
import '../utils/api/request_failure.dart';
import '../utils/api/call_id.dart';
import '../utils/api/library_registry.dart' as library_api;
import '../utils/rune_log.dart';
import '../utils/settings_manager.dart';
import '../utils/dialogs/select_library_mode/show_select_library_mode_dialog.dart';
import '../utils/file_storage/mac_secure_manager.dart';

/// What to tell the user about a failed library action.
String libraryFailureMessage(AppLocalizations s, Object error) =>
    error is RequestFailure ? requestFailureSummary(s, error) : s.unknownError;

/// Optional raw diagnostic detail for a failed library action, shown inside
/// the collapsible technical details section of an error dialog.
String? libraryFailureDetails(AppLocalizations s, Object error) {
  if (error is! RequestFailure) return null;
  final summary = requestFailureSummary(s, error);
  final detail = requestFailureDetail(error);
  if (detail == null || detail == summary) return null;
  return detail;
}

/// Whether a library could not open because its account was not authorized,
/// which a new sign-in can fix.
bool needsLibraryRelogin(Object? error) => switch (error) {
  RequestFailure(
    cause: RequestFailureCauseLibraryOpenFailed(
      kind: OpenLibraryFailureKind.remoteNotAuthorized,
    ),
  ) =>
    true,
  _ => false,
};

/// Canonicalizes a local library path for matching pre-registry history entries.
String canonicalizeLegacyLocalPath(String path, {bool? isWindows}) {
  if (isWindows ?? Platform.isWindows) {
    var normalized = path;
    if (normalized.length >= 8 &&
        normalized.substring(0, 8).toLowerCase() == r'\\?\unc\') {
      normalized = r'\\' + normalized.substring(8);
    } else if (normalized.startsWith(r'\\?\')) {
      normalized = normalized.substring(4);
    }
    return p.windows.normalize(normalized).toLowerCase();
  }
  return p.posix.normalize(path);
}

Future<LibraryRecordSummary?> registerAndOpenLocalFolder(
  BuildContext context,
  LibraryRegistryProvider registry,
  String path,
  String alias,
) async {
  var response = await registry.registerLocalFolder(path, alias, null);
  if (response.outcome is RegisterLibraryOutcomeNeedsInitializeMode) {
    if (!context.mounted) return null;
    final mode = Platform.isAndroid
        ? LibraryInitializeMode.redirected
        : await showSelectLibraryModeDialog(context);
    if (mode == null || !context.mounted) return null;
    response = await registry.registerLocalFolder(path, alias, mode);
  }
  if (response.outcome is! RegisterLibraryOutcomeRegistered ||
      response.record == null) {
    return null;
  }
  await registry.saveFolderBookmark(path);
  await registry.open(response.record!.recordId);
  return response.record;
}

class LibraryRegistryProvider extends ChangeNotifier {
  LibraryRegistryProvider({
    Future<ListLibraryRecordsResponse> Function()? loadRecords,
    Future<OpenLibraryResponse> Function(String recordId, int callId)?
    openRecord,
    Future<ReplaceSubsonicCredentialResponse> Function(
      String recordId,
      String username,
      String password,
    )?
    replaceCredential,
    Future<RegisterLibraryResponse> Function(
      String path,
      String alias,
      LibraryInitializeMode? mode, {
      bool adoptLegacyRedirect,
    })?
    registerLocal,
    Future<RegisterLibraryResponse> Function(String fingerprint, String alias)?
    registerRemote,
    Future<RegisterLibraryResponse> Function(
      StreamingService service,
      String alias,
      ServiceSignIn signIn,
    )?
    registerService,
    Future<void> Function(String recordId, ServiceSignIn signIn)? signInService,
    Future<void> Function(String path)? saveBookmark,
    Future<void> Function()? closeRecord,
    Future<RemoveLibraryRecordResponse> Function(String recordId)? removeRecord,
    Stream<RustSignalPack<LibraryRecordsChanged>>? recordsChanged,
  }) : _loadRecords = loadRecords,
       _openRecord = openRecord,
       _replaceCredential = replaceCredential,
       _registerLocal = registerLocal,
       _registerRemote = registerRemote,
       _registerService = registerService,
       _signInService = signInService,
       _saveBookmark = saveBookmark,
       _closeRecord = closeRecord,
       _removeRecord = removeRecord {
    _recordsSubscription =
        (recordsChanged ?? LibraryRecordsChanged.rustSignalStream).listen(
          (signal) => _setRecords(
            signal.message.records,
            signal.message.invalidRecords,
            signal.message.open,
          ),
        );
    ready = refresh();
  }

  List<LibraryRecordSummary> _records = const [];
  List<InvalidLibraryRecordSummary> _invalidRecords = const [];
  String? _openRecordId;
  int? _openGeneration;
  int _pendingOpens = 0;
  String? _lastOpenRecordId;
  bool _completeLegacyMigrationAfterOpen = false;
  bool _disposed = false;
  StreamSubscription<dynamic>? _recordsSubscription;
  late final Future<void> ready;
  final Future<ListLibraryRecordsResponse> Function()? _loadRecords;
  final Future<OpenLibraryResponse> Function(String, int)? _openRecord;
  final Future<ReplaceSubsonicCredentialResponse> Function(
    String,
    String,
    String,
  )?
  _replaceCredential;
  final Future<RegisterLibraryResponse> Function(
    String,
    String,
    LibraryInitializeMode?, {
    bool adoptLegacyRedirect,
  })?
  _registerLocal;
  final Future<RegisterLibraryResponse> Function(String, String)?
  _registerRemote;
  final Future<RegisterLibraryResponse> Function(
    StreamingService,
    String,
    ServiceSignIn,
  )?
  _registerService;
  final Future<void> Function(String, ServiceSignIn)? _signInService;
  final Future<void> Function(String)? _saveBookmark;
  final Future<void> Function()? _closeRecord;
  final Future<RemoveLibraryRecordResponse> Function(String)? _removeRecord;

  List<LibraryRecordSummary> get records => List.unmodifiable(_records);
  List<InvalidLibraryRecordSummary> get invalidRecords =>
      List.unmodifiable(_invalidRecords);
  String? get openRecordId => _openRecordId;
  int? get openGeneration => _openGeneration;
  bool get isOpening => _pendingOpens > 0;
  String? get lastOpenRecordId => _lastOpenRecordId;
  LibraryRecordSummary? get openRecord {
    final id = _openRecordId;
    if (id == null) return null;
    for (final record in _records) {
      if (record.recordId == id) return record;
    }
    return null;
  }

  void onClosed() {
    _openRecordId = null;
    _openGeneration = null;
    if (!_disposed) notifyListeners();
  }

  void _setRecords(
    List<LibraryRecordSummary> records,
    List<InvalidLibraryRecordSummary> invalidRecords,
    OpenRecord? open,
  ) {
    _records = List.unmodifiable(records);
    _invalidRecords = List.unmodifiable(invalidRecords);
    _openRecordId = open?.recordId;
    _openGeneration = open?.generation.toInt();
    if (!_disposed) notifyListeners();
  }

  Future<ListLibraryRecordsResponse> _fetchRecords() async {
    if (_loadRecords != null) {
      return await _loadRecords();
    }
    await ensureNodeInitialized();
    return (await awaitResponse(
      'ListLibraryRecordsRequest',
      ListLibraryRecordsResponse.rustSignalStream,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) =>
          ListLibraryRecordsRequest(callId: callId).sendSignalToRust(),
    )).message;
  }

  Future<void> refresh() async {
    final response = await _fetchRecords();
    _lastOpenRecordId = response.lastOpenRecord;
    _setRecords(response.records, response.invalidRecords, response.open);
  }

  // A list journals the remaining paths (possibly empty while waiting for
  // the first successful open). True means migration is finished.
  static const _legacyMigrationKey = 'legacy_library_history_migration';

  /// Imports pre-registry local library history before the app chooses its
  /// startup route. Unfinished paths and the startup selection survive a retry.
  Future<void> migrateLegacyLocalHistory() async {
    final settings = SettingsManager();
    final progress = await settings.getValue<Object>(_legacyMigrationKey);
    if (progress == true) return;
    final history = await settings.getValue<List<Object?>>('library_path');
    final paths = history?.whereType<String>().where(p.isAbsolute).toList();
    if (paths == null || paths.isEmpty) return;

    final List<String> pending;
    if (progress is List<Object?>) {
      pending = progress.whereType<String>().toList();
    } else {
      // Never merge old history into an established registry. Journal first so
      // records added by an interrupted import don't look like an existing setup.
      if (_records.isNotEmpty ||
          _invalidRecords.isNotEmpty ||
          _lastOpenRecordId != null) {
        await settings.setValue(_legacyMigrationKey, true);
        return;
      }
      final seen = <String>{};
      final deduped = <String>[];
      // Walk newest-first so deduplication keeps the newest entry for selection.
      for (final path in paths.reversed) {
        if (seen.add(canonicalizeLegacyLocalPath(path))) {
          deduped.add(path);
        }
      }
      pending = deduped.reversed.toList();
      await settings.setValue(_legacyMigrationKey, pending);
    }

    final retry = <String>[];
    for (final path in pending) {
      final canonical = canonicalizeLegacyLocalPath(path);
      if (_records.any((record) {
        final kind = record.kind;
        return kind is LibraryRecordKindSummaryLocal &&
            canonicalizeLegacyLocalPath(kind.path) == canonical;
      })) {
        continue;
      }
      try {
        final response = await registerLocalFolder(
          path,
          p.basename(path),
          null,
          adoptLegacyRedirect: true,
        );
        if (response.record != null) continue;
        // The hub reports a folder with no database as uninitialized, even
        // when its drive is unplugged. Only skip folders we can actually see.
        if (response.outcome is RegisterLibraryOutcomeNeedsInitializeMode &&
            await Directory(
              path,
            ).exists().timeout(const Duration(seconds: 30))) {
          continue;
        }
      } on Exception catch (error) {
        warn$('Could not migrate legacy library $path: $error');
      }
      retry.add(path);
    }

    final hadPersistedSelection = _lastOpenRecordId != null;
    if (!hadPersistedSelection) {
      final recordsByPath = {
        for (final record in _records)
          if (record.kind case LibraryRecordKindSummaryLocal(:final path))
            canonicalizeLegacyLocalPath(path): record.recordId,
      };
      _lastOpenRecordId = paths.reversed
          .map((path) => recordsByPath[canonicalizeLegacyLocalPath(path)])
          .whereType<String>()
          .firstOrNull;
    }
    _completeLegacyMigrationAfterOpen =
        retry.isEmpty && !hadPersistedSelection && _lastOpenRecordId != null;
    if (retry.isEmpty && !_completeLegacyMigrationAfterOpen) {
      await settings.setValue(_legacyMigrationKey, true);
    } else if (retry.length != pending.length) {
      await settings.setValue(_legacyMigrationKey, retry);
    }
  }

  Future<void> _reloadRecordList() async {
    final response = await _fetchRecords();
    _records = List.unmodifiable(response.records);
    _invalidRecords = List.unmodifiable(response.invalidRecords);
    if (!_disposed) notifyListeners();
  }

  Future<OpenLibraryResponse> open(String recordId) async {
    _pendingOpens++;
    if (!_disposed && _pendingOpens == 1) notifyListeners();
    try {
      final OpenLibraryResponse response;
      if (_openRecord == null) {
        await ensureNodeInitialized();
        response = (await awaitResponse(
          'OpenLibraryRequest',
          OpenLibraryResponse.rustSignalStream,
          responseCallId: (response) => response.message.callId?.toInt(),
          send: (callId) => OpenLibraryRequest(
            callId: callId,
            recordId: recordId,
          ).sendSignalToRust(),
        )).message;
      } else {
        response = await _openRecord(recordId, nextCallId().toInt());
      }
      _openRecordId = response.recordId;
      _openGeneration = response.generation.toInt();
      _lastOpenRecordId = response.recordId;
      if (!_records.any((record) => record.recordId == response.recordId)) {
        try {
          await _reloadRecordList();
          if (!_records.any((record) => record.recordId == response.recordId)) {
            warn$(
              'Opened library record ${response.recordId} is still absent after reloading library records',
            );
          }
        } on Object catch (error) {
          // The library is already open in the hub; do not turn a list-reload
          // failure into an open failure.
          warn$('Could not reload library records after opening: $error');
        }
      }
      if (_completeLegacyMigrationAfterOpen) {
        // The hub writes last-open before acknowledging a successful open.
        try {
          await SettingsManager().setValue(_legacyMigrationKey, true);
          _completeLegacyMigrationAfterOpen = false;
        } on Exception catch (error) {
          warn$('Could not finish legacy library migration: $error');
        }
      }
      return response;
    } finally {
      _pendingOpens--;
      if (!_disposed) notifyListeners();
    }
  }

  Future<ReplaceSubsonicCredentialResponse> replaceSubsonicCredential(
    String recordId,
    String username,
    String password,
  ) => _replaceCredential == null
      ? library_api.replaceSubsonicCredential(recordId, username, password)
      : _replaceCredential(recordId, username, password);

  /// Keeps access to a folder the user just registered. A sandboxed macOS app
  /// can reopen a user-picked folder after a restart only through a
  /// security-scoped bookmark taken now; other platforms skip this.
  Future<void> saveFolderBookmark(String path) => _saveBookmark == null
      ? MacSecureManager().saveBookmark(path)
      : _saveBookmark(path);

  Future<RegisterLibraryResponse> registerLocalFolder(
    String path,
    String alias,
    LibraryInitializeMode? mode, {
    bool adoptLegacyRedirect = false,
  }) async {
    final response = _registerLocal == null
        ? await _register(
            'RegisterLocalLibraryRequest',
            RegisterLibraryResponse.rustSignalStream,
            (callId) => RegisterLocalLibraryRequest(
              path: path,
              alias: alias,
              mode: mode,
              adoptLegacyRedirect: adoptLegacyRedirect,
              callId: callId,
            ).sendSignalToRust(),
          )
        : await _registerLocal(
            path,
            alias,
            mode,
            adoptLegacyRedirect: adoptLegacyRedirect,
          );
    return _acceptRegisterResponse(response);
  }

  Future<RegisterLibraryResponse> registerRemoteControl(
    String fingerprint,
    String alias,
  ) async {
    final response = _registerRemote == null
        ? await _register(
            'RegisterRemoteControlRequest',
            RegisterLibraryResponse.rustSignalStream,
            (callId) => RegisterRemoteControlRequest(
              fingerprint: fingerprint,
              alias: alias,
              callId: callId,
            ).sendSignalToRust(),
          )
        : await _registerRemote(fingerprint, alias);
    return _acceptRegisterResponse(response);
  }

  /// Registers the library of a streaming service, signed in with [signIn]. A
  /// service this device already has keeps its record, which comes back signed
  /// in again.
  Future<RegisterLibraryResponse> registerServiceLibrary(
    StreamingService service,
    String alias,
    ServiceSignIn signIn,
  ) async {
    final response = _registerService == null
        ? await library_api.registerServiceLibrary(service, alias, signIn)
        : await _registerService(service, alias, signIn);
    return _acceptRegisterResponse(response);
  }

  /// Signs the streaming service library of [recordId] in with [signIn].
  Future<void> signInServiceLibrary(String recordId, ServiceSignIn signIn) =>
      _signInService == null
      ? library_api.signInServiceLibrary(recordId, signIn)
      : _signInService(recordId, signIn);

  Future<RegisterLibraryResponse> _register(
    String request,
    Stream<RustSignalPack<RegisterLibraryResponse>> responses,
    void Function(Uint64 callId) send,
  ) async {
    await ensureNodeInitialized();
    final signal = await awaitResponse(
      request,
      responses,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: send,
    );
    return signal.message;
  }

  RegisterLibraryResponse _acceptRegisterResponse(
    RegisterLibraryResponse response,
  ) {
    if (response.record != null) {
      _records = [
        ..._records.where((r) => r.recordId != response.record!.recordId),
        response.record!,
      ];
      if (!_disposed) notifyListeners();
    }
    return response;
  }

  /// Removes the record. With [deleteDeviceData], as a reset does, what the
  /// library keeps only on this device goes with it too.
  Future<void> remove(String recordId, {bool deleteDeviceData = false}) async {
    if (_openRecordId == recordId) {
      if (_closeRecord != null) {
        await _closeRecord();
      } else {
        await ensureNodeInitialized();
        await awaitResponse(
          'CloseLibraryRequest',
          CloseLibraryResponse.rustSignalStream,
          responseCallId: (response) => response.message.callId?.toInt(),
          send: (callId) =>
              CloseLibraryRequest(callId: callId).sendSignalToRust(),
        );
      }
      _openRecordId = null;
      _openGeneration = null;
    }
    if (_removeRecord == null) {
      await ensureNodeInitialized();
      await awaitResponse(
        'RemoveLibraryRecordRequest',
        RemoveLibraryRecordResponse.rustSignalStream,
        responseCallId: (response) => response.message.callId?.toInt(),
        send: (callId) => RemoveLibraryRecordRequest(
          recordId: recordId,
          callId: callId,
          deleteDeviceData: deleteDeviceData,
        ).sendSignalToRust(),
      );
    } else {
      await _removeRecord(recordId);
    }
    _records = _records.where((record) => record.recordId != recordId).toList();
    _invalidRecords = _invalidRecords
        .where((record) => record.recordId != recordId)
        .toList();
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _recordsSubscription?.cancel();
    super.dispose();
  }
}
