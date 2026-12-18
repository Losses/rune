import 'dart:math' as math;

import '../../../bindings/bindings.dart';
import '../request_failure.dart';

/// Maximum number of references in a single native artwork batch.
const historyArtworkBatchSize = 128;

/// Resolves a batch of portable entity references or known cover UUIDs in
/// the active library. The returned paths have the same form as CoverArt.
Future<HistoryArtworkResponse> fetchHistoryArtworkBatch({
  required List<HistoryEntityRefSignal> entities,
  required List<String> coverArtUuids,
  bool bakeCovers = true,
}) async {
  final result = await awaitResponse(
    'HistoryArtworkRequest',
    HistoryArtworkResponse.rustSignalStream,
    responseCallId: (signal) => signal.message.callId?.toInt(),
    send: (callId) => HistoryArtworkRequest(
      entities: entities,
      coverArtUuids: coverArtUuids,
      bakeCovers: bakeCovers,
      callId: callId,
    ).sendSignalToRust(),
  );
  return result.message;
}

/// Resolves catalog entities in request order, including deleted tracks with
/// no file ID. Set [bakeCovers] to false for file ID lookups without image IO.
Future<List<HistoryArtworkItem>> fetchHistoryArtwork(
  List<HistoryEntityRefSignal> entities, {
  bool bakeCovers = true,
}) async {
  final items = <HistoryArtworkItem>[];
  for (var i = 0; i < entities.length; i += historyArtworkBatchSize) {
    final response = await fetchHistoryArtworkBatch(
      entities: entities.sublist(
        i,
        math.min(entities.length, i + historyArtworkBatchSize),
      ),
      coverArtUuids: const [],
      bakeCovers: bakeCovers,
    );
    items.addAll(response.items);
  }
  return items;
}
