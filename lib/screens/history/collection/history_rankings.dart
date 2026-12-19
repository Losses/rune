import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../utils/l10n.dart';
import '../details/history_detail_widgets.dart';
import '../history_entity_flyout.dart';
import '../history_route_parameters.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import 'history_artwork.dart';

/// A ranked entry shared by global charts and the related items on a detail
/// page. Local positions on a detail page are not global chart rankings.
class RankedHistoryEntity {
  const RankedHistoryEntity({
    required this.kind,
    required this.key,
    required this.name,
    required this.plays,
    required this.listenedMs,
    required this.rank,
    this.artist,
    this.album,
    this.coverArtUuid,
    this.delta,
    this.isNew = false,
    this.global = true,
  });

  final HistoryEntityKindSignal kind;
  final String key;
  final String name;
  final int rank;
  final int plays;
  final int listenedMs;
  final String? artist;
  final String? album;
  final String? coverArtUuid;
  final int? delta;
  final bool isNew;
  final bool global;

  /// No movement indicator is shown for an incomparable entry.
  String movement(BuildContext context, {bool spoken = false}) {
    final s = S.of(context);
    if (isNew) return s.historyNewBadge;
    final difference = delta;
    if (difference == null) return '';
    if (!spoken) return detailChange(difference);
    if (difference == 0) return s.historyUnchanged;
    final sign = difference > 0 ? s.historyUp : s.historyDown;
    return '$sign ${difference.abs()}';
  }

  /// Full spoken title and statistics, even where the visual name is elided.
  String label(BuildContext context, {bool roundedTime = false}) {
    final s = S.of(context);
    return [
      '${s.historyRank} $rank',
      name,
      ?artist,
      ?album,
      s.historyPlaysCount(plays),
      roundedTime
          ? historySpokenHours(context, listenedMs)
          : historySpokenDuration(context, listenedMs),
      movement(context, spoken: true),
    ].where((item) => item.isNotEmpty).join(', ');
  }

  /// Opens the stacked History detail route using the portable entity key.
  void open(BuildContext context) {
    showHistoryEntity(
      HistoryEntityParameter(
        kind: kind,
        key: key,
        displayName: name,
        contextNote: artist,
        coverArtUuid: coverArtUuid,
        rank: global ? rank : null,
        rankScope: global ? context.read<HistoryScopeProvider>().scope : null,
      ),
    );
  }
}

/// A responsive wall of square album art with rank numbers at the start edge.
class HistoryAlbumWall extends StatelessWidget {
  const HistoryAlbumWall({super.key, required this.entries});
  final List<RankedHistoryEntity> entries;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    return DetailGrid(
      spacing: 10,
      minWidth: 70,
      children: [
        for (final entry in entries)
          HistoryAction(
            label: entry.label(context),
            tooltip: entry.label(context),
            reveal: true,
            onPressed: () => entry.open(context),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Stack(
                  children: [
                    HistoryArtwork(
                      title: entry.name,
                      artist: entry.artist,
                      entityKey: entry.key,
                      kind: entry.kind,
                      coverArtUuid: entry.coverArtUuid,
                    ),
                    ColoredBox(
                      color: entry.rank == 1 ? m.accentFill : m.artworkCaption,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 6,
                          vertical: 4,
                        ),
                        child: Text(
                          entry.rank.toString().padLeft(2, '0'),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: m.type(
                            12,
                            weight: FontWeight.w600,
                            tabular: true,
                            color: entry.rank == 1
                                ? historyOnColor(m.accentFill)
                                : m.ink,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 5),
                Text(
                  entry.name,
                  style: m.type(12, weight: FontWeight.w600),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                LayoutBuilder(
                  builder: (context, constraints) => Wrap(
                    alignment: WrapAlignment.spaceBetween,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    spacing: 4,
                    children: [
                      Text(
                        constraints.maxWidth >= 100
                            ? s.historyPlaysCount(entry.plays)
                            : '${entry.plays}',
                        style: m.type(12, color: m.muted, tabular: true),
                      ),
                      _Movement(entry),
                    ],
                  ),
                ),
              ],
            ),
          ),
      ],
    );
  }
}

class _Movement extends StatelessWidget {
  const _Movement(this.entry);
  final RankedHistoryEntity entry;

  @override
  Widget build(BuildContext context) {
    final movement = entry.movement(context);
    if (movement.isEmpty) return const SizedBox.shrink();
    final m = HistoryMetro.of(context);
    final delta = entry.delta ?? 0;
    return Text(
      entry.isNew ? movement.toUpperCase() : movement,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: m.type(
        entry.isNew ? 10 : 12,
        weight: FontWeight.w600,
        tracking: entry.isNew ? .08 : 0,
        tabular: true,
        color: entry.isNew
            ? m.ink
            : (delta < 0
                  ? m.down
                  : delta > 0
                  ? m.accent
                  : m.muted),
      ),
    );
  }
}

/// A ranked track list with a single focus target and full label per track.
class HistoryTrackRanking extends StatelessWidget {
  const HistoryTrackRanking({super.key, required this.entries});
  final List<RankedHistoryEntity> entries;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact = constraints.maxWidth < 270 * scale;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          spacing: 4,
          children: [
            for (final (i, entry) in entries.indexed)
              HistoryEntrance(
                index: i,
                child: HistoryAction(
                  label: entry.label(context),
                  tooltip: entry.label(context),
                  onPressed: () => entry.open(context),
                  child: Padding(
                    padding: const EdgeInsets.only(top: 2, bottom: 4),
                    child: _track(context, entry, m, scale, compact),
                  ),
                ),
              ),
          ],
        );
      },
    );
  }

  Widget _track(
    BuildContext context,
    RankedHistoryEntity entry,
    HistoryMetro m,
    double scale,
    bool compact,
  ) {
    final position = Text(
      '${entry.rank}',
      style: m.type(
        compact ? 26 : 42,
        weight: FontWeight.w200,
        height: .8,
        tracking: -.02,
        tabular: true,
        color: entry.rank == 1 ? m.accent : m.muted,
      ),
    );
    final title = Text(
      entry.name,
      maxLines: compact ? 2 : 1,
      overflow: TextOverflow.ellipsis,
      style: m.type(18, height: 1.25),
    );
    final subtitle = [
      ?entry.artist,
      ?entry.album,
      if (!entry.global) historyDuration(context, entry.listenedMs),
    ].where((s) => s.isNotEmpty).join(', ');
    final sub = Text(
      subtitle,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: m.type(13, color: m.muted, height: 1.35),
    );
    if (compact) {
      return Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Wrap(
            crossAxisAlignment: WrapCrossAlignment.center,
            spacing: 6,
            children: [
              position,
              Text(
                S.of(context).historyPlaysCount(entry.plays),
                style: m.type(12, tabular: true, color: m.secondary),
              ),
              _Movement(entry),
            ],
          ),
          title,
          if (subtitle.isNotEmpty) sub,
        ],
      );
    }
    // The rank occupies both text lines. Baseline-align the play count and
    // movement with the title, leaving the lower line for artist and album.
    return Row(
      crossAxisAlignment: CrossAxisAlignment.end,
      spacing: 10,
      children: [
        SizedBox(
          width: 40 * scale,
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: AlignmentDirectional.bottomStart,
            child: position,
          ),
        ),
        Expanded(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                crossAxisAlignment: CrossAxisAlignment.baseline,
                textBaseline: TextBaseline.alphabetic,
                spacing: 10,
                children: [
                  Expanded(child: title),
                  SizedBox(
                    width: 44 * scale,
                    child: FittedBox(
                      fit: BoxFit.scaleDown,
                      alignment: AlignmentDirectional.centerEnd,
                      child: Text(
                        '${entry.plays}',
                        style: m.type(16, color: m.secondary, tabular: true),
                      ),
                    ),
                  ),
                  if (entry.global)
                    SizedBox(
                      width: 40 * scale,
                      child: Align(
                        alignment: AlignmentDirectional.centerEnd,
                        child: _Movement(entry),
                      ),
                    ),
                ],
              ),
              if (subtitle.isNotEmpty)
                Padding(
                  padding: EdgeInsetsDirectional.only(
                    top: 1,
                    end: (entry.global ? 94 : 44) * scale,
                  ),
                  child: sub,
                ),
            ],
          ),
        ),
      ],
    );
  }
}
