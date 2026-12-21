import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/request_capabilities.dart';
import '../../../utils/api/history/history_artwork.dart';
import '../../../widgets/tile/cover_art.dart';
import 'history_sleeve.dart';

typedef _Reference = ({HistoryEntityKindSignal? kind, String key});

/// Deduplicates artwork on a per-library basis. Only futures for paths are
/// cached here. Image bytes and decoded pixels use Flutter's image cache.
class HistoryArtworkCache {
  /// A cache is valid for just one open library generation.
  HistoryArtworkCache(this.generation, {this.fetch = fetchHistoryArtworkBatch});

  /// Generation of the open library when this cache was created.
  final int generation;

  /// Resolves references in one round trip.
  final Future<HistoryArtworkResponse> Function({
    required List<HistoryEntityRefSignal> entities,
    required List<String> coverArtUuids,
  })
  fetch;

  static const _capacity = 512;
  final _paths = <_Reference, Future<String?>>{};
  final _pending = <_Reference, Completer<String?>>{};

  /// Requests an artwork UUID if [kind] is omitted, otherwise an entity.
  Future<String?> resolve(String key, {HistoryEntityKindSignal? kind}) {
    final reference = (kind: kind, key: key);
    final hit = _paths.remove(reference);
    if (hit != null) return _paths[reference] = hit;
    final pending = _pending[reference];
    if (pending != null) return pending.future;
    final request = Completer<String?>();
    _paths[reference] = request.future;
    if (_paths.length > _capacity) _paths.remove(_paths.keys.first);
    if (_pending.isEmpty) scheduleMicrotask(_flush);
    _pending[reference] = request;
    return request.future;
  }

  Future<void> _flush() async {
    final batch = Map.of(_pending);
    _pending.clear();
    final entries = batch.entries.toList(growable: false);
    for (var i = 0; i < entries.length; i += historyArtworkBatchSize) {
      final chunk = entries.skip(i).take(historyArtworkBatchSize);
      try {
        final response = await fetch(
          entities: [
            for (final entry in chunk)
              if (entry.key.kind case final kind?)
                HistoryEntityRefSignal(kind: kind, key: entry.key.key),
          ],
          coverArtUuids: [
            for (final entry in chunk)
              if (entry.key.kind == null) entry.key.key,
          ],
        );
        final paths = {
          for (final item in response.items)
            (kind: item.entity.kind, key: item.entity.key): item.path,
        };
        for (final entry in chunk) {
          entry.value.complete(
            entry.key.kind == null
                ? response.coverPaths[entry.key.key]
                : paths[entry.key],
          );
        }
      } catch (_) {
        // Artwork is optional. Preserve Rune's generated cover on failure
        // and allow a later visit to retry a transient lookup error.
        for (final entry in chunk) {
          _paths.remove(entry.key);
          entry.value.complete(null);
        }
      }
    }
  }
}

final _caches = Expando<HistoryArtworkCache>();

/// A decorative square sleeve with deterministic History artwork for deleted,
/// remote-only and unillustrated tracks. Enclosing controls provide semantics.
class HistoryArtwork extends StatelessWidget {
  /// Prefers the recorded [coverArtUuid], otherwise resolves [kind] and
  /// [entityKey]. The parent must bound one side or provide a finite [size].
  const HistoryArtwork({
    super.key,
    required this.title,
    this.artist,
    this.album,
    this.coverArtUuid,
    this.entityKey,
    this.kind,
    this.size,
  });

  final String title;
  final String? artist;
  final String? album;
  final String? coverArtUuid;
  final String? entityKey;
  final HistoryEntityKindSignal? kind;
  final double? size;

  @override
  Widget build(BuildContext context) {
    final (scope, generation) = context
        .select<HistoryScopeProvider?, (HistoryScopeProvider?, int)>(
          (provider) => (provider, provider?.libraryGeneration ?? 0),
        );
    final uuid = coverArtUuid?.trim();
    final hasUuid = uuid != null && uuid.isNotEmpty;
    final key = hasUuid ? uuid : entityKey;
    Future<String?>? path;
    if (scope != null &&
        key != null &&
        key.isNotEmpty &&
        (hasUuid || (kind != null && !key.contains(':'))) &&
        libraryRequestAvailable(
          context,
          (s) => s.historyArtworkRequest,
          listen: true,
        )) {
      var cache = _caches[scope];
      if (cache == null || cache.generation != generation) {
        cache = _caches[scope] = HistoryArtworkCache(generation);
      }
      path = cache.resolve(key, kind: hasUuid ? null : kind);
    }
    return ExcludeSemantics(
      child: SizedBox.square(
        dimension: size,
        child: AspectRatio(
          aspectRatio: 1,
          child: LayoutBuilder(
            builder: (context, constraints) {
              final side = constraints.biggest.shortestSide;
              if (side < 1) return const SizedBox.shrink();
              final seed = kind == HistoryEntityKindSignal.artist
                  ? '${title}artist'
                  : '${album ?? title}album';
              Widget sleeve(String? path) => path == null || path.isEmpty
                  ? CustomPaint(
                      painter: HistorySleeve(seed),
                      size: Size.square(side),
                    )
                  : CoverArt(
                      path: path,
                      hint: (title, artist ?? title, title),
                      size: side,
                      hash: title.hashCode,
                    );
              if (path == null) return sleeve(null);
              return FutureBuilder<String?>(
                key: ValueKey(path),
                future: path,
                builder: (context, snapshot) => sleeve(snapshot.data),
              );
            },
          ),
        ),
      ),
    );
  }
}
