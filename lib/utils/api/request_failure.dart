import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../dialogs/information/error.dart';
import '../l10n.dart';
import '../library_registry_messages.dart';
import '../remote_connection_messages.dart';
import 'call_id.dart';

class RequestFailure implements Exception {
  final String request;
  final int? callId;
  final RequestErrorKind kind;
  final String detail;
  final RequestFailureCause? cause;

  const RequestFailure(
    this.request,
    this.kind,
    this.detail, [
    this.cause,
    this.callId,
  ]);

  /// Whether the streaming service of the library the request named needs a
  /// sign-in first. What failed only waits for it.
  bool get needsServiceSignIn =>
      cause is RequestFailureCauseServiceSignInRequired;

  @override
  String toString() => 'RequestFailure($request, $kind: $detail)';
}

/// Waits for the reply with the sent call id. A null [timeout] delegates the
/// deadline to the hub; use it only for requests bounded there.
Future<T> awaitResponse<T>(
  String request,
  Stream<T> responses, {
  Duration? timeout = const Duration(seconds: 30),
  Stream<RequestFailedResponse>? failures,
  required int? Function(T value) responseCallId,
  required void Function(Uint64 callId) send,
}) async {
  final callId = nextCallId();
  final result = Completer<T>();
  final responseSubscription = responses.listen(
    (value) {
      if (responseCallId(value) != callId.toInt()) return;
      if (!result.isCompleted) result.complete(value);
    },
    onError: (Object error, StackTrace stack) {
      if (!result.isCompleted) result.completeError(error, stack);
    },
  );
  final failureSubscription =
      (failures ??
              RequestFailedResponse.rustSignalStream.map(
                (event) => event.message,
              ))
          .listen(
            (failure) {
              if (failure.callId == callId && !result.isCompleted) {
                result.completeError(
                  RequestFailure(
                    failure.request,
                    failure.kind,
                    failure.detail,
                    failure.cause,
                    callId.toInt(),
                  ),
                );
              }
            },
            onError: (Object error, StackTrace stack) {
              if (!result.isCompleted) result.completeError(error, stack);
            },
          );
  try {
    send(callId);
    return await (timeout == null
        ? result.future
        : result.future.timeout(timeout));
  } finally {
    unawaited(responseSubscription.cancel().catchError((Object _) {}));
    unawaited(failureSubscription.cancel().catchError((Object _) {}));
  }
}

String mediaServerFailureTitle(
  AppLocalizations s,
  MediaServerFailure failure,
) => switch (failure) {
  MediaServerFailureServerPortInUse() ||
  MediaServerFailureServerStartFailed() => s.mediaServer,
  MediaServerFailureBroadcastPortInUse() ||
  MediaServerFailureBroadcastStartFailed() => s.enableBroadcast,
  _ => s.mediaServer,
};

String mediaServerFailureMessage(
  AppLocalizations s,
  MediaServerFailure failure,
) => switch (failure) {
  MediaServerFailureServerPortInUse(:final port) => s.mediaServerPortInUse(
    port,
  ),
  MediaServerFailureServerStartFailed() => s.mediaServerStartFailed,
  MediaServerFailureBroadcastPortInUse(:final port) => s.broadcastPortInUse(
    port,
  ),
  MediaServerFailureBroadcastStartFailed() => s.broadcastStartFailed,
  _ => s.unknownError,
};

String requestFailureSummary(AppLocalizations s, RequestFailure failure) {
  return switch (failure.cause) {
    RequestFailureCauseMediaServerFailed(:final failure) =>
      mediaServerFailureMessage(s, failure),
    RequestFailureCauseLibraryTaskAlreadyRunning(:final task) =>
      '${switch (task) {
        LibraryTaskKind.scan => s.scanning,
        LibraryTaskKind.analyze => s.analyzing,
        LibraryTaskKind.deduplicate => s.deduplicating,
      }}: ${s.requestUnavailable}',
    RequestFailureCauseReconnecting(:final alias) =>
      s.remoteLibraryReconnecting(alias),
    RequestFailureCauseStorageBusy() => s.requestStorageBusy,
    RequestFailureCauseLicenseInvalid() => s.registerInvalidSubtitle,
    RequestFailureCauseLibraryRegistrationFailed(:final kind) =>
      libraryRegistryFailureMessage(s, kind),
    RequestFailureCauseRemoteOpenFailed(:final kind) =>
      remoteOpenErrorMessage(s, kind),
    RequestFailureCauseLibraryOpenFailed(:final kind) =>
      libraryRegistryFailureMessage(s, kind),
    RequestFailureCauseLibraryRecordRemovalFailed(:final kind) =>
      libraryRegistryFailureMessage(s, kind),
    RequestFailureCauseCertificateMismatch() => s.requestCertificateMismatch,
    RequestFailureCausePublicKeyMismatch() => s.requestPublicKeyMismatch,
    RequestFailureCauseRegistrationConflict() =>
      s.requestRegistrationConflict,
    RequestFailureCausePeerNeedsUpdate(:final updateSide, :final peerAlias) =>
      switch (updateSide) {
        ProtocolUpdateSide.peer =>
          peerAlias != null && peerAlias.isNotEmpty
              ? s.requestPeerNeedsUpdatePeer(peerAlias)
              : s.requestPeerNeedsUpdateOtherDevice,
        ProtocolUpdateSide.thisDevice =>
          peerAlias != null && peerAlias.isNotEmpty
              ? s.requestPeerNeedsUpdateThisDevice(peerAlias)
              : s.requestPeerNeedsUpdateThisDeviceFallback,
      },
    _ => switch (failure.kind) {
      RequestErrorKind.notFound => s.requestItemMissing,
      RequestErrorKind.invalidInput => s.requestInvalid,
      RequestErrorKind.unavailable => s.requestUnavailable,
      RequestErrorKind.permissionDenied => s.requestPermissionDenied,
      RequestErrorKind.conflict => s.requestConflict,
      RequestErrorKind.peerNeedsUpdate => s.requestPeerNeedsUpdateFallback,
      RequestErrorKind.internal => s.unknownError,
    },
  };
}

/// Returns the non-empty diagnostic detail attached to [failure], if any.
String? requestFailureDetail(RequestFailure failure) {
  final detail = failure.detail.trim();
  return detail.isEmpty ? null : detail;
}

String requestFailureMessage(AppLocalizations s, RequestFailure failure) {
  final message = requestFailureSummary(s, failure);
  final detail = requestFailureDetail(failure);
  // A generic mapping leaves the user nothing to report; keep the hub's reason.
  if (detail != null &&
      (failure.cause == null || message == s.unknownError)) {
    return '$message: $detail';
  }
  return message;
}

/// Dialog title for a [RequestFailure], reserving [AppLocalizations.unknownError]
/// for internal failures.
String requestFailureTitle(AppLocalizations s, RequestFailure failure) =>
    switch (failure.cause) {
      RequestFailureCauseMediaServerFailed(:final failure) =>
        mediaServerFailureTitle(s, failure),
      RequestFailureCauseLibraryOpenFailed() ||
      RequestFailureCauseRemoteOpenFailed() => s.unableToOpenLibrary,
      RequestFailureCauseLicenseInvalid() => s.registerInvalid,
      _ => switch (failure.kind) {
        RequestErrorKind.unavailable => s.unavailable,
        RequestErrorKind.permissionDenied => s.storagePermissionTitle,
        RequestErrorKind.notFound ||
        RequestErrorKind.invalidInput ||
        RequestErrorKind.conflict ||
        RequestErrorKind.peerNeedsUpdate => s.registerFailed,
        RequestErrorKind.internal => s.unknownError,
      },
    };

/// Show a request failure in an error dialog.
Future<void> showRequestFailureDialog(
  BuildContext context,
  RequestFailure failure,
) {
  final s = S.of(context);
  final summary = requestFailureSummary(s, failure);
  final detail = requestFailureDetail(failure);
  return showErrorDialog(
    context: context,
    title: requestFailureTitle(s, failure),
    errorMessage: summary,
    technicalDetails: detail != null && detail != summary ? detail : null,
  );
}

String requestErrorText(AppLocalizations s, Object error) =>
    error is RequestFailure ? requestFailureMessage(s, error) : 'Error: $error';
