import 'ensure_node_initialized.dart';
import 'request_failure.dart';
import '../../bindings/bindings.dart';

const _timeout = Duration(seconds: 30);

Future<ReplaceSubsonicCredentialResponse> replaceSubsonicCredential(
  String recordId,
  String username,
  String password,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'ReplaceSubsonicCredentialRequest',
    ReplaceSubsonicCredentialResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => ReplaceSubsonicCredentialRequest(
      recordId: recordId,
      username: username,
      password: password,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Registers the library of [service] with [signIn], or signs in again the one
/// this device already has.
Future<RegisterLibraryResponse> registerServiceLibrary(
  StreamingService service,
  String alias,
  ServiceSignIn signIn,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'RegisterServiceLibraryRequest',
    RegisterLibraryResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => RegisterServiceLibraryRequest(
      service: service,
      alias: alias,
      signIn: signIn,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Signs the streaming service library of [recordId] in with [signIn].
Future<void> signInServiceLibrary(String recordId, ServiceSignIn signIn) async {
  await ensureNodeInitialized();
  await awaitResponse(
    'SignInServiceLibraryRequest',
    SignInServiceLibraryResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SignInServiceLibraryRequest(
      recordId: recordId,
      signIn: signIn,
      callId: callId,
    ).sendSignalToRust(),
  );
}

Future<ListPeerLibrariesResponse> listPeerLibraries(String fingerprint) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'ListPeerLibrariesRequest',
    ListPeerLibrariesResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => ListPeerLibrariesRequest(
      fingerprint: fingerprint,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<RegisterLibraryResponse> registerOpenDalLibrary(
  OpenDalLibraryService service,
  String alias,
  ShareDataChoice shareDataChoice,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'RegisterOpenDalLibraryRequest',
    RegisterLibraryResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => RegisterOpenDalLibraryRequest(
      service: service,
      alias: alias,
      shareDataChoice: shareDataChoice,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<DetectOpenDalShareDataResponse> detectOpenDalShareData(
  OpenDalLibraryService service,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'DetectOpenDalShareDataRequest',
    DetectOpenDalShareDataResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => DetectOpenDalShareDataRequest(
      service: service,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<VerifyOpenDalConnectionResponse> verifyOpenDalConnection(
  OpenDalLibraryService service,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'VerifyOpenDalConnectionRequest',
    VerifyOpenDalConnectionResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => VerifyOpenDalConnectionRequest(
      service: service,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<RegisterLibraryResponse> registerSubsonicLibrary(
  String endpoint,
  String username,
  String password,
  String alias,
  SubsonicOpenModeMessage? mode,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'RegisterSubsonicLibraryRequest',
    RegisterLibraryResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => RegisterSubsonicLibraryRequest(
      endpoint: endpoint,
      username: username,
      password: password,
      alias: alias,
      mode: mode,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<AddRemoteLibraryResponse> addRemoteLibrary(
  PeerLibrary library,
  String fingerprint,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'AddRemoteLibraryRequest',
    AddRemoteLibraryResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => AddRemoteLibraryRequest(
      fingerprint: fingerprint,
      libraryId: library.libraryId,
      alias: library.alias,
      connection: library.connection,
      sync: library.sync,
      kind: library.kind,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

Future<ListLocalLibrariesResponse> listLocalLibraries() async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'ListLocalLibrariesRequest',
    ListLocalLibrariesResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        ListLocalLibrariesRequest(callId: callId).sendSignalToRust(),
  );
  return response.message;
}

/// Syncs a library stored in a shared folder with that folder now, and
/// returns why the pass failed, or null when it succeeded.
Future<ShareSyncFailure?> syncShareLibrary(String libraryId) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'SyncShareLibraryRequest',
    SyncShareLibraryResponse.rustSignalStream,
    // The reply only comes when the pass has ended, and the first pull of a
    // large library takes long.
    timeout: const Duration(minutes: 30),
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SyncShareLibraryRequest(
      libraryId: libraryId,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message.shareFailure;
}

/// Lets a sync of the Apple Music library of the record [recordId] append the
/// catalog songs of Rune's mixes to the user's Apple Music, or stops it.
Future<void> setAppleMusicSyncMixes(String recordId, bool enabled) async {
  await ensureNodeInitialized();
  await awaitResponse(
    'SetAppleMusicSyncMixesRequest',
    SetAppleMusicSyncMixesResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SetAppleMusicSyncMixesRequest(
      recordId: recordId,
      enabled: enabled,
      callId: callId,
    ).sendSignalToRust(),
  );
}

/// Syncs the Apple Music library of the record [recordId] with the user's
/// Apple Music account now. The response says why the sync failed, if it did,
/// and what it changed, also when it failed partway.
Future<SyncAppleMusicLibraryResponse> syncAppleMusicLibrary(
  String recordId,
) async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'SyncAppleMusicLibraryRequest',
    SyncAppleMusicLibraryResponse.rustSignalStream,
    // The reply only comes when the sync has ended, and the first sync of a
    // large library writes every like and playlist one request at a time, so
    // it takes many minutes. A shorter wait would report a sync that is still
    // running as failed. A sync the hub refuses answers at once.
    timeout: const Duration(minutes: 30),
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SyncAppleMusicLibraryRequest(
      libraryId: recordId,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}
