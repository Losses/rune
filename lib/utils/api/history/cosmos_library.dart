import '../../../bindings/bindings.dart';
import '../../../widgets/track_list/utils/internal_media_file.dart';
import '../fetch_media_file_by_ids.dart';
import '../fetch_playlist_occurrences.dart';
import '../get_all_playlists.dart';
import '../request_failure.dart';
import 'history_api.dart';
import 'history_artwork.dart';

/// Node-local data used by Cosmos. The native library chooses the compatible
/// projection version for the local pipeline. No audio or artwork is fetched.
class CosmosLibrary {
  const CosmosLibrary();

  /// Load the interactive map or its bounded, read-only overview sample.
  Future<CosmosInitResponse> map(
    HistoryPeriodScope scope,
    String today,
    int lens, {
    bool previewOnly = false,
  }) => fetchCosmosInit(
    scope: scope,
    todayLocalDate: today,
    pipelineSha256: '@local',
    projectionVersion: 1,
    taxonomyVersion: 1,
    lensId: lens,
    previewOnly: previewOnly,
  );

  /// Resolve only the visible track labels in a single request.
  Future<List<InternalMediaFile>> tracks(List<int> ids) =>
      fetchMediaFileByIds(ids, false);

  /// Look up stable track keys for an entity, a session, or a day's history.
  Future<Map<String, int>> resolve(Iterable<String> keys) async {
    final rows = await fetchHistoryArtwork([
      for (final key in keys.toSet())
        HistoryEntityRefSignal(kind: HistoryEntityKindSignal.track, key: key),
    ], bakeCovers: false);
    return {
      for (final row in rows)
        if (row.fileId case final fileId?) row.entity.key: fileId,
    };
  }

  /// Rank up to seven neighbors against this recording's eight local traits.
  Future<List<int>> nearby(
    int seedFileId,
    List<CosmosSteerWeight> weights,
  ) async {
    final result = await awaitResponse(
      'CosmosNearbyRequest',
      CosmosNearbyResponse.rustSignalStream,
      responseCallId: (event) => event.message.callId?.toInt(),
      send: (callId) => CosmosNearbyRequest(
        seedFileId: seedFileId,
        weights: weights,
        callId: callId,
      ).sendSignalToRust(),
    );
    return result.message.fileIds;
  }

  /// Lists playlists in the current catalog.
  Future<List<Playlist>> playlists() => getAllPlaylists();

  /// Fetch a single page in occurrence order, preserving repeated tracks.
  Future<PlaylistOccurrencePage> occurrences(
    int playlistId,
    PlaylistOccurrenceCursor? cursor,
  ) => fetchPlaylistOccurrences(playlistId, cursor, 128, bakeCoverArts: false);

  /// Load monthly play-weighted centers in the active lens.
  Future<List<CosmosMonthlyStop>> months(
    HistoryPeriodScope scope,
    String today,
    int lens,
  ) async {
    final result = await awaitResponse(
      'CosmosMonthlyJourneyRequest',
      CosmosMonthlyJourneyResponse.rustSignalStream,
      responseCallId: (event) => event.message.callId?.toInt(),
      send: (callId) => CosmosMonthlyJourneyRequest(
        scope: scope,
        todayLocalDate: today,
        lensId: lens,
        callId: callId,
      ).sendSignalToRust(),
    );
    return result.message.stops;
  }

  /// The period's longest recorded listening sessions.
  Future<List<HistorySessionSummary>> sessions(
    HistoryPeriodScope scope,
    String today,
  ) async {
    final response = await fetchHistoryDeepPage(
      scope,
      const HistoryDeepPageKindActivity(),
      todayLocalDate: today,
    );
    return (response.payload as HistoryDeepPagePayloadActivity)
        .value
        .longestSessions;
  }

  /// One chronological listening journey, requested by a calendar deep link.
  Future<List<String>> day(
    HistoryPeriodScope scope,
    String today,
    String date,
  ) async {
    final response = await fetchHistoryDeepPage(
      scope,
      HistoryDeepPageKindCalendar(selectedDate: date),
      todayLocalDate: today,
    );
    final day =
        (response.payload as HistoryDeepPagePayloadCalendar).value.selectedDay;
    final events = [...?day?.events]
      ..sort((a, b) {
        final left = DateTime.tryParse(a.startedAt);
        final right = DateTime.tryParse(b.startedAt);
        if (left != null && right != null) {
          return left.compareTo(right);
        }
        return a.startedAt.compareTo(b.startedAt);
      });
    return [for (final event in events) event.trackKey];
  }
}
