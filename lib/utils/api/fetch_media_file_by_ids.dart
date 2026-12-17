import 'request_failure.dart';
import 'dart:async';

import '../../widgets/track_list/utils/internal_media_file.dart';
import '../../bindings/bindings.dart';
import '../order_by_ids.dart';

Future<List<InternalMediaFile>> fetchMediaFileByIds(
  List<int> ids,
  bool bakeCoverArts,
) async {
  final request = FetchMediaFileByIdsRequest(
    ids: ids,
    bakeCoverArts: bakeCoverArts,
  );

  final response = (await awaitResponse(
    'FetchMediaFileByIdsRequest',
    FetchMediaFileByIdsResponse.rustSignalStream,
    responseCallId: (response) => response.message.callId?.toInt(),
    send: (callId) => request.copyWith(callId: () => callId).sendSignalToRust(),
  )).message;

  return orderByIds(ids, response.mediaFiles, (x) => x.id)
      .map(
        (x) => InternalMediaFile(
          id: x.id,
          libraryId: x.libraryId,
          track: x.track,
          path: x.path,
          artist: x.artist,
          album: x.album,
          title: x.title,
          duration: x.duration,
          coverArtPath: response.coverArtMap[x.id] ?? '',
          trackNumber: x.trackNumber,
          audioAvailability: x.audioAvailability,
          audioOrigin: x.audioOrigin,
        ),
      )
      .toList();
}
