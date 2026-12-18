import 'dart:async';

import 'package:rinf/rinf.dart';

import '../../../bindings/bindings.dart';
import '../request_failure.dart';

const Duration _defaultHistoryTimeout = Duration(seconds: 30);
const Duration _defaultHistoryControlTimeout = Duration(seconds: 15);

Future<TRes> _callHistory<TRes>(
  String requestName,
  Stream<RustSignalPack<TRes>> responses, {
  required Duration timeout,
  required Uint64? Function(TRes message) callIdOf,
  required void Function(Uint64 callId) send,
}) async {
  final response = await awaitResponse<RustSignalPack<TRes>>(
    requestName,
    responses,
    timeout: timeout,
    responseCallId: (event) => callIdOf(event.message)?.toInt(),
    send: send,
  );
  return response.message;
}

/// Fetches the available years, date bounds, and total play count for the
/// playback history jump list.
Future<HistoryJumpListResponse> fetchHistoryJumpList({
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryJumpListRequest',
  HistoryJumpListResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => HistoryJumpListRequest(
    callId: callId,
    todayLocalDate: todayLocalDate,
  ).sendSignalToRust(),
);

/// Fetches the fast core overview metrics and top charts for [scope].
Future<HistoryOverviewCoreResponse> fetchHistoryOverviewCore(
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryOverviewCoreRequest',
  HistoryOverviewCoreResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => HistoryOverviewCoreRequest(
    scope: scope,
    todayLocalDate: todayLocalDate,
    callId: callId,
  ).sendSignalToRust(),
);

/// Fetches the secondary lazy-loaded overview breakdowns for [scope].
Future<HistoryOverviewLazyResponse> fetchHistoryOverviewLazy(
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryOverviewLazyRequest',
  HistoryOverviewLazyResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => HistoryOverviewLazyRequest(
    scope: scope,
    todayLocalDate: todayLocalDate,
    callId: callId,
  ).sendSignalToRust(),
);

/// Fetches a deep-page payload for [page] within [scope].
Future<HistoryDeepPageResponse> fetchHistoryDeepPage(
  HistoryPeriodScope scope,
  HistoryDeepPageKind page, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryDeepPageRequest',
  HistoryDeepPageResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => HistoryDeepPageRequest(
    scope: scope,
    page: page,
    todayLocalDate: todayLocalDate,
    callId: callId,
  ).sendSignalToRust(),
);

/// Fetches the chronological day-by-day history timeline for [year] (or the
/// most recent year with activity when [year] is omitted).
Future<HistoryTimelineResponse> fetchHistoryTimeline({
  int? year,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryTimelineRequest',
  HistoryTimelineResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) =>
      HistoryTimelineRequest(year: year, callId: callId).sendSignalToRust(),
);

/// Fetches detailed flyout statistics for [entity] within [scope].
Future<HistoryEntityFlyoutResponse> fetchHistoryEntityFlyout(
  HistoryEntityRefSignal entity,
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryEntityFlyoutRequest',
  HistoryEntityFlyoutResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => HistoryEntityFlyoutRequest(
    entity: entity,
    scope: scope,
    todayLocalDate: todayLocalDate,
    callId: callId,
  ).sendSignalToRust(),
);

/// Fetches the packed Cosmos starfield coordinates and play-count overlays for
/// [scope] and the requested projection/lens parameters. With [previewOnly]
/// the local semantic lens returns sampled positions with full map counts.
Future<CosmosInitResponse> fetchCosmosInit({
  required HistoryPeriodScope scope,
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  required int lensId,
  bool previewOnly = false,
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) {
  RangeError.checkValueInInterval(lensId, 0, 255, 'lensId');
  return _callHistory(
    'CosmosInitRequest',
    CosmosInitResponse.rustSignalStream,
    timeout: timeout,
    callIdOf: (message) => message.callId,
    send: (callId) => CosmosInitRequest(
      scope: scope,
      pipelineSha256: pipelineSha256,
      projectionVersion: projectionVersion,
      taxonomyVersion: taxonomyVersion,
      lensId: lensId,
      previewOnly: previewOnly,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
}

/// Fetches detailed metadata, top atoms, and nearest neighbors for a single
/// Cosmos node identified by [fileId].
Future<CosmosNodeDetailResponse> fetchCosmosNodeDetail({
  required int fileId,
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'CosmosNodeDetailRequest',
  CosmosNodeDetailResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => CosmosNodeDetailRequest(
    fileId: fileId,
    pipelineSha256: pipelineSha256,
    projectionVersion: projectionVersion,
    taxonomyVersion: taxonomyVersion,
    callId: callId,
  ).sendSignalToRust(),
);

/// Fetches ranked Cosmos steering results matching [weights], capped at [limit].
Future<CosmosSteerResponse> fetchCosmosSteer({
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  required List<CosmosSteerWeight> weights,
  required int limit,
  Duration timeout = _defaultHistoryTimeout,
}) {
  if (limit < 0) {
    throw RangeError.value(limit, 'limit');
  }
  return _callHistory(
    'CosmosSteerRequest',
    CosmosSteerResponse.rustSignalStream,
    timeout: timeout,
    callIdOf: (message) => message.callId,
    send: (callId) => CosmosSteerRequest(
      pipelineSha256: pipelineSha256,
      projectionVersion: projectionVersion,
      taxonomyVersion: taxonomyVersion,
      weights: weights,
      limit: limit,
      callId: callId,
    ).sendSignalToRust(),
  );
}

/// Fetches playback history database and rollup diagnostics.
Future<HistoryDiagnosticsResponse> fetchHistoryDiagnostics({
  Duration timeout = _defaultHistoryTimeout,
}) => _callHistory(
  'HistoryDiagnosticsRequest',
  HistoryDiagnosticsResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) =>
      HistoryDiagnosticsRequest(callId: callId).sendSignalToRust(),
);

/// Updates the active playback history recording policy (normal or incognito).
Future<SetRecordingPolicyResponse> setHistoryRecordingPolicy(
  HistoryRecordingPolicy policy, {
  Duration timeout = _defaultHistoryControlTimeout,
}) => _callHistory(
  'SetRecordingPolicyRequest',
  SetRecordingPolicyResponse.rustSignalStream,
  timeout: timeout,
  callIdOf: (message) => message.callId,
  send: (callId) => SetRecordingPolicyRequest(
    policy: policy,
    callId: callId,
  ).sendSignalToRust(),
);

/// Deletes a single playback history event by [eventUuid] or a range of events
/// bounded by [startDate] and [endDate].
Future<HistoryDeleteEventResponse> deleteHistoryEvents({
  String? eventUuid,
  String? startDate,
  String? endDate,
  Duration timeout = _defaultHistoryTimeout,
}) {
  if (eventUuid == null && (startDate == null || endDate == null)) {
    throw ArgumentError(
      'Either eventUuid or both startDate and endDate must be provided.',
    );
  }
  return _callHistory(
    'HistoryDeleteEventRequest',
    HistoryDeleteEventResponse.rustSignalStream,
    timeout: timeout,
    callIdOf: (message) => message.callId,
    send: (callId) => HistoryDeleteEventRequest(
      eventUuid: eventUuid,
      startDate: startDate,
      endDate: endDate,
      callId: callId,
    ).sendSignalToRust(),
  );
}
