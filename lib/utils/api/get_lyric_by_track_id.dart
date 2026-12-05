import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../playing_item.dart';
import '../rune_log.dart';
import 'request_failure.dart';

/// How long the UI waits for Rust to answer a lyrics request. Leaves room
/// beyond LRCLIB's two-step lookup budget (`/api/get` 5 s + `/api/search` 5 s)
/// when track metadata is already cached locally.
const lyricLookupTimeout = Duration(seconds: 15);

Future<List<LyricContentLine>> getLyricByTrackId(PlayingItem? item) {
  return _getLyricByTrackId(
    item,
    resolveItemRef: (item) async => (await playingItemRefs([item])).single,
    responses: GetLyricByTrackIdResponse.rustSignalStream,
    sendRequest: (request) => request.sendSignalToRust(),
  );
}

/// Testable entry point for [getLyricByTrackId] that accepts injected signal
/// streams and a custom [timeout].
@visibleForTesting
Future<List<LyricContentLine>> getLyricByTrackIdWithStreams(
  PlayingItem? item, {
  required Future<PlayingItemRef> Function(PlayingItem item) resolveItemRef,
  required Stream<RustSignalPack<GetLyricByTrackIdResponse>> responses,
  required Stream<RequestFailedResponse> failures,
  required void Function(GetLyricByTrackIdRequest request) sendRequest,
  Duration timeout = lyricLookupTimeout,
}) => _getLyricByTrackId(
  item,
  resolveItemRef: resolveItemRef,
  responses: responses,
  failures: failures,
  sendRequest: sendRequest,
  timeout: timeout,
);

Future<List<LyricContentLine>> _getLyricByTrackId(
  PlayingItem? item, {
  required Future<PlayingItemRef> Function(PlayingItem item) resolveItemRef,
  required Stream<RustSignalPack<GetLyricByTrackIdResponse>> responses,
  Stream<RequestFailedResponse>? failures,
  required void Function(GetLyricByTrackIdRequest request) sendRequest,
  Duration timeout = lyricLookupTimeout,
}) async {
  if (item == null) return [];
  final itemRef = await resolveItemRef(item);
  try {
    final response = await awaitResponse(
      'GetLyricByTrackIdRequest',
      responses.where(
        (event) => PlayingItem.fromRequest(event.message.item) == item,
      ),
      timeout: timeout,
      failures: failures,
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) =>
          sendRequest(GetLyricByTrackIdRequest(item: itemRef, callId: callId)),
    );
    return response.message.lines;
  } on TimeoutException {
    final waited = timeout.inMilliseconds % 1000 == 0
        ? '${timeout.inSeconds}s'
        : '${timeout.inMilliseconds}ms';
    warn$('GetLyricByTrackIdRequest timed out after $waited');
    return [];
  } on RequestFailure catch (failure) {
    if (failure.kind == RequestErrorKind.notFound ||
        failure.kind == RequestErrorKind.unavailable) {
      return [];
    }
    rethrow;
  }
}
