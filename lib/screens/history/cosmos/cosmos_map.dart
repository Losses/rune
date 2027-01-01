import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/foundation.dart';

import '../../../bindings/bindings.dart';

/// Lens IDs are part of the map's versioned coordinate blob.
enum CosmosLens { semantic, instruments, mood, time }

/// The order is shared with Rune's local Semantic Tone projection.
enum CosmosTrait {
  ambient,
  piano,
  synth,
  strings,
  melancholic,
  loFi,
  acoustic,
  epic,
}

/// A coordinate in the library projection. Monthly stops can lie between tracks.
typedef CosmosPosition = ({double x, double y, double z});

/// The complete, compact star index. We retain the original little-endian
/// 20-byte records so even very large libraries need no per-track Dart objects.
class CosmosMap {
  CosmosMap._(
    this._bytes,
    this.brightest,
    this.analyzed,
    this.worlds,
    this.sample,
    this._grid,
  );

  static const _stride = 20;
  static const _maxDots = 8192;

  /// The sector order mirrors sector_id_to_u8 in the database.
  static const worldIds = [
    'acoustic',
    'electronic',
    'ambient',
    'energetic',
    'melancholic',
    'eclectic',
  ];

  /// Checks the wire format and computes projection-dependent anchors once,
  /// away from the UI isolate for large libraries.
  static Future<CosmosMap> fromSignal(CosmosInitResponse response) {
    if (response.totalTracks > _maxDots) {
      return compute(decode, response, debugLabel: 'Cosmos map');
    }
    return Future.value(decode(response));
  }

  /// Parses a sorted packed index from the native history query.
  static CosmosMap decode(
    CosmosInitResponse response, {
    bool interactive = true,
  }) {
    final bytes = response.packedSoa20b;
    final total = bytes.length ~/ _stride;
    if (bytes.length % _stride != 0 ||
        total > response.totalTracks ||
        (interactive && total != response.totalTracks)) {
      throw const FormatException('Incomplete Cosmos map');
    }
    final data = ByteData.sublistView(
      bytes is Uint8List ? bytes : Uint8List.fromList(bytes),
    );
    final sums = List.generate(worldIds.length, (_) => Float64List(4));
    var brightest = 0;
    var analyzed = 0;
    var previous = 0;
    final grid = interactive && total > _maxDots ? _NearbyGrid(total) : null;
    // Separate reservoirs keep infrequently played stars visible in a large
    // library. Keyboard and screen-reader traversal use the full index.
    final played = <int>[];
    final unplayed = <int>[];
    final random = math.Random(42);
    var lit = 0;
    for (var i = 0; i < total; i++) {
      final offset = i * _stride;
      final id = data.getUint32(offset, Endian.little);
      if (id <= previous) throw const FormatException('Invalid Cosmos ID');
      previous = id;
      if (id == response.brightestFileId) brightest = i;
      final sector = data.getUint8(offset + 16);
      final classified =
          data.getUint8(offset + 17) & 2 == 0 && sector < worldIds.length;
      if (classified) {
        analyzed++;
        sums[sector][3]++;
      }
      for (var d = 0; d < 3; d++) {
        final v = data.getFloat32(offset + 4 + d * 4, Endian.little);
        if (!v.isFinite) {
          throw const FormatException('Invalid Cosmos coordinate');
        }
        if (classified) sums[sector][d] += v;
      }
      if (grid != null) {
        grid.add(i, _metricPoint(data, i, classified), classified);
      }
      final isLit = data.getUint16(offset + 18, Endian.little) > 0;
      if (isLit) lit++;
      final dots = isLit ? played : unplayed;
      if (dots.length < _maxDots) {
        dots.add(i);
      } else {
        final replace = random.nextInt(isLit ? lit : i + 1 - lit);
        if (replace < _maxDots) dots[replace] = i;
      }
    }
    final anchors = <String, CosmosPosition>{
      for (var i = 0; i < sums.length; i++)
        if (sums[i][3] > 0)
          worldIds[i]: (
            x: sums[i][0] / sums[i][3],
            y: sums[i][1] / sums[i][3],
            z: sums[i][2] / sums[i][3],
          ),
    };
    // When just one group is large, spend any unused budget on it.
    final n = math.min(
      played.length,
      math.max(_maxDots ~/ 2, _maxDots - unplayed.length),
    );
    if (total > _maxDots) {
      if (played.length > n) played.shuffle(random);
      if (unplayed.length > _maxDots - n) unplayed.shuffle(random);
    }
    final sample = Uint32List.fromList([
      ...unplayed.take(_maxDots - n),
      ...played.take(n),
    ]);
    return CosmosMap._(data, brightest, analyzed, anchors, sample, grid);
  }

  final ByteData _bytes;
  final _NearbyGrid? _grid;
  final int brightest;
  final int analyzed;
  final Map<String, CosmosPosition> worlds;
  final Uint32List sample;

  /// Number of tracks, including those not played in this period.
  int get length => _bytes.lengthInBytes ~/ _stride;

  /// Catalog row ID at [index].
  int id(int index) => _bytes.getUint32(index * _stride, Endian.little);

  /// Projection coordinates at [index].
  CosmosPosition position(int index) => (
    x: _bytes.getFloat32(index * _stride + 4, Endian.little),
    y: _bytes.getFloat32(index * _stride + 8, Endian.little),
    z: _bytes.getFloat32(index * _stride + 12, Endian.little),
  );

  /// A null sector denotes the independent listening-only projection.
  String? world(int index) {
    final offset = index * _stride;
    final sector = _bytes.getUint8(offset + 16);
    return _bytes.getUint8(offset + 17) & 2 == 0 && sector < worldIds.length
        ? worldIds[sector]
        : null;
  }

  /// Number of plays represented by this star, saturated at the wire limit.
  int plays(int index) => _bytes.getUint16(index * _stride + 18, Endian.little);

  /// Binary search keeps lookup memory constant even for a multi-million-row
  /// library. A missing or deleted file is never mapped to another recording.
  int? indexOf(int fileId) {
    var lo = 0;
    var hi = length;
    while (lo < hi) {
      final mid = (lo + hi) >>> 1;
      if (id(mid) < fileId) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    return lo < length && id(lo) == fileId ? lo : null;
  }

  // In the listening-only layer the angle separates coincident points,
  // and is not a musical property. Compare radius and average duration.
  static CosmosPosition _metricPoint(ByteData data, int index, bool analyzed) {
    final offset = index * _stride;
    final x = data.getFloat32(offset + 4, Endian.little);
    final y = data.getFloat32(offset + 8, Endian.little);
    final z = data.getFloat32(offset + 12, Endian.little);
    if (analyzed) return (x: x, y: y, z: z);
    final radius = math.sqrt(x * x + z * z);
    return (x: (radius * 100000).round() / 100000, y: y, z: 0);
  }

  /// Fallback for listening-only recordings and nodes without analyzed
  /// neighbors. The native ranking is independent of the visible lens.
  List<int> nearby(int index) {
    const limit = 7;
    final classified = world(index) != null;
    final focus = _metricPoint(_bytes, index, classified);
    final distances = List.filled(limit, double.infinity);
    final best = List.filled(limit, -1);
    void visit(int i) {
      if (i == index) return;
      final hasWorld = world(i) != null;
      if (hasWorld != classified) return;
      final point = _metricPoint(_bytes, i, hasWorld);
      final dx = point.x - focus.x;
      final dy = point.y - focus.y;
      final dz = point.z - focus.z;
      final distance = dx * dx + dy * dy + dz * dz;
      bool before(int j) =>
          distance < distances[j] || distance == distances[j] && i < best[j];
      if (!before(limit - 1)) return;
      var j = limit - 1;
      while (j > 0 && before(j - 1)) {
        distances[j] = distances[j - 1];
        best[j] = best[j - 1];
        j--;
      }
      distances[j] = distance;
      best[j] = i;
    }

    if (_grid case final grid?) {
      grid.search(focus, classified, visit, () => distances.last);
    } else {
      for (var i = 0; i < length; i++) {
        visit(i);
      }
    }
    return best.takeWhile((i) => i >= 0).toList(growable: false);
  }
}

/// A compact two-axis spatial index for larger libraries. Entries in a cell
/// form an intrusive list of row offsets. Expanding rings stop only once their
/// lower bound exceeds the worst candidate, so results stay exact in 3D.
class _NearbyGrid {
  _NearbyGrid(int count) : _next = Uint32List(count);

  static const _cells = 32;
  static const _scale = _cells / 3.0;
  static const _layer = _cells * _cells;
  final _head = Uint32List(_layer * 2);
  final Uint32List _next;

  int _cell(double value) =>
      ((value + 1.5) * _scale).floor().clamp(0, _cells - 1);

  void add(int index, CosmosPosition p, bool classified) {
    final bucket = (classified ? _layer : 0) + _cell(p.y) * _cells + _cell(p.x);
    _next[index] = _head[bucket];
    _head[bucket] = index + 1;
  }

  void search(
    CosmosPosition p,
    bool classified,
    void Function(int) visit,
    double Function() worst,
  ) {
    final x = _cell(p.x);
    final y = _cell(p.y);
    final base = classified ? _layer : 0;
    void scan(int col, int row) {
      if (col < 0 || row < 0 || col >= _cells || row >= _cells) return;
      var entry = _head[base + _cells * row + col];
      while (entry != 0) {
        visit(entry - 1);
        entry = _next[entry - 1];
      }
    }

    scan(x, y);
    for (var r = 1; r < _cells; r++) {
      final min = (r - 1) / _scale;
      if (min * min > worst()) break;
      for (var i = -r; i <= r; i++) {
        scan(x + i, y - r);
        scan(x + i, y + r);
        if (i.abs() < r) {
          scan(x - r, y + i);
          scan(x + r, y + i);
        }
      }
    }
  }
}

/// A mapped occurrence. Playlist and session stops can repeat a track.
class CosmosStop {
  const CosmosStop(this.fileId, {this.month});

  final int fileId;
  final CosmosMonthlyStop? month;

  /// True when this stop has measured audio coordinates in [map] and can be
  /// plotted or selected on the 3D journey curve.
  bool isAnalyzed(CosmosMap map) {
    final m = month;
    if (m != null) {
      return m.x.isFinite &&
          m.y.isFinite &&
          m.z.isFinite &&
          map.indexOf(fileId) != null;
    }
    final mapIndex = map.indexOf(fileId);
    return mapIndex != null && map.world(mapIndex) != null;
  }
}
