import 'package:intl/intl.dart';

import 'ensure_node_initialized.dart';
import 'request_failure.dart';
import '../../bindings/bindings.dart';

const _timeout = Duration(seconds: 15);

/// Current device-wide online lyrics setting and disk cache usage.
class OnlineLyricsStatus {
  const OnlineLyricsStatus({
    required this.enabled,
    this.cachedTracks = 0,
    this.cacheEntries = 0,
    this.cacheSizeBytes = 0,
    this.cacheGeneration = 0,
  });

  final bool enabled;
  final int cachedTracks;
  final int cacheEntries;
  final int cacheSizeBytes;
  final int cacheGeneration;

  bool get hasCachedData => cacheEntries > 0 || cacheSizeBytes > 0;

  OnlineLyricsStatus copyWith({
    bool? enabled,
    int? cachedTracks,
    int? cacheEntries,
    int? cacheSizeBytes,
    int? cacheGeneration,
  }) {
    return OnlineLyricsStatus(
      enabled: enabled ?? this.enabled,
      cachedTracks: cachedTracks ?? this.cachedTracks,
      cacheEntries: cacheEntries ?? this.cacheEntries,
      cacheSizeBytes: cacheSizeBytes ?? this.cacheSizeBytes,
      cacheGeneration: cacheGeneration ?? this.cacheGeneration,
    );
  }

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        other is OnlineLyricsStatus &&
            runtimeType == other.runtimeType &&
            enabled == other.enabled &&
            cachedTracks == other.cachedTracks &&
            cacheEntries == other.cacheEntries &&
            cacheSizeBytes == other.cacheSizeBytes &&
            cacheGeneration == other.cacheGeneration;
  }

  @override
  int get hashCode => Object.hash(
    enabled,
    cachedTracks,
    cacheEntries,
    cacheSizeBytes,
    cacheGeneration,
  );
}

String _resolveNumberFormatLocale(String? rawLocale) {
  if (rawLocale == null || rawLocale.trim().isEmpty) return 'en';
  final normalized = rawLocale.trim().replaceAll('-', '_');
  if (NumberFormat.localeExists(normalized)) return normalized;
  final parts = normalized.split('_');
  if (parts.length >= 2) {
    final twoPart = '${parts[0]}_${parts[1]}';
    if (NumberFormat.localeExists(twoPart)) return twoPart;
  }
  if (NumberFormat.localeExists(parts[0])) return parts[0];
  return 'en';
}

/// Formats a byte count into a short human-readable cache size string using a
/// locale-aware decimal separator when [locale] is supplied.
String formatOnlineLyricsCacheSize(int bytes, {String? locale}) {
  if (bytes <= 0) return '0 B';
  if (bytes < 1024) return '$bytes B';
  String formatOneDecimal(double value) {
    if (locale == null) return value.toStringAsFixed(1);
    final resolved = _resolveNumberFormatLocale(locale);
    try {
      return NumberFormat('0.0', resolved).format(value);
    } catch (_) {
      return value.toStringAsFixed(1);
    }
  }

  final kb = bytes / 1024;
  if (kb < 10) return '${formatOneDecimal(kb)} KB';
  if (kb < 1024) return '${kb.round()} KB';
  final mb = kb / 1024;
  if (mb < 100) return '${formatOneDecimal(mb)} MB';
  return '${mb.round()} MB';
}

/// Reads whether this device may look up lyrics online and the current disk
/// cache usage.
Future<OnlineLyricsStatus> getOnlineLyricsStatus() async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'GetOnlineLyricsRequest',
    GetOnlineLyricsResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => GetOnlineLyricsRequest(callId: callId).sendSignalToRust(),
  );
  final message = response.message;
  return OnlineLyricsStatus(
    enabled: message.enabled,
    cachedTracks: message.cachedTracks.toInt(),
    cacheEntries: message.cacheEntries.toInt(),
    cacheSizeBytes: message.cacheSizeBytes.toInt(),
  );
}

/// Reads whether this device may look up lyrics online when a track has none of
/// its own.
Future<bool> getOnlineLyrics() async {
  return (await getOnlineLyricsStatus()).enabled;
}

/// Allows or stops looking up lyrics at an online lyrics database on this
/// device.
Future<void> setOnlineLyrics(bool enabled) async {
  await ensureNodeInitialized();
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

/// Clears cached online lyrics on this device while keeping the user's opt-in
/// preference, returning the remaining cache usage.
Future<OnlineLyricsStatus> clearOnlineLyricsCache() async {
  await ensureNodeInitialized();
  final response = await awaitResponse(
    'ClearOnlineLyricsCacheRequest',
    ClearOnlineLyricsCacheResponse.rustSignalStream,
    timeout: _timeout,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) =>
        ClearOnlineLyricsCacheRequest(callId: callId).sendSignalToRust(),
  );
  final message = response.message;
  return OnlineLyricsStatus(
    enabled: message.enabled,
    cachedTracks: message.cachedTracks.toInt(),
    cacheEntries: message.cacheEntries.toInt(),
    cacheSizeBytes: message.cacheSizeBytes.toInt(),
  );
}

/// Turns off online lyrics and deletes the kept consent and cache on disk, as
/// part of a factory reset.
Future<void> resetOnlineLyrics() async {
  await ensureNodeInitialized();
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
