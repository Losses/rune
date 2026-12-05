import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../utils/api/get_lyric_by_track_id.dart';
import '../../utils/playing_item.dart';

void main() {
  const secretTrackId = 'catalog-secret-track-id';
  const item = PlayingItem.subsonicTrack(
    libraryId: 'library-1',
    trackId: secretTrackId,
  );
  const itemRef = PlayingItemRefLibraryTrack(
    libraryId: 'library-1',
    track: secretTrackId,
  );

  test('default lyric lookup timeout exceeds the two-step Rust budget', () {
    expect(lyricLookupTimeout, const Duration(seconds: 15));
  });

  test('returns lyric lines when a matching response arrives', () async {
    final responses =
        StreamController<RustSignalPack<GetLyricByTrackIdResponse>>.broadcast();
    final failures = StreamController<RequestFailedResponse>.broadcast();
    addTearDown(responses.close);
    addTearDown(failures.close);
    final sent = <GetLyricByTrackIdRequest>[];
    final line = LyricContentLine(
      startTime: 1000,
      endTime: 3000,
      sections: [
        LyricContentLineSection(startTime: 1000, endTime: 3000, content: 'one'),
      ],
    );

    final pending = getLyricByTrackIdWithStreams(
      item,
      resolveItemRef: (_) async => itemRef,
      responses: responses.stream,
      failures: failures.stream,
      sendRequest: sent.add,
    );
    await Future<void>.delayed(Duration.zero);

    responses.add(
      RustSignalPack(
        GetLyricByTrackIdResponse(
          item: itemRef,
          lines: [line],
          callId: sent.single.callId,
        ),
        Uint8List(0),
      ),
    );

    final lines = await pending;
    expect(lines, hasLength(1));
    expect(lines.single.sections.single.content, 'one');
  });

  test(
    'logs a secret-free warning and returns empty lines on timeout',
    () async {
      final responses =
          StreamController<
            RustSignalPack<GetLyricByTrackIdResponse>
          >.broadcast();
      final failures = StreamController<RequestFailedResponse>.broadcast();
      final logged = <String>[];
      final previous = debugPrint;
      debugPrint = (message, {wrapWidth}) {
        if (message != null) logged.add(message);
      };

      try {
        final lines = await getLyricByTrackIdWithStreams(
          item,
          resolveItemRef: (_) async => itemRef,
          responses: responses.stream,
          failures: failures.stream,
          sendRequest: (_) {},
          timeout: const Duration(milliseconds: 20),
        );
        expect(lines, isEmpty);
      } finally {
        debugPrint = previous;
        await responses.close();
        await failures.close();
      }

      expect(logged, hasLength(1));
      expect(logged.single, contains('WARN'));
      expect(logged.single, contains('GetLyricByTrackIdRequest timed out'));
      expect(logged.single, contains('20ms'));
      expect(logged.single, isNot(contains(secretTrackId)));
      expect(logged.single, isNot(contains('library-1')));
    },
  );
}
