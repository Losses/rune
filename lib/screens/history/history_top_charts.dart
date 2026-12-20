import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart'
    as foundation
    show defaultTargetPlatform, listEquals;

import '../../bindings/bindings.dart';
import '../../providers/router_path.dart';
import '../../utils/l10n.dart';
import 'collection/history_rankings.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// The listening period's artist cloud, album wall and ranked track list.
class HistoryTopChartsPage extends StatefulWidget {
  const HistoryTopChartsPage({super.key});

  @override
  State<HistoryTopChartsPage> createState() => _HistoryTopChartsPageState();
}

class _HistoryTopChartsPageState
    extends HistoryDetailState<HistoryTopChartsPage, HistoryTopChartsPayload> {
  HistoryEntityKindSignal? _first;

  @override
  void didChangeDependencies() {
    _first ??=
        extractHistoryRouteParameter<HistoryEntityKindSignal>(
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter,
        ) ??
        HistoryEntityKindSignal.artist;
    super.didChangeDependencies();
  }

  @override
  String get reportTitle => S.of(context).historyTopCharts;

  @override
  HistoryDeepPageKind get kind => const HistoryDeepPageKindTopCharts();

  @override
  HistoryTopChartsPayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadTopCharts).value;

  @override
  bool hasEntries(HistoryTopChartsPayload report) =>
      report.artists.isNotEmpty ||
      report.albums.isNotEmpty ||
      report.tracks.isNotEmpty;

  @override
  List<Widget> sections(BuildContext context, HistoryTopChartsPayload report) {
    final s = S.of(context);
    final compare = activeScope is! HistoryPeriodScopeAll;
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final albumSize = ((layout.detailHeight - 160) / 3).clamp(120.0, 136.0);
    final reference = Text(
      s.historyChartComparison,
      style: m.type(12, color: m.muted),
    );
    final sections = <HistoryEntityKindSignal, Widget>{};
    if (report.artists.isNotEmpty) {
      sections[HistoryEntityKindSignal.artist] = DetailPane(
        key: const ValueKey('history-artists'),
        title: s.historyArtists,
        width: 600,
        children: [
          DetailLabel(s.historyTopArtists),
          const SizedBox(height: 6),
          _ArtistCloud(
            entries: [
              for (final artist in report.artists.take(80))
                RankedHistoryEntity(
                  kind: HistoryEntityKindSignal.artist,
                  key: artist.artistKey,
                  name: artist.name,
                  plays: artist.plays,
                  listenedMs: artist.listenedMs,
                  rank: artist.rank,
                  delta: compare ? artist.rankDelta : null,
                  isNew: compare && artist.isNewEver,
                ),
            ],
          ),
        ],
      );
    }
    if (report.albums.isNotEmpty) {
      final lead = report.albums.first;
      sections[HistoryEntityKindSignal.album] = DetailPane(
        key: const ValueKey('history-albums'),
        title: s.historyAlbums,
        width: (albumSize * 3.0 + 60).clamp(420.0, 480.0),
        children: [
          DetailClaim(
            lead.artist.isEmpty
                ? '${s.historyTopAlbum}, ${lead.title}'
                : s.historyAlbumLeader(lead.title, lead.artist),
          ),
          HistoryAlbumWall(
            entries: [
              for (final album in report.albums)
                RankedHistoryEntity(
                  kind: HistoryEntityKindSignal.album,
                  key: album.albumKey,
                  name: album.title,
                  artist: album.artist,
                  coverArtUuid: album.coverArtUuid,
                  plays: album.plays,
                  listenedMs: album.listenedMs,
                  rank: album.rank,
                  delta: compare ? album.rankDelta : null,
                  isNew: compare && album.isNewEver,
                ),
            ],
          ),
          if (compare) reference,
        ],
      );
    }
    if (report.tracks.isNotEmpty) {
      final lead = report.tracks.first;
      sections[HistoryEntityKindSignal.track] = DetailPane(
        key: const ValueKey('history-tracks'),
        title: s.historyTracks,
        width: 500,
        children: [
          DetailClaim(
            lead.artist.isEmpty
                ? '${s.historyTopTrack}, ${lead.title}'
                : s.historyTrackLeader(lead.title, lead.artist),
          ),
          HistoryTrackRanking(
            entries: [
              for (final track in report.tracks)
                RankedHistoryEntity(
                  kind: HistoryEntityKindSignal.track,
                  key: track.trackKey,
                  name: track.title,
                  artist: track.artist,
                  album: track.album,
                  coverArtUuid: track.coverArtUuid,
                  plays: track.plays,
                  listenedMs: track.listenedMs,
                  rank: track.rank,
                  delta: compare ? track.rankDelta : null,
                  isNew: compare && track.isNewEver,
                ),
            ],
          ),
          if (compare) reference,
        ],
      );
    }
    return [?sections.remove(_first), ...sections.values];
  }
}

class _ArtistCloud extends StatefulWidget {
  const _ArtistCloud({required this.entries});

  final List<RankedHistoryEntity> entries;

  @override
  State<_ArtistCloud> createState() => _ArtistCloudState();
}

class _ArtistCloudState extends State<_ArtistCloud> {
  final _selected = ValueNotifier<String?>(null);
  // A report refresh can change counts and ranks without changing any name.
  // Avoid remeasuring text or solving the line breaks on those rebuilds.
  (TextStyle, TextDirection, double, double)? _lastMetrics;
  List<String> _lastNames = const [];
  List<_CloudLine> _lines = const [];

  @override
  void dispose() {
    _selected.dispose();
    super.dispose();
  }

  Widget _artist(
    BuildContext context,
    int i,
    double size, {
    bool justified = false,
  }) {
    final m = HistoryMetro.of(context);
    final entry = widget.entries[i];
    final label = entry.label(context);
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    return HistoryEntrance(
      index: i.clamp(0, 7),
      horizontal: justified,
      child: HistoryAction(
        key: ValueKey(entry.key),
        showHoverDecoration: false,
        label: label,
        tooltip: label,
        onPressed: () => entry.open(context),
        onFocusChange: (focus) {
          if (focus) _selected.value = entry.key;
        },
        onHover: (hover) {
          if (hover) _selected.value = entry.key;
        },
        child: ValueListenableBuilder<String?>(
          valueListenable: _selected,
          builder: (context, current, _) {
            final activeKey =
                current != null && widget.entries.any((e) => e.key == current)
                ? current
                : widget.entries.firstOrNull?.key;
            return AnimatedDefaultTextStyle(
              duration: Duration(milliseconds: reduced ? 0 : 120),
              style: m.type(
                size,
                weight: FontWeight.w700,
                tracking: -.025,
                height: 1.04,
                color: entry.key == activeKey
                    ? m.accent
                    : i.isOdd
                    ? m.muted
                    : m.ink,
              ),
              child: justified
                  ? FittedBox(
                      fit: BoxFit.scaleDown,
                      alignment: AlignmentDirectional.centerStart,
                      child: Text(entry.name, maxLines: 1),
                    )
                  : Text(
                      entry.name,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    ),
            );
          },
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final width = constraints.maxWidth;
        final pointer = switch (foundation.defaultTargetPlatform) {
          TargetPlatform.macOS ||
          TargetPlatform.linux ||
          TargetPlatform.windows => true,
          _ => false,
        };
        if (pointer &&
            layout.isHorizontal &&
            width > 300 &&
            scaler.scale(20) <= 20 &&
            !MediaQuery.accessibleNavigationOf(context) &&
            !m.highContrast) {
          final names = [for (final entry in widget.entries) entry.name];
          final style = m.type(100, weight: FontWeight.w700, tracking: -.025);
          final direction = Directionality.of(context);
          final height = math.min(width, layout.detailHeight - 160);
          final metrics = (style, direction, width, height);
          if (metrics != _lastMetrics ||
              !foundation.listEquals(names, _lastNames)) {
            _lastMetrics = metrics;
            _lastNames = names;
            _lines = _breakArtistLines(
              names: names,
              style: style,
              direction: direction,
              width: width,
              height: height,
            );
          }
          if (_lines.isNotEmpty) {
            return Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final line in _lines)
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      for (final (j, w) in line.widths.indexed)
                        SizedBox(
                          width: w,
                          height: _lineHeight(line.size),
                          child: _artist(
                            context,
                            line.start + j,
                            line.size,
                            justified: true,
                          ),
                        ),
                    ],
                  ),
              ],
            );
          }
        }
        // A rare long name, enlarged text or the narrow reading order may
        // have no full-width solution. Keep every artist reachable.
        final small = width < 190 || historyDetailStrip(context);
        final factor = (width / 520).clamp(.5, 1.0);
        return Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 9,
          children: [
            for (final (i, entry) in widget.entries.indexed)
              _artist(
                context,
                i,
                (_displaySize(entry.rank) * factor).clamp(16, small ? 23 : 76),
              ),
          ],
        );
      },
    );
  }

  double _displaySize(int rank) => switch (rank) {
    1 => 76,
    <= 3 => 58,
    <= 5 => 48,
    <= 8 => 40,
    <= 11 => 33,
    <= 15 => 27,
    <= 20 => 22,
    _ => 18,
  };
}

typedef _CloudLine = ({int start, double size, List<double> widths});

// Keep the varying type sizes while reserving the full hit area during line
// breaking. A tight SizedBox in the row would otherwise override HistoryAction.
double _lineHeight(double size) => math.max(historyActionExtent, size * 1.04);

class _LineBreak {
  const _LineBreak(this.cost, this.start, this.end, this.size, this.previous);

  final double cost;
  final int start;
  final int end;
  final double size;
  final _LineBreak? previous;
}

/// Fit the artist names into justified lines. The prototype searches for
/// smooth steps in font size at 2px height intervals. Store only reachable
/// heights for the current line so a short library needs little memory.
List<_CloudLine> _breakArtistLines({
  required Iterable<String> names,
  required TextStyle style,
  required TextDirection direction,
  required double width,
  required double height,
}) {
  final painter = TextPainter(textDirection: direction, maxLines: 1);
  final widths = <double>[];
  try {
    for (final name in names) {
      painter.text = TextSpan(text: name, style: style);
      painter.layout();
      widths.add(math.max(1, painter.width));
    }
  } finally {
    painter.dispose();
  }
  final bins = (height / 2).floor();
  final ends = List.generate(widths.length, (_) => <Map<int, _LineBreak>>[]);
  for (var end = 0; end < widths.length; end++) {
    var full = 0.0;
    for (var start = end; start >= 0; start--) {
      final count = end - start + 1;
      if (count * historyActionExtent > width) break;
      full += widths[start] + (start == end ? 0 : 26);
      final size = width * .985 * 100 / full;
      if (size < 11) break;
      if (size > 132) continue;
      final rowHeight = (_lineHeight(size) / 2).ceil();
      if (rowHeight > bins) continue;
      final row = <int, _LineBreak>{};
      if (start == 0) {
        row[rowHeight] = _LineBreak(0, start, end, size, null);
      } else {
        for (final prior in ends[start - 1]) {
          final last = prior.values.first.size;
          if (last < size * .91) continue;
          final ratio = math.log(last / size);
          final penalty = ratio < 0 ? .05 + 6 * ratio * ratio : ratio * ratio;
          for (final previous in prior.entries) {
            final h = previous.key + rowHeight;
            if (h > bins) continue;
            final cost = previous.value.cost + penalty;
            if (cost < (row[h]?.cost ?? double.infinity)) {
              row[h] = _LineBreak(cost, start, end, size, previous.value);
            }
          }
        }
      }
      if (row.isNotEmpty) ends[end].add(row);
    }
  }
  if (ends.isEmpty || ends.last.isEmpty) return const [];
  final results = ends.last.expand((r) => r.entries);
  final highest = results.map((e) => e.key).reduce(math.max);
  final best = results
      .where((e) => e.key >= (highest * .97).floor())
      .map((e) => e.value)
      .reduce((a, b) => a.cost <= b.cost ? a : b);
  final lines = <_CloudLine>[];
  for (_LineBreak? line = best; line != null; line = line.previous) {
    final count = line.end - line.start + 1;
    // A short name can use more space than its measured width. Reserve one
    // target per name first, then divide the remaining width between the
    // longer names. Only the chosen lines need these adjustments.
    final extra = [
      for (var i = line.start; i <= line.end; i++)
        math.max(
          0.0,
          widths[i] * line.size / 100 +
              width * .015 / count -
              historyActionExtent,
        ),
    ];
    final remaining = width - count * historyActionExtent;
    final needed = extra.reduce((a, b) => a + b);
    final factor = needed > remaining ? remaining / needed : 1.0;
    lines.add((
      start: line.start,
      size: line.size,
      widths: [for (final w in extra) historyActionExtent + w * factor],
    ));
  }
  return lines.reversed.toList(growable: false);
}
