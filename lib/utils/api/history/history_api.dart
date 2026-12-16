import 'dart:async';

import '../../../bindings/bindings.dart';
import '../request_failure.dart';

const Duration _defaultHistoryTimeout = Duration(seconds: 30);
const Duration _defaultHistoryWriteTimeout = Duration(seconds: 15);

/// Fetches the available years, date bounds, and total play count for the
/// playback history jump list.
Future<HistoryJumpListResponse> fetchHistoryJumpList({
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryJumpListRequest',
    HistoryJumpListResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryJumpListRequest(callId: callId).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches the fast core overview metrics and top charts for [scope].
Future<HistoryOverviewCoreResponse> fetchHistoryOverviewCore(
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryOverviewCoreRequest',
    HistoryOverviewCoreResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryOverviewCoreRequest(
      scope: scope,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches the secondary lazy-loaded overview breakdowns for [scope].
Future<HistoryOverviewLazyResponse> fetchHistoryOverviewLazy(
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryOverviewLazyRequest',
    HistoryOverviewLazyResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryOverviewLazyRequest(
      scope: scope,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches a deep-page payload for [page] within [scope].
Future<HistoryDeepPageResponse> fetchHistoryDeepPage(
  HistoryPeriodScope scope,
  HistoryDeepPageKind page, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryDeepPageRequest',
    HistoryDeepPageResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryDeepPageRequest(
      scope: scope,
      page: page,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches the chronological day-by-day history timeline for [year] (or the
/// most recent year with activity when [year] is omitted).
Future<HistoryTimelineResponse> fetchHistoryTimeline({
  int? year,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryTimelineRequest',
    HistoryTimelineResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) =>
        HistoryTimelineRequest(year: year, callId: callId).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches detailed flyout statistics for [entity] within [scope].
Future<HistoryEntityFlyoutResponse> fetchHistoryEntityFlyout(
  HistoryEntityRefSignal entity,
  HistoryPeriodScope scope, {
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryEntityFlyoutRequest',
    HistoryEntityFlyoutResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryEntityFlyoutRequest(
      entity: entity,
      scope: scope,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches the packed Cosmos starfield coordinates and play-count overlays for
/// [scope] and the requested projection/lens parameters.
Future<CosmosInitResponse> fetchCosmosInit({
  required HistoryPeriodScope scope,
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  required int lensId,
  String? todayLocalDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  RangeError.checkValueInInterval(lensId, 0, 255, 'lensId');
  final response = await awaitResponse(
    'CosmosInitRequest',
    CosmosInitResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => CosmosInitRequest(
      scope: scope,
      pipelineSha256: pipelineSha256,
      projectionVersion: projectionVersion,
      taxonomyVersion: taxonomyVersion,
      lensId: lensId,
      todayLocalDate: todayLocalDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches detailed metadata, top atoms, and nearest neighbors for a single
/// Cosmos node identified by [fileId].
Future<CosmosNodeDetailResponse> fetchCosmosNodeDetail({
  required int fileId,
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'CosmosNodeDetailRequest',
    CosmosNodeDetailResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => CosmosNodeDetailRequest(
      fileId: fileId,
      pipelineSha256: pipelineSha256,
      projectionVersion: projectionVersion,
      taxonomyVersion: taxonomyVersion,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches ranked Cosmos steering results matching [weights], capped at [limit].
Future<CosmosSteerResponse> fetchCosmosSteer({
  required String pipelineSha256,
  required int projectionVersion,
  required int taxonomyVersion,
  required List<CosmosSteerWeight> weights,
  required int limit,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  if (limit < 0) {
    throw RangeError.value(limit, 'limit');
  }
  final response = await awaitResponse(
    'CosmosSteerRequest',
    CosmosSteerResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => CosmosSteerRequest(
      pipelineSha256: pipelineSha256,
      projectionVersion: projectionVersion,
      taxonomyVersion: taxonomyVersion,
      weights: weights,
      limit: limit,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Fetches playback history database and rollup diagnostics.
Future<HistoryDiagnosticsResponse> fetchHistoryDiagnostics({
  Duration timeout = _defaultHistoryTimeout,
}) async {
  final response = await awaitResponse(
    'HistoryDiagnosticsRequest',
    HistoryDiagnosticsResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) =>
        HistoryDiagnosticsRequest(callId: callId).sendSignalToRust(),
  );
  return response.message;
}

/// Updates the active playback history recording policy (normal or incognito).
Future<SetRecordingPolicyResponse> setHistoryRecordingPolicy(
  HistoryRecordingPolicy policy, {
  Duration timeout = _defaultHistoryWriteTimeout,
}) async {
  final response = await awaitResponse(
    'SetRecordingPolicyRequest',
    SetRecordingPolicyResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => SetRecordingPolicyRequest(
      policy: policy,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}

/// Deletes a single playback history event by [eventUuid] or a range of events
/// bounded by [startDate] and [endDate].
Future<HistoryDeleteEventResponse> deleteHistoryEvents({
  String? eventUuid,
  String? startDate,
  String? endDate,
  Duration timeout = _defaultHistoryTimeout,
}) async {
  if (eventUuid == null && (startDate == null || endDate == null)) {
    throw ArgumentError(
      'Either eventUuid or both startDate and endDate must be provided.',
    );
  }
  final response = await awaitResponse(
    'HistoryDeleteEventRequest',
    HistoryDeleteEventResponse.rustSignalStream,
    timeout: timeout,
    responseCallId: (event) => event.message.callId?.toInt(),
    send: (callId) => HistoryDeleteEventRequest(
      eventUuid: eventUuid,
      startDate: startDate,
      endDate: endDate,
      callId: callId,
    ).sendSignalToRust(),
  );
  return response.message;
}
