import 'request_failure.dart';
import '../../bindings/bindings.dart';

const _timeout = Duration(seconds: 15);

/// Reads whether this device may look up lyrics online when a track has none of
/// its own.
Future<bool> getOnlineLyrics() async {
  final response = await awaitResponse(
    'GetOnlineLyricsRequest',
    GetOnlineLyricsResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => GetOnlineLyricsRequest(callId: callId).sendSignalToRust(),
  );
  return response.message.enabled;
}

/// Allows or stops looking up lyrics at an online lyrics database on this
/// device.
Future<void> setOnlineLyrics(bool enabled) async {
  await awaitResponse(
    'SetOnlineLyricsRequest',
    SetOnlineLyricsResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SetOnlineLyricsRequest(
      enabled: enabled,
      clearCache: false,
      callId: callId,
    ).sendSignalToRust(),
  );
}

/// Turns off online lyrics and deletes the kept consent and cache on disk, as
/// part of a factory reset.
Future<void> resetOnlineLyrics() async {
  await awaitResponse(
    'SetOnlineLyricsRequest',
    SetOnlineLyricsResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => SetOnlineLyricsRequest(
      enabled: false,
      clearCache: true,
      callId: callId,
    ).sendSignalToRust(),
  );
}
