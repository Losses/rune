import 'package:flutter_test/flutter_test.dart';

import '../bindings/bindings.dart';
import '../utils/api/operate_playback_with_mix_query.dart';
import '../utils/query_list.dart';

void main() {
  LoadResolvedItemsRequest build(PlaybackMode? mode) =>
      loadResolvedItemsRequest(
        items: const [],
        startIndex: 0,
        operateMode: PlaylistOperateMode.replace,
        expectedRevision: null,
        playbackMode: mode,
      );

  test('sources describe the action, not arbitrary query parameters', () {
    const replace = PlaylistOperateMode.replace;
    const album = QueryList([
      ('lib::album', '17'),
      ('sort::track_number', 'true'),
    ]);
    const playlist = QueryList([('lib::playlist', '4')]);
    const saved = QueryList.savedMix([('lib::album', '17')]);
    expect(playbackSourceFor(album, replace), HistoryPlaySourceContext.album);
    expect(
      playbackSourceFor(playlist, replace),
      HistoryPlaySourceContext.playlist,
    );
    expect(playbackSourceFor(saved, replace), HistoryPlaySourceContext.mix);
    expect(
      playbackSourceFor(
        const QueryList([('lib::album', '17'), ('pipe::recommend', '-1')]),
        replace,
      ),
      HistoryPlaySourceContext.mix,
    );
    expect(
      playbackSourceFor(const QueryList(), PlaylistOperateMode.playNext),
      HistoryPlaySourceContext.queue,
    );
    expect(playbackSourceFor(const QueryList(), replace), isNull);
    expect(
      playbackSourceFor(
        const QueryList([('lib::album', '1'), ('lib::album', '2')]),
        replace,
      ),
      isNull,
    );
  });

  test('explicit sources survive local routing and stay out of casts', () {
    const album = QueryList([('lib::album', '17')]);
    const replace = PlaylistOperateMode.replace;
    const source = HistoryPlaySourceContext.cosmos;
    expect(playbackSourceFor(album, replace, source: source), source);
    for (final attach in [true, false]) {
      final cast = CastTarget(fingerprint: 'renderer', attach: attach);
      expect(playbackSourceFor(album, replace, castTo: cast), isNull);
      expect(
        playbackSourceFor(album, replace, castTo: cast, source: source),
        isNull,
      );
    }
  });

  test('a local source survives IPC without altering the inner load', () {
    final plain = build(PlaybackMode.shuffle);
    final local = LoadWithOriginRequest(
      load: plain,
      origin: const PlaybackOriginSignal(context: 'cosmos'),
      callId: Uint64.parse('73'),
    );
    final decoded = LoadWithOriginRequest.bincodeDeserialize(
      local.bincodeSerialize(),
    );
    expect(decoded.origin.context, 'cosmos');
    expect(decoded.origin.entityUuid, isNull);
    expect(decoded.callId?.toInt(), 73);
    expect(decoded.load.bincodeSerialize(), plain.bincodeSerialize());
  });

  test('a load that keeps the playback mode carries no mode', () {
    final request = build(null);
    expect(request.playbackMode, isNull);
    expect(request.play, LoadPlay.auto);
    final decoded = LoadResolvedItemsRequest.bincodeDeserialize(
      request.bincodeSerialize(),
    );
    expect(decoded.playbackMode, isNull);
  });

  test('a load that names a playback mode carries that mode', () {
    for (final mode in PlaybackMode.values) {
      final decoded = LoadResolvedItemsRequest.bincodeDeserialize(
        build(mode).bincodeSerialize(),
      );
      expect(decoded.playbackMode, mode);
    }
  });
}
