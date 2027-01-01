import 'dart:math' as math;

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
import '../widgets/history_tiles.dart';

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

/// A responsive wall of square album art with rank badges and captions
/// overlaid using Rune's canonical [NamedTileCover] gradient pattern.
class HistoryAlbumWall extends StatelessWidget
    implements HistoryHorizontalExpandable {
  const HistoryAlbumWall({super.key, required this.entries});
  final List<RankedHistoryEntity> entries;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    return DetailGrid(
      spacing: 8,
      minWidth: 116,
      squareTiles: true,
      children: [
        for (final entry in entries)
          HistoryMediaTile(
            label: entry.label(context),
            tooltip: entry.label(context),
            onPressed: () => entry.open(context),
            title: entry.name,
            artist: entry.artist,
            entityKey: entry.key,
            kind: entry.kind,
            coverArtUuid: entry.coverArtUuid,
            showScrim: true,
            badge: ColoredBox(
              color: entry.rank == 1 ? m.accentFill : m.artworkCaption,
              child: Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: 6,
                  vertical: 3,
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
            captionExpanded: true,
            caption: Padding(
              padding: const EdgeInsets.all(6),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    entry.name,
                    style: theme.typography.body?.apply(
                      color: Colors.white,
                    ),
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  ),
                  const SizedBox(height: 1),
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          s.historyPlaysCount(entry.plays),
                          style: m.type(
                            11,
                            color: Colors.white.withValues(alpha: 0.78),
                            tabular: true,
                          ),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      if (entry.movement(context).isNotEmpty) ...[
                        const SizedBox(width: 4),
                        _Movement(entry, onDark: true),
                      ],
                    ],
                  ),
                ],
              ),
            ),
          ),
      ],
    );
  }
}

class _Movement extends StatelessWidget {
  const _Movement(this.entry, {this.onDark = false});
  final RankedHistoryEntity entry;
  final bool onDark;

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
            ? (onDark ? Colors.white : m.ink)
            : (delta < 0
                  ? m.down
                  : delta > 0
                  ? m.accent
                  : (onDark ? Colors.white.withValues(alpha: 0.78) : m.muted)),
      ),
    );
  }
}

/// A Metro-style ranked track row shared by Top Charts and Cosmos lists.
class HistoryTrackRow extends StatelessWidget {
  const HistoryTrackRow({
    super.key,
    required this.rank,
    required this.title,
    this.subtitle,
    this.highlighted = false,
    this.highlightColor,
    this.highlightTitle = false,
    this.disabled = false,
    this.disabledColor,
    this.decoration,
    this.compact = false,
    this.compactMeta,
    this.trailing,
    this.subtitleEndPadding = 0,
  });

  final int rank;
  final String title;
  final String? subtitle;
  final bool highlighted;
  final Color? highlightColor;
  final bool highlightTitle;
  final bool disabled;
  final Color? disabledColor;
  final TextDecoration? decoration;
  final bool compact;
  final List<Widget>? compactMeta;
  final Widget? trailing;
  final double subtitleEndPadding;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final accent = highlightColor ?? m.accent;
    final faded = disabled ? (disabledColor ?? m.faint) : null;
    final position = Text(
      '$rank',
      style: m.type(
        26,
        weight: FontWeight.w200,
        height: 1.0,
        tracking: -.02,
        tabular: true,
        color: faded ?? (highlighted ? accent : m.muted),
      ),
    );
    final titleText = Text(
      title,
      maxLines: compact ? 2 : 1,
      overflow: TextOverflow.ellipsis,
      style: m
          .type(
            18,
            height: 1.25,
            color: faded ?? (highlightTitle && highlighted ? accent : null),
          )
          .copyWith(decoration: decoration),
    );
    final hasSub = subtitle != null && subtitle!.isNotEmpty;
    final subText = hasSub
        ? Text(
            subtitle!,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: m.type(13, color: faded ?? m.muted, height: 1.35),
          )
        : null;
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
              if (compactMeta != null) ...compactMeta!,
            ],
          ),
          titleText,
          if (subText != null) subText,
        ],
      );
    }
    // Center-align the rank numeral with the two-line track content.
    return Row(
      crossAxisAlignment: CrossAxisAlignment.center,
      spacing: 10,
      children: [
        SizedBox(
          width: 40 * scale,
          child: Align(
            alignment: AlignmentDirectional.centerStart,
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
                  Expanded(child: titleText),
                  ?trailing,
                ],
              ),
              if (subText != null)
                Padding(
                  padding: EdgeInsetsDirectional.only(
                    top: 1,
                    end: subtitleEndPadding,
                  ),
                  child: subText,
                ),
            ],
          ),
        ),
      ],
    );
  }
}

/// A ranked track list with a single focus target and full label per track.
/// On horizontal panoramas with bounded height, rows split into side-by-side
/// columns instead of scrolling vertically.
class HistoryTrackRanking extends StatelessWidget
    implements HistoryHorizontalExpandable {
  const HistoryTrackRanking({super.key, required this.entries});
  final List<RankedHistoryEntity> entries;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final paneScope = HistoryPaneScope.maybeOf(context);
    final isHorizontal = (layout?.isHorizontal ?? false) && paneScope != null;
    return LayoutBuilder(
      builder: (context, constraints) {
        final columnWidth = constraints.hasBoundedWidth
            ? constraints.maxWidth
            : (paneScope?.columnWidth ?? 340);
        final compact = columnWidth < 270 * scale;
        final maxHeight = constraints.hasBoundedHeight
            ? constraints.maxHeight
            : (paneScope?.availableHeight ?? double.infinity);

        Widget buildEntry(int i, RankedHistoryEntity entry) => HistoryEntrance(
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
        );

        if (isHorizontal && maxHeight.isFinite && entries.isNotEmpty) {
          final rowPitch = (compact ? 98.0 : 56.0) * scale;
          final rows = math.max(1, ((maxHeight + 4) / rowPitch).floor());
          if (entries.length > rows) {
            return Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              spacing: 24,
              children: [
                for (var col = 0; col < entries.length; col += rows)
                  SizedBox(
                    width: columnWidth,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      mainAxisSize: MainAxisSize.min,
                      spacing: 4,
                      children: [
                        for (
                          var i = col;
                          i < math.min(col + rows, entries.length);
                          i++
                        )
                          buildEntry(i, entries[i]),
                      ],
                    ),
                  ),
              ],
            );
          }
        }

        final column = Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          spacing: 4,
          children: [
            for (final (i, entry) in entries.indexed) buildEntry(i, entry),
          ],
        );
        return constraints.hasBoundedWidth
            ? column
            : SizedBox(width: columnWidth, child: column);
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
    final subtitle = [
      ?entry.artist,
      ?entry.album,
      if (!entry.global) historyDuration(context, entry.listenedMs),
    ].where((s) => s.isNotEmpty).join(', ');
    return HistoryTrackRow(
      rank: entry.rank,
      title: entry.name,
      subtitle: subtitle,
      highlighted: entry.rank == 1,
      compact: compact,
      compactMeta: [
        Text(
          S.of(context).historyPlaysCount(entry.plays),
          style: m.type(12, tabular: true, color: m.secondary),
        ),
        _Movement(entry),
      ],
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 10,
        children: [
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
      subtitleEndPadding: (entry.global ? 94 : 44) * scale,
    );
  }
}
