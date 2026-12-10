import '../../../../utils/api/fetch_media_file_by_ids.dart';
import '../../../../utils/api/fetch_collection_by_ids.dart';

import '../../../../bindings/bindings.dart';

class SemanticTagSelection {
  final String? kind;
  final String term;

  const SemanticTagSelection({this.kind, required this.term});

  String get operatorName =>
      kind == null ? 'filter::tag' : 'filter::tag.$kind';

  String get key => '${kind ?? ''}:$term';

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is SemanticTagSelection &&
          kind == other.kind &&
          term == other.term;

  @override
  int get hashCode => Object.hash(kind, term);

  @override
  String toString() => '$operatorName($term)';
}

class ToneAxisRange {
  final double min;
  final double max;
  final double defaultMin;
  final double defaultMax;

  const ToneAxisRange({
    required this.min,
    required this.max,
    required this.defaultMin,
    required this.defaultMax,
  });

  const ToneAxisRange.unit({double? min, double? max})
    : min = min ?? 0.0,
      max = max ?? 1.0,
      defaultMin = 0.0,
      defaultMax = 1.0;

  const ToneAxisRange.bpm({double? min, double? max})
    : min = min ?? 40.0,
      max = max ?? 220.0,
      defaultMin = 40.0,
      defaultMax = 220.0;

  bool get hasMin => min > defaultMin + 1e-6;
  bool get hasMax => max < defaultMax - 1e-6;
  bool get isNarrowed => hasMin || hasMax;

  ToneAxisRange copyWith({double? min, double? max}) {
    return ToneAxisRange(
      min: min ?? this.min,
      max: max ?? this.max,
      defaultMin: defaultMin,
      defaultMax: defaultMax,
    );
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is ToneAxisRange &&
          (min - other.min).abs() < 1e-6 &&
          (max - other.max).abs() < 1e-6 &&
          defaultMin == other.defaultMin &&
          defaultMax == other.defaultMax;

  @override
  int get hashCode => Object.hash(min, max, defaultMin, defaultMax);
}

class ToneRangesData {
  final ToneAxisRange energy;
  final ToneAxisRange valence;
  final ToneAxisRange instrumentalness;
  final ToneAxisRange bpm;

  const ToneRangesData({
    this.energy = const ToneAxisRange.unit(),
    this.valence = const ToneAxisRange.unit(),
    this.instrumentalness = const ToneAxisRange.unit(),
    this.bpm = const ToneAxisRange.bpm(),
  });

  bool get hasActiveFilters =>
      energy.isNarrowed ||
      valence.isNarrowed ||
      instrumentalness.isNarrowed ||
      bpm.isNarrowed;

  ToneRangesData copyWith({
    ToneAxisRange? energy,
    ToneAxisRange? valence,
    ToneAxisRange? instrumentalness,
    ToneAxisRange? bpm,
  }) {
    return ToneRangesData(
      energy: energy ?? this.energy,
      valence: valence ?? this.valence,
      instrumentalness: instrumentalness ?? this.instrumentalness,
      bpm: bpm ?? this.bpm,
    );
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is ToneRangesData &&
          energy == other.energy &&
          valence == other.valence &&
          instrumentalness == other.instrumentalness &&
          bpm == other.bpm;

  @override
  int get hashCode => Object.hash(energy, valence, instrumentalness, bpm);
}

class MixEditorData {
  final String title;
  final String group;
  final List<(int, String)> artists;
  final List<(int, String)> albums;
  final List<(int, String)> genres;
  final List<(int, String)> playlists;
  final List<(int, String)> tracks;
  final int randomTracks;
  final Set<String> directories;
  final double limit;
  final PlaybackMode? mode;
  final String recommendation;
  final List<SemanticTagSelection> semanticTags;
  final ToneRangesData toneRanges;
  final String sortBy;
  final bool sortOrder;
  final bool likedOnly;

  MixEditorData({
    required this.title,
    required this.group,
    this.artists = const [],
    this.albums = const [],
    this.genres = const [],
    this.playlists = const [],
    this.tracks = const [],
    this.randomTracks = 0,
    this.directories = const {},
    required this.limit,
    required this.mode,
    required this.recommendation,
    this.semanticTags = const [],
    this.toneRanges = const ToneRangesData(),
    required this.sortBy,
    required this.sortOrder,
    required this.likedOnly,
  });

  MixEditorData copyWith({
    String? title,
    String? group,
    List<(int, String)>? artists,
    List<(int, String)>? albums,
    List<(int, String)>? genres,
    List<(int, String)>? playlists,
    List<(int, String)>? tracks,
    int? randomTracks,
    Set<String>? directories,
    double? limit,
    PlaybackMode? Function()? mode,
    String? recommendation,
    List<SemanticTagSelection>? semanticTags,
    ToneRangesData? toneRanges,
    String? sortBy,
    bool? sortOrder,
    bool? likedOnly,
  }) {
    return MixEditorData(
      title: title ?? this.title,
      group: group ?? this.group,
      artists: artists ?? this.artists,
      albums: albums ?? this.albums,
      genres: genres ?? this.genres,
      playlists: playlists ?? this.playlists,
      tracks: tracks ?? this.tracks,
      randomTracks: randomTracks ?? this.randomTracks,
      directories: directories ?? this.directories,
      limit: limit ?? this.limit,
      mode: mode == null ? this.mode : mode(),
      recommendation: recommendation ?? this.recommendation,
      semanticTags: semanticTags ?? this.semanticTags,
      toneRanges: toneRanges ?? this.toneRanges,
      sortBy: sortBy ?? this.sortBy,
      sortOrder: sortOrder ?? this.sortOrder,
      likedOnly: likedOnly ?? this.likedOnly,
    );
  }

  @override
  String toString() {
    return '''MixEditorData(
    title: $title,
    group: $group,
    artists: $artists,
    albums: $albums,
    genres: $genres,
    playlists: $playlists,
    tracks: $tracks,
    limit: $limit,
    directories: $directories,
    mode: $mode,
    recommendation: $recommendation,
    semanticTags: $semanticTags,
    toneRanges: $toneRanges,
    sortBy: $sortBy,
    sortOrder: $sortOrder,
    likedOnly: $likedOnly,
)
''';
  }
}

ToneAxisRange _applyToneBound(
  ToneAxisRange current, {
  required bool isMin,
  required double value,
}) {
  final clamped = value.clamp(current.defaultMin, current.defaultMax).toDouble();
  if (isMin) {
    final nextMin = clamped > current.max ? current.max : clamped;
    return current.copyWith(min: nextMin);
  }
  final nextMax = clamped < current.min ? current.min : clamped;
  return current.copyWith(max: nextMax);
}

MixEditorData queryToMixEditorDataSync(
  Mix mix,
  List<(String, String)> query, {
  List<(int, String)> artists = const [],
  List<(int, String)> albums = const [],
  List<(int, String)> genres = const [],
  List<(int, String)> playlists = const [],
  List<(int, String)> tracks = const [],
}) {
  int randomTracks = 0;
  Set<String> directories = {};
  double limit = 0.0;
  String recommendation = '';
  final List<SemanticTagSelection> semanticTags = [];
  var toneRanges = const ToneRangesData();
  String sortBy = 'default';
  bool sortOrder = true;
  bool likedOnly = false;

  for (var item in query) {
    final op = item.$1;
    final param = item.$2;
    switch (op) {
      case 'lib::random':
        randomTracks = int.parse(param);
        break;
      case 'lib::directory.deep':
        directories.add(param);
        break;
      case 'filter::liked':
        likedOnly = param.toLowerCase() == 'true';
        break;
      case 'pipe::limit':
        limit = double.parse(param);
        break;
      case 'pipe::recommend':
        final v = param.trim();
        recommendation = v.isEmpty ? '' : 'recommend:$v';
        break;
      case 'pipe::station':
        final slug = param.trim().toLowerCase();
        if (slug.isNotEmpty) {
          recommendation = 'station:$slug';
        }
        break;
      case 'pipe::semantic_tone':
        // Read-only compatibility fallback for legacy semantic station clauses.
        final slug = param.split(',').first.trim().toLowerCase();
        if (slug.isNotEmpty) {
          recommendation = 'station:$slug';
        }
        break;
      case 'filter::tag.mood':
        final term = param.trim().toLowerCase();
        if (term.isNotEmpty) {
          semanticTags.add(SemanticTagSelection(kind: 'mood', term: term));
        }
        break;
      case 'filter::tag.genre':
        final term = param.trim().toLowerCase();
        if (term.isNotEmpty) {
          semanticTags.add(SemanticTagSelection(kind: 'genre', term: term));
        }
        break;
      case 'filter::tag.instrument':
        final term = param.trim().toLowerCase();
        if (term.isNotEmpty) {
          semanticTags.add(
            SemanticTagSelection(kind: 'instrument', term: term),
          );
        }
        break;
      case 'filter::tag':
        final raw = param.split(',').first.trim().toLowerCase();
        if (raw.isNotEmpty) {
          final colonIdx = raw.indexOf(':');
          if (colonIdx > 0) {
            final kind = raw.substring(0, colonIdx);
            final term = raw.substring(colonIdx + 1).trim();
            if ((kind == 'mood' || kind == 'genre' || kind == 'instrument') &&
                term.isNotEmpty) {
              semanticTags.add(SemanticTagSelection(kind: kind, term: term));
              break;
            }
          }
          semanticTags.add(SemanticTagSelection(term: raw));
        }
        break;
      case 'filter::tone.energy.min':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            energy: _applyToneBound(toneRanges.energy, isMin: true, value: v),
          );
        }
        break;
      case 'filter::tone.energy.max':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            energy: _applyToneBound(toneRanges.energy, isMin: false, value: v),
          );
        }
        break;
      case 'filter::tone.valence.min':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            valence: _applyToneBound(toneRanges.valence, isMin: true, value: v),
          );
        }
        break;
      case 'filter::tone.valence.max':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            valence: _applyToneBound(
              toneRanges.valence,
              isMin: false,
              value: v,
            ),
          );
        }
        break;
      case 'filter::tone.instrumentalness.min':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            instrumentalness: _applyToneBound(
              toneRanges.instrumentalness,
              isMin: true,
              value: v,
            ),
          );
        }
        break;
      case 'filter::tone.instrumentalness.max':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            instrumentalness: _applyToneBound(
              toneRanges.instrumentalness,
              isMin: false,
              value: v,
            ),
          );
        }
        break;
      case 'filter::tone.bpm.min':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            bpm: _applyToneBound(toneRanges.bpm, isMin: true, value: v),
          );
        }
        break;
      case 'filter::tone.bpm.max':
        final v = double.tryParse(param);
        if (v != null && v.isFinite) {
          toneRanges = toneRanges.copyWith(
            bpm: _applyToneBound(toneRanges.bpm, isMin: false, value: v),
          );
        }
        break;
      case 'sort::last_modified':
      case 'sort::duration':
      case 'sort::playedthrough':
      case 'sort::skipped':
        sortBy = op.split('::')[1];
        sortOrder = param == 'true';
        break;
    }
  }

  return MixEditorData(
    title: mix.name,
    group: mix.group,
    artists: artists,
    albums: albums,
    genres: genres,
    playlists: playlists,
    tracks: tracks,
    randomTracks: randomTracks,
    directories: directories,
    limit: limit,
    mode: mix.mode,
    recommendation: recommendation,
    semanticTags: semanticTags,
    toneRanges: toneRanges,
    sortBy: sortBy,
    sortOrder: sortOrder,
    likedOnly: likedOnly,
  );
}

Future<MixEditorData> queryToMixEditorData(
  Mix mix,
  List<(String, String)> query,
) async {
  List<int> artistsId = [];
  List<int> albumsId = [];
  List<int> playlistsId = [];
  List<int> tracksId = [];
  List<int> genresId = [];

  for (var item in query) {
    switch (item.$1) {
      case 'lib::artist':
        artistsId.add(int.parse(item.$2));
        break;
      case 'lib::album':
        albumsId.add(int.parse(item.$2));
        break;
      case 'lib::genre':
        genresId.add(int.parse(item.$2));
        break;
      case 'lib::playlist':
        playlistsId.add(int.parse(item.$2));
        break;
      case 'lib::track':
        tracksId.add(int.parse(item.$2));
        break;
    }
  }

  final List<(int, String)> artists = (await fetchCollectionByIds(
    CollectionType.artist,
    artistsId,
  )).map((x) => (x.id, x.name)).toList();
  List<(int, String)> albums = (await fetchCollectionByIds(
    CollectionType.album,
    albumsId,
  )).map((x) => (x.id, x.name)).toList();
  List<(int, String)> genres = (await fetchCollectionByIds(
    CollectionType.genre,
    genresId,
  )).map((x) => (x.id, x.name)).toList();
  List<(int, String)> playlists = (await fetchCollectionByIds(
    CollectionType.playlist,
    playlistsId,
  )).map((x) => (x.id, x.name)).toList();
  List<(int, String)> tracks = (await fetchMediaFileByIds(
    tracksId,
    false,
  )).map((x) => (x.id, x.title)).toList();

  return queryToMixEditorDataSync(
    mix,
    query,
    artists: artists,
    albums: albums,
    genres: genres,
    playlists: playlists,
    tracks: tracks,
  );
}

void _emitUnitToneRange(
  List<(String, String)> query,
  String axis,
  ToneAxisRange range,
) {
  if (range.hasMin) {
    query.add(('filter::tone.$axis.min', range.min.toStringAsFixed(2)));
  }
  if (range.hasMax) {
    query.add(('filter::tone.$axis.max', range.max.toStringAsFixed(2)));
  }
}

void _emitBpmToneRange(List<(String, String)> query, ToneAxisRange range) {
  if (range.hasMin) {
    query.add(('filter::tone.bpm.min', range.min.round().toString()));
  }
  if (range.hasMax) {
    query.add(('filter::tone.bpm.max', range.max.round().toString()));
  }
}

List<(String, String)> mixEditorDataToQuery(MixEditorData data) {
  List<(String, String)> query = [];

  for (var artist in data.artists) {
    query.add(('lib::artist', artist.$1.toString()));
  }

  for (var album in data.albums) {
    query.add(('lib::album', album.$1.toString()));
  }

  for (var genre in data.genres) {
    query.add(('lib::genre', genre.$1.toString()));
  }

  for (var playlist in data.playlists) {
    query.add(('lib::playlist', playlist.$1.toString()));
  }

  for (var track in data.tracks) {
    query.add(('lib::track', track.$1.toString()));
  }

  if (data.randomTracks > 0) {
    query.add(('lib::random', data.randomTracks.toString()));
  }

  for (var directory in data.directories) {
    query.add(('lib::directory.deep', directory));
  }

  if (data.likedOnly) {
    query.add(('filter::liked', 'true'));
  }

  final seenTags = <SemanticTagSelection>{};
  for (var tag in data.semanticTags) {
    if (seenTags.add(tag)) {
      query.add((tag.operatorName, tag.term));
    }
  }

  _emitUnitToneRange(query, 'energy', data.toneRanges.energy);
  _emitUnitToneRange(query, 'valence', data.toneRanges.valence);
  _emitUnitToneRange(
    query,
    'instrumentalness',
    data.toneRanges.instrumentalness,
  );
  _emitBpmToneRange(query, data.toneRanges.bpm);

  if (data.limit > 0) {
    query.add(('pipe::limit', data.limit.round().toString()));
  }

  if (data.recommendation.startsWith('station:')) {
    final slug = data.recommendation.substring('station:'.length).trim();
    if (slug.isNotEmpty) {
      query.add(('pipe::station', slug));
    }
  } else if (data.recommendation.startsWith('recommend:')) {
    final value = data.recommendation.substring('recommend:'.length).trim();
    if (value.isNotEmpty) {
      query.add(('pipe::recommend', value));
    }
  } else if (data.recommendation != '') {
    query.add(('pipe::recommend', data.recommendation));
  }

  if (data.sortBy != 'default') {
    query.add(('sort::${data.sortBy}', data.sortOrder.toString()));
  }

  return query;
}
