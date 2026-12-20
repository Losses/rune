import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/l10n.dart';
import '../collection/history_artwork.dart';
import '../history_entity_flyout.dart';
import '../history_route_parameters.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';

/// Dayparts follow the boundaries reported by the player, including the
/// separate late-night interval. Unknown future names remain visible.
String historyDaypartName(BuildContext context, HistoryDaypartSummary part) {
  final s = S.of(context);
  return switch (part.name.toLowerCase()) {
    'late night' => s.historyLateNight,
    'morning' => s.historyMorning,
    'afternoon' => s.historyAfternoon,
    'evening' => s.historyEvening,
    'night' => s.historyNight,
    _ => part.name,
  };
}

/// Localized playback source for the log and source breakdown.
String historySourceName(
  BuildContext context,
  HistoryPlaySourceContext source,
) {
  final s = S.of(context);
  return switch (source) {
    HistoryPlaySourceContext.album => s.historySourceAlbum,
    HistoryPlaySourceContext.playlist => s.historySourcePlaylist,
    HistoryPlaySourceContext.mix => s.historySourceMix,
    HistoryPlaySourceContext.cosmos => s.historyCosmos,
    HistoryPlaySourceContext.search => s.search,
    HistoryPlaySourceContext.queue => s.queue,
    HistoryPlaySourceContext.unknown => s.historySourceUnknown,
  };
}

/// Localized result of one play.
String historyOutcomeName(BuildContext context, HistoryPlayOutcome outcome) {
  final s = S.of(context);
  return switch (outcome) {
    HistoryPlayOutcome.playedThrough => s.historyPlayedThrough,
    HistoryPlayOutcome.skipped => s.historySkipped,
    HistoryPlayOutcome.partial => s.historyPartial,
  };
}

/// Full or abbreviated calendar date without a time-zone conversion.
String historyDetailDate(
  BuildContext context,
  String date, {
  bool short = false,
}) {
  final parsed = parseCalendarDateUtc(date);
  if (parsed == null) return date;
  final locale = verifiedHistoryDateLocale(context);
  return (short ? DateFormat.MMMd(locale) : DateFormat.yMMMEd(locale)).format(
    parsed,
  );
}

/// Short strips need the first reading beside its name, above the fold.
bool historyDetailStrip(BuildContext context) =>
    MediaQuery.sizeOf(context).height <= 180;

/// Display shares follow the integer labels on the reports. Descriptions
/// and readouts can still use the precise value from the query.
String detailPercent(double value) =>
    value.isFinite ? '${value.round()}%' : '—';

/// Signed values use a true minus and an explicit unchanged state.
String detailChange(num value) {
  if (!value.isFinite) return '—';
  final rounded = value.round();
  if (rounded == 0) return '±0';
  return rounded > 0 ? '+$rounded' : '−${-rounded}';
}

/// Metric and chart sizes use the space left by navigation and the player.
/// Narrow screens have no fixed pane height and follow one reading order.
extension HistoryDetailMetrics on HistoryStageLayoutScope {
  bool get compactDetail => isHorizontal ? compact : paneWidth < 420;

  double get detailHeight => isHorizontal
      ? math.max(
          0,
          (availableHeight.isFinite ? availableHeight : viewportHeight) - 32,
        )
      : 660;

  double get chartHeight => (detailHeight - 340).clamp(90, 470);

  double get heroSize => compactDetail ? 56 : 72;
}

/// Shared report section with a vertical heading on a panorama.
class DetailPane extends StatelessWidget {
  const DetailPane({
    super.key,
    required this.title,
    required this.children,
    this.width = 420,
    this.spacing = 10,
    this.summary,
  });

  final String title;
  final double width;
  final double spacing;
  final List<Widget> children;
  final HistoryFigure? summary;

  @override
  Widget build(BuildContext context) {
    final layout = HistoryStageLayoutScope.of(context);
    final strip = historyDetailStrip(context);
    if (!layout.isHorizontal && (strip || layout.paneWidth < 155)) {
      final m = HistoryMetro.of(context);
      final compact = strip && layout.paneWidth >= 180 ? summary : null;
      final heading = Text(
        title,
        style: m.type(
          19,
          weight: FontWeight.w600,
          height: 1.08,
          color: m.secondary,
        ),
      );
      return Padding(
        padding: const EdgeInsets.only(bottom: 18),
        child: HistoryRawPane(
          spacing: 8,
          children: [
            if (compact == null) ...[
              Semantics(header: true, child: heading),
              ?summary,
            ] else ...[
              Semantics(
                header: true,
                liveRegion: true,
                label: [title, compact.label, compact.value].join(', '),
                excludeSemantics: true,
                child: Row(
                  children: [
                    Expanded(
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          heading,
                          Text(
                            compact.label,
                            style: m.type(12, color: m.muted),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: FittedBox(
                        alignment: AlignmentDirectional.centerEnd,
                        fit: BoxFit.scaleDown,
                        child: Text(
                          compact.value,
                          style: m.type(
                            42,
                            weight: FontWeight.w200,
                            height: 1.1,
                            tracking: -.03,
                            tabular: true,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
              if (compact.detail case final detail?)
                Text(
                  detail,
                  style: m.type(13, weight: FontWeight.w600, color: m.accent),
                ),
            ],
            ...children,
          ],
        ),
      );
    }
    return HistoryStageSection(
      title: title,
      width: width,
      child: HistoryRawPane(
        spacing: spacing,
        children: [
          if (summary case final figure?)
            DetailHeadline(
              value: figure.value,
              label: figure.label,
              detail: figure.detail,
            ),
          ...children,
        ],
      ),
    );
  }
}

/// Caption marking a group of related figures or controls.
class DetailLabel extends StatelessWidget {
  const DetailLabel(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Semantics(
      header: true,
      child: Text(
        text.toUpperCase(),
        semanticsLabel: text,
        style: m.type(
          12,
          color: m.muted,
          weight: FontWeight.w600,
          tracking: .1,
          height: 20 / 12,
        ),
      ),
    );
  }
}

/// The sentence above a chart shares the prototype's measure and leading.
class DetailClaim extends StatelessWidget {
  const DetailClaim(this.text, {super.key, this.top = true});

  final String text;
  final bool top;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final compact = HistoryStageLayoutScope.of(context).compactDetail;
    return Align(
      alignment: AlignmentDirectional.topStart,
      child: Container(
        constraints: const BoxConstraints(maxWidth: 380),
        margin: EdgeInsets.only(top: top && !compact ? 10 : 0, bottom: 20),
        child: Text(
          text,
          style: m.type(
            compact ? 17 : 20,
            weight: FontWeight.w300,
            color: m.secondary,
            height: 1.35,
          ),
        ),
      ),
    );
  }
}

/// One large tabular value, optionally headed by its unit.
class DetailHeadline extends StatelessWidget {
  const DetailHeadline({
    super.key,
    required this.value,
    required this.label,
    this.spokenValue,
    this.showLabel = true,
    this.detail,
  });

  final String value;
  final String label;
  final String? spokenValue;
  final String? detail;
  final bool showLabel;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    return Semantics(
      label: [label, spokenValue ?? value, ?detail].join(', '),
      liveRegion: true,
      excludeSemantics: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (showLabel) DetailLabel(label),
          const SizedBox(height: 5),
          FittedBox(
            fit: BoxFit.scaleDown,
            alignment: AlignmentDirectional.centerStart,
            child: Text(
              value,
              maxLines: 1,
              style: m.type(
                layout.heroSize,
                height: 1,
                weight: FontWeight.w200,
                tracking: -.03,
                tabular: true,
              ),
            ),
          ),
          if (detail != null)
            Padding(
              padding: EdgeInsets.only(top: layout.compactDetail ? 5 : 10),
              child: DetailDelta(detail!),
            ),
        ],
      ),
    );
  }
}

/// A named figure such as the leading album or sound world.
class DetailName extends StatelessWidget {
  const DetailName(this.name, {super.key});

  final String name;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    final size = layout.compactDetail
        ? (layout.paneWidth / 5.4).clamp(17.0, 34.0)
        : 42.0;
    return Text(
      name,
      maxLines: layout.paneWidth < 180 ? 4 : 3,
      overflow: TextOverflow.ellipsis,
      style: m.type(
        size,
        weight: FontWeight.w300,
        tracking: -.02,
        height: 1.05,
      ),
    );
  }
}

/// A change against the previous period, with a separate spoken reference.
class DetailDelta extends StatelessWidget {
  const DetailDelta(
    this.value, {
    super.key,
    this.reference,
    this.spoken,
    this.negative = false,
    this.neutral = false,
    this.spacing = 10,
    this.height = 1.4,
    this.mutedReference = false,
  });

  factory DetailDelta.points(
    BuildContext context,
    double now,
    double prior,
    String period, {
    double spacing = 16,
    double height = 1.333,
    bool mutedReference = true,
  }) {
    final s = S.of(context);
    final change = now - prior;
    final rounded = change.round();
    return DetailDelta(
      s.historyPointsDelta(detailChange(change), rounded.abs()),
      reference: s.historyPreviousShare(detailPercent(prior), period),
      negative: rounded < 0,
      neutral: rounded == 0,
      spacing: spacing,
      height: height,
      mutedReference: mutedReference,
    );
  }

  final String value;
  final String? reference;
  final String? spoken;
  final bool negative;
  final bool neutral;
  final double spacing;
  final double height;
  final bool mutedReference;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final content = Wrap(
      spacing: spacing,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        Text(
          value,
          style: m.type(
            15,
            color: neutral || value.startsWith('±')
                ? m.secondary
                : negative
                ? m.down
                : m.accent,
            weight: FontWeight.w600,
            height: height,
            tabular: true,
          ),
        ),
        if (reference != null)
          Text(
            reference!,
            style: m.type(12, color: mutedReference ? m.muted : m.secondary),
          ),
      ],
    );
    if (spoken != null || (reference != null && mutedReference)) {
      return Semantics(
        label: spoken ?? '$value, $reference',
        excludeSemantics: true,
        child: content,
      );
    }
    return content;
  }
}

/// A flexible row of tiles whose text can grow vertically. On horizontal
/// panoramas with bounded height, tiles wrap into additional columns to the
/// right (Settings-style) instead of scrolling vertically.
class DetailGrid extends StatelessWidget implements HistoryHorizontalExpandable {
  const DetailGrid({
    super.key,
    required this.children,
    this.minWidth = 110,
    this.maxColumns = 3,
    this.spacing = 12,
    this.squareTiles = false,
  });

  final List<Widget> children;
  final int maxColumns;
  final double minWidth;
  final double spacing;
  final bool squareTiles;

  @override
  Widget build(BuildContext context) {
    if (children.isEmpty) return const SizedBox.shrink();
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final min = scale * minWidth;
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final paneScope = HistoryPaneScope.maybeOf(context);
    final isHorizontal = (layout?.isHorizontal ?? false) && paneScope != null;
    return LayoutBuilder(
      builder: (context, constraints) {
        final available = constraints.hasBoundedWidth
            ? constraints.maxWidth
            : (paneScope?.columnWidth ?? 340);
        final columns = ((available + spacing) / (min + spacing)).floor().clamp(
          1,
          math.min(maxColumns, children.length),
        );
        final width = (available - (columns - 1) * spacing) / columns;
        final maxHeight = constraints.hasBoundedHeight
            ? constraints.maxHeight
            : (paneScope?.availableHeight ?? double.infinity);

        if (isHorizontal && maxHeight.isFinite && children.length > columns) {
          final rowHeight = squareTiles ? width : 96.0 * scale;
          final rows = math.max(
            1,
            ((maxHeight + spacing) / (rowHeight + spacing)).floor(),
          );
          final neededColumns = (children.length / rows).ceil();
          if (neededColumns > columns) {
            return Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              spacing: spacing,
              children: [
                for (var col = 0; col < neededColumns; col++)
                  SizedBox(
                    width: width,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      mainAxisSize: MainAxisSize.min,
                      spacing: spacing,
                      children: [
                        for (var r = 0; r < rows; r++)
                          if (col * rows + r < children.length)
                            HistoryEntrance(
                              index: col * rows + r,
                              child: children[col * rows + r],
                            ),
                      ],
                    ),
                  ),
              ],
            );
          }
        }

        final wrap = Wrap(
          spacing: spacing,
          runSpacing: spacing,
          children: [
            for (var i = 0; i < children.length; i++)
              SizedBox(
                width: width,
                child: HistoryEntrance(index: i, child: children[i]),
              ),
          ],
        );
        return constraints.hasBoundedWidth
            ? wrap
            : SizedBox(width: available, child: wrap);
      },
    );
  }
}

/// An artist who leads one time interval. The rank is scoped to this
/// interval, so the link intentionally omits a global chart position.
class HistoryArtistHighlight extends StatelessWidget {
  const HistoryArtistHighlight({
    super.key,
    required this.artist,
    required this.period,
    this.share,
  });

  final HistoryRelatedEntityItem artist;
  final String period;
  final String? share;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final label = [
      period,
      ?share,
      s.historyTopArtist,
      artist.name,
      s.historyPlaysCount(artist.plays),
      historySpokenDuration(context, artist.listenedMs),
    ].join(', ');
    final cover = HistoryArtwork(
      title: artist.name,
      entityKey: artist.key,
      kind: HistoryEntityKindSignal.artist,
      size: 56,
    );
    return HistoryEntrance(
      child: HistoryAction(
        label: label,
        tooltip: label,
        onPressed: () => showHistoryEntity(
          HistoryEntityParameter(
            kind: HistoryEntityKindSignal.artist,
            key: artist.key,
            displayName: artist.name,
          ),
        ),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final showArt =
                constraints.maxWidth >=
                62 + MediaQuery.textScalerOf(context).scale(74);
            return ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 44),
              child: Row(
                children: [
                  if (showArt) ...[cover, const SizedBox(width: 10)],
                  Expanded(
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        DetailLabel(
                          share != null ? period : s.historyTopArtist,
                        ),
                        Text(
                          artist.name,
                          style: m.type(20, weight: FontWeight.w300),
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                        ),
                        if (share != null)
                          Text(share!, style: m.type(12, color: m.muted)),
                      ],
                    ),
                  ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }
}

/// Opens day events, session segments, and ranked tracks and albums with
/// their original history identity, even if the library metadata has changed.
class DetailEntry extends StatelessWidget {
  const DetailEntry({
    super.key,
    required this.entityKey,
    required this.title,
    required this.artist,
    this.detail = '',
    this.value = '',
    this.kind = HistoryEntityKindSignal.track,
    this.coverArtUuid,
    this.showArtwork = false,
    this.artwork,
    this.artworkSize = 44,
    this.artworkRadius,
    this.progress,
    this.progressHeight = 4,
    this.progressColor,
    this.progressTrackColor,
    this.trailingWidget,
    this.trailingWidth,
    this.chevron = false,
    this.showHoverDecoration = true,
    this.pressure = true,
    this.enabled = true,
    this.onPressed,
    this.focusNode,
    this.label,
    this.tooltip,
    this.padding = const EdgeInsets.symmetric(vertical: 7),
    this.titleStyle,
    this.artistStyle,
    this.detailStyle,
    this.compactBreakpoint = 220,
    this.inlineDetail = false,
  });

  final String entityKey;
  final HistoryEntityKindSignal kind;
  final String title;
  final String artist;
  final String detail;
  final String value;
  final String? coverArtUuid;
  final bool showArtwork;
  final Widget? artwork;
  final double artworkSize;
  final BorderRadius? artworkRadius;
  final double? progress;
  final double progressHeight;
  final Color? progressColor;
  final Color? progressTrackColor;
  final Widget? trailingWidget;
  final double? trailingWidth;
  final bool chevron;
  final bool showHoverDecoration;
  final bool pressure;
  final bool enabled;
  final VoidCallback? onPressed;
  final FocusNode? focusNode;
  final String? label;
  final String? tooltip;
  final EdgeInsetsGeometry padding;
  final TextStyle? titleStyle;
  final TextStyle? artistStyle;
  final TextStyle? detailStyle;
  final double compactBreakpoint;
  final bool inlineDetail;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final effectiveLabel =
        label ??
        [title, artist, detail, value].where((e) => e.isNotEmpty).join(', ');
    final effectiveTooltip = tooltip ?? effectiveLabel;
    final caption = m.type(13, color: m.muted, height: 1.35);
    final resolvedTitleStyle = titleStyle ?? m.type(18, height: 1.25);
    final resolvedArtistStyle = artistStyle ?? caption;
    final resolvedDetailStyle = detailStyle ?? caption;
    final content = LayoutBuilder(
      builder: (context, constraints) {
        final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
        final stacked = constraints.maxWidth < compactBreakpoint * scale;
        final showArt =
            (artwork != null || showArtwork) &&
            constraints.maxWidth >= 180 * scale &&
            (!stacked || artwork != null);
        final artWidget = showArt
            ? ExcludeSemantics(
                child: artworkRadius != null
                    ? ClipRRect(
                        borderRadius: artworkRadius!,
                        child:
                            artwork ??
                            HistoryArtwork(
                              title: title,
                              artist: artist,
                              size: artworkSize,
                              entityKey: entityKey,
                              kind: kind,
                              coverArtUuid: coverArtUuid,
                            ),
                      )
                    : artwork ??
                          HistoryArtwork(
                            title: title,
                            artist: artist,
                            size: artworkSize,
                            entityKey: entityKey,
                            kind: kind,
                            coverArtUuid: coverArtUuid,
                          ),
              )
            : null;
        final hasTrailing = trailingWidget != null || value.isNotEmpty;
        final trailing =
            trailingWidget ??
            Text(
              value,
              style: m.type(16, color: m.secondary, tabular: true),
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            );
        final bar = progress != null
            ? Padding(
                padding: const EdgeInsets.only(top: 5),
                child: DetailBar(
                  fraction: progress!,
                  height: progressHeight,
                  color: progressColor,
                  trackColor: progressTrackColor,
                ),
              )
            : null;
        final titleText = Text(
          title,
          style: resolvedTitleStyle,
          maxLines: stacked ? 3 : 1,
          overflow: TextOverflow.ellipsis,
        );
        return Padding(
          padding: padding,
          child: Row(
            children: [
              if (artWidget != null) ...[
                artWidget,
                const SizedBox(width: 10),
              ],
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (inlineDetail && detail.isNotEmpty && !stacked)
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.baseline,
                        textBaseline: TextBaseline.alphabetic,
                        children: [
                          Flexible(child: titleText),
                          const SizedBox(width: 8),
                          Text(detail, style: resolvedDetailStyle),
                        ],
                      )
                    else
                      titleText,
                    if (artist.isNotEmpty)
                      Text(
                        artist,
                        style: resolvedArtistStyle,
                        maxLines: stacked ? 2 : 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    if (detail.isNotEmpty && (!inlineDetail || stacked))
                      Text(detail, style: resolvedDetailStyle),
                    if (stacked && hasTrailing) trailing,
                    ?bar,
                  ],
                ),
              ),
              if (!stacked && hasTrailing) ...[
                const SizedBox(width: 8),
                if (trailingWidth != null)
                  SizedBox(width: trailingWidth, child: trailing)
                else
                  ConstrainedBox(
                    constraints: BoxConstraints(
                      maxWidth: constraints.maxWidth * .34,
                    ),
                    child: trailing,
                  ),
              ],
              if (chevron) ...[
                const SizedBox(width: 8),
                Icon(
                  Symbols.chevron_right,
                  size: 16,
                  color: FluentTheme.of(
                    context,
                  ).resources.textFillColorSecondary,
                ),
              ],
            ],
          ),
        );
      },
    );
    if (!enabled) {
      return Opacity(opacity: 0.65, child: content);
    }
    return HistoryAction(
      label: effectiveLabel,
      tooltip: effectiveTooltip,
      focusNode: focusNode,
      showHoverDecoration: showHoverDecoration,
      pressure: pressure,
      onPressed:
          onPressed ??
          () => showHistoryEntity(
            HistoryEntityParameter(
              kind: kind,
              key: entityKey,
              displayName: title,
              contextNote: artist,
              coverArtUuid: coverArtUuid,
            ),
          ),
      child: content,
    );
  }
}

/// A thin ratio bar. The row that owns it supplies the accessible value.
class DetailBar extends StatelessWidget {
  const DetailBar({
    super.key,
    required this.fraction,
    this.height = 4,
    this.color,
    this.trackColor,
  });

  final double fraction;
  final double height;
  final Color? color;
  final Color? trackColor;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Container(
      height: height,
      color: trackColor ?? m.bar,
      child: FractionallySizedBox(
        alignment: AlignmentDirectional.centerStart,
        widthFactor: fraction.isFinite ? fraction.clamp(0, 1) : 0,
        child: ColoredBox(color: color ?? m.accent),
      ),
    );
  }
}

/// Animates the expansion of an inline detail. Removing the animation when
/// motion is disabled also prevents a zero-duration relayout during layout.
class DetailDisclosure extends StatelessWidget {
  const DetailDisclosure({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      return child;
    }
    return AnimatedSize(
      alignment: AlignmentDirectional.topStart,
      curve: HistoryMetro.ease,
      duration: const Duration(milliseconds: 160),
      child: child,
    );
  }
}

/// Bounded, keyboard-operable pages keep long logs out of a nested scrolling
/// region and prevent a thousand offscreen artwork requests on first paint.
/// On horizontal panoramas with bounded height, visible items wrap into
/// side-by-side columns when they exceed the available height.
class DetailPager extends StatefulWidget
    implements HistoryHorizontalExpandable {
  const DetailPager({
    super.key,
    required this.itemCount,
    required this.builder,
    this.pageSize = 6,
  });

  final int itemCount;
  final int pageSize;
  final IndexedWidgetBuilder builder;

  @override
  State<DetailPager> createState() => _DetailPagerState();
}

class _DetailPagerState extends State<DetailPager> {
  int _page = 0;

  @override
  void didUpdateWidget(DetailPager oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.itemCount <= 0) {
      _page = 0;
      return;
    }
    if (oldWidget.pageSize != widget.pageSize) {
      final firstVisible = _page * oldWidget.pageSize;
      _page = firstVisible ~/ widget.pageSize;
    }
    final maxPage = (widget.itemCount / widget.pageSize).ceil() - 1;
    if (_page > maxPage) _page = maxPage;
  }

  @override
  Widget build(BuildContext context) {
    if (widget.itemCount == 0) return const SizedBox.shrink();
    final count = (widget.itemCount / widget.pageSize).ceil();
    final page = _page.clamp(0, count - 1);
    final from = page * widget.pageSize;
    final to = math.min(widget.itemCount, from + widget.pageSize);
    final visibleCount = to - from;
    final s = S.of(context);
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final paneScope = HistoryPaneScope.maybeOf(context);
    final isHorizontal = (layout?.isHorizontal ?? false) && paneScope != null;

    Widget step(bool next) {
      final target = (page + (next ? 1 : -1)) % count;
      final label =
          '${next ? s.historyNextPage : s.historyPreviousPage}, ${target + 1} / $count';
      return HistoryChevronStepper(
        next: next,
        label: label,
        onPressed: () => setState(() => _page = target),
      );
    }

    final header = count > 1
        ? Wrap(
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              step(false),
              Semantics(
                liveRegion: true,
                child: Text('${from + 1}–$to / ${widget.itemCount}'),
              ),
              step(true),
            ],
          )
        : null;

    return LayoutBuilder(
      builder: (context, constraints) {
        final columnWidth = constraints.hasBoundedWidth
            ? constraints.maxWidth
            : (paneScope?.columnWidth ?? 340);
        final maxHeight = constraints.hasBoundedHeight
            ? constraints.maxHeight
            : (paneScope?.availableHeight ?? double.infinity);

        if (isHorizontal && maxHeight.isFinite) {
          final headerAllowance = header != null ? 48.0 * scale : 0.0;
          final itemsPerCol = math.max(
            1,
            ((maxHeight - headerAllowance) / (60.0 * scale)).floor(),
          );
          if (visibleCount > itemsPerCol) {
            return Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (header != null)
                  SizedBox(width: columnWidth, child: header),
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  spacing: 24,
                  children: [
                    for (var col = 0; col < visibleCount; col += itemsPerCol)
                      SizedBox(
                        width: columnWidth,
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            for (
                              var offset = col;
                              offset < math.min(col + itemsPerCol, visibleCount);
                              offset++
                            )
                              HistoryEntrance(
                                key: ValueKey(from + offset),
                                index: offset,
                                child: widget.builder(context, from + offset),
                              ),
                          ],
                        ),
                      ),
                  ],
                ),
              ],
            );
          }
        }

        final column = Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ?header,
            for (var i = from; i < to; i++)
              HistoryEntrance(
                key: ValueKey(i),
                index: i - from,
                child: widget.builder(context, i),
              ),
          ],
        );
        return constraints.hasBoundedWidth
            ? column
            : SizedBox(width: columnWidth, child: column);
      },
    );
  }
}

/// Reveal an updated report pane on either scroll axis after a selection.
/// Focus stays on the originating chart to permit repeated keyboard use.
void revealHistoryDetail(GlobalKey anchor) {
  WidgetsBinding.instance.addPostFrameCallback((_) {
    final context = anchor.currentContext;
    if (context == null || ModalRoute.of(context)?.isCurrent == false) return;
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    // A deep link can arrive during the entrance. Reveal the layout position
    // outside the translation, or the heading slides behind the navigation
    // bar when the animation finishes. A long pane must align to its start.
    var pane = context;
    context.visitAncestorElements((element) {
      if (element.widget is! HistoryEntrance) return true;
      pane = element;
      return false;
    });
    final horizontal = Scrollable.maybeOf(pane)?.widget.axis == Axis.horizontal;
    Scrollable.ensureVisible(
      pane,
      alignment: horizontal ? .08 : 0,
      duration: reduced ? Duration.zero : const Duration(milliseconds: 300),
      curve: HistoryMetro.ease,
    );
  });
}
