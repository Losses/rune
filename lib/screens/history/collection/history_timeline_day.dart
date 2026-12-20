import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:intl/intl.dart' hide TextDirection;
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/tile/tile.dart';
import '../../../widgets/title_bar/title_bar_metrics.dart';
import '../details/history_detail_widgets.dart';
import '../history_entity_flyout.dart';
import '../history_route_parameters.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import 'history_artwork.dart';

int? _peak(Map<int, HistoryTimelineDayEntry> entries) {
  int? best;
  for (final day in entries.keys) {
    if (best == null ||
        entries[day]!.plays > entries[best]!.plays ||
        (entries[day]!.plays == entries[best]!.plays && day < best)) {
      best = day;
    }
  }
  return best;
}

/// One month of day sleeves, with one keyboard tab stop per active month.
/// Directional navigation follows the displayed weekday and week axes.
class HistoryTimelineGrid extends StatefulWidget {
  const HistoryTimelineGrid({
    super.key,
    required this.month,
    required this.cell,
    required this.horizontal,
    required this.entries,
    required this.today,
    required this.focusDate,
  });

  final DateTime month;
  final double cell;
  final bool horizontal;
  final Map<int, HistoryTimelineDayEntry> entries;
  final String today;
  final String? focusDate;

  @override
  State<HistoryTimelineGrid> createState() => _HistoryTimelineGridState();
}

class _HistoryTimelineGridState extends State<HistoryTimelineGrid> {
  final _nodes = <int, FocusNode>{};

  @override
  void initState() {
    super.initState();
    _syncFocus();
  }

  @override
  void didUpdateWidget(HistoryTimelineGrid oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.entries != widget.entries) _syncFocus();
  }

  void _syncFocus() {
    for (final day
        in _nodes.keys.where((d) => !widget.entries.containsKey(d)).toList()) {
      _nodes.remove(day)?.dispose();
    }
    final days = widget.entries.keys.toList()..sort();
    if (days.isEmpty) return;
    // Keep the roving tab stop when the first day changes. A deleted tab
    // stop falls back to the requested day or the first remaining entry.
    final first = days.firstWhere(
      (d) => _nodes[d]?.skipTraversal == false,
      orElse: () => days.firstWhere(
        (d) => widget.entries[d]!.localDate == widget.focusDate,
        orElse: () => days.first,
      ),
    );
    for (final day in days) {
      _nodes.putIfAbsent(day, FocusNode.new).skipTraversal = day != first;
    }
  }

  @override
  void dispose() {
    for (final node in _nodes.values) {
      node.dispose();
    }
    super.dispose();
  }

  void _focusDay(int current, int target) {
    final next = _nodes[target]!;
    _nodes[current]!.skipTraversal = true;
    next.skipTraversal = false;
    next.requestFocus();
    if (next.context case final targetContext?) {
      Scrollable.ensureVisible(targetContext, alignment: .5);
    }
  }

  KeyEventResult _handle(FocusNode _, KeyEvent event) {
    final keys = HardwareKeyboard.instance;
    if (event is KeyUpEvent ||
        keys.isControlPressed ||
        keys.isAltPressed ||
        keys.isMetaPressed) {
      return KeyEventResult.ignored;
    }
    final current = _nodes.entries
        .where((pair) => pair.value.hasFocus)
        .firstOrNull
        ?.key;
    if (current == null) return KeyEventResult.ignored;

    final rtl = Directionality.of(context) == TextDirection.rtl;
    final key = event.logicalKey;
    final shift = HardwareKeyboard.instance.isShiftPressed;

    // Sequential next/previous active day keeps interior days reachable even
    // when surrounding days all have aligned directional neighbors.
    final int? sequentialStep;
    if (key == LogicalKeyboardKey.bracketLeft) {
      sequentialStep = rtl ? 1 : -1;
    } else if (key == LogicalKeyboardKey.bracketRight) {
      sequentialStep = rtl ? -1 : 1;
    } else if (shift) {
      sequentialStep = switch (key) {
        LogicalKeyboardKey.arrowLeft => rtl ? 1 : -1,
        LogicalKeyboardKey.arrowRight => rtl ? -1 : 1,
        LogicalKeyboardKey.arrowUp => -1,
        LogicalKeyboardKey.arrowDown => 1,
        _ => null,
      };
    } else {
      sequentialStep = null;
    }
    if (sequentialStep != null) {
      final days = _nodes.keys.toList()..sort();
      final index = days.indexOf(current);
      final targetIndex = index + sequentialStep;
      if (index < 0 || targetIndex < 0 || targetIndex >= days.length) {
        return KeyEventResult.ignored;
      }
      _focusDay(current, days[targetIndex]);
      return KeyEventResult.handled;
    }

    final (dx, dy) = switch (key) {
      LogicalKeyboardKey.arrowLeft => (rtl ? 1 : -1, 0),
      LogicalKeyboardKey.arrowRight => (rtl ? -1 : 1, 0),
      LogicalKeyboardKey.arrowUp => (0, -1),
      LogicalKeyboardKey.arrowDown => (0, 1),
      _ => (0, 0),
    };
    if (dx == 0 && dy == 0) return KeyEventResult.ignored;
    final first = widget.month;
    (int x, int y) coords(int day) {
      final position = first.weekday - 2 + day;
      return widget.horizontal
          ? (position ~/ 7, position % 7)
          : (position % 7, position ~/ 7);
    }

    final (cx, cy) = coords(current);
    int primary(int day) {
      final (x, y) = coords(day);
      return dx != 0 ? (x - cx) * dx : (y - cy) * dy;
    }

    int cross(int day) {
      final (x, y) = coords(day);
      return dx != 0 ? (y - cy).abs() : (x - cx).abs();
    }

    final aligned = _nodes.keys
        .where((day) => primary(day) > 0 && cross(day) == 0)
        .toList();
    final candidates =
        (aligned.isNotEmpty
              ? aligned
              : _nodes.keys.where((day) => primary(day) > 0).toList())
          ..sort((a, b) {
            final p = primary(a).compareTo(primary(b));
            if (p != 0) return p;
            final c = cross(a).compareTo(cross(b));
            return c != 0 ? c : a.compareTo(b);
          });
    if (candidates.isEmpty) return KeyEventResult.ignored;
    _focusDay(current, candidates.first);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final first = widget.month;
    final count = DateTime.utc(first.year, first.month + 1, 0).day;
    final weeks = ((first.weekday - 1 + count) / 7).ceil();
    final step = widget.cell + 4;
    final peak = _peak(widget.entries);
    final days = <Widget>[];
    for (int day = 1; day <= count; day++) {
      final position = first.weekday - 2 + day;
      final x = widget.horizontal ? position ~/ 7 : position % 7;
      final y = widget.horizontal ? position % 7 : position ~/ 7;
      final entry = widget.entries[day];
      if (entry == null &&
          formatLocalDate(
                DateTime.utc(first.year, first.month, day),
              ).compareTo(widget.today) >
              0) {
        continue;
      }
      days.add(
        PositionedDirectional(
          start: x * step,
          top: y * step,
          width: widget.cell,
          height: widget.cell,
          child: entry == null
              ? ExcludeSemantics(
                  child: TileFrame(
                    child: ColoredBox(
                      color: m.tile,
                      child: Align(
                        alignment: AlignmentDirectional.bottomStart,
                        child: Padding(
                          padding: const EdgeInsetsDirectional.only(
                            start: 7,
                            bottom: 5,
                          ),
                          child: FittedBox(
                            fit: BoxFit.scaleDown,
                            child: Text(
                              '$day',
                              style: m.type(
                                18,
                                color: m.muted,
                                weight: FontWeight.w300,
                                height: 1,
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                )
              : _DayAction(
                  key: ValueKey(entry.localDate),
                  day: entry,
                  peak: peak == day,
                  selected: widget.focusDate == entry.localDate,
                  focusNode: _nodes[day],
                  size: widget.cell,
                ),
        ),
      );
    }
    return Semantics(
      container: true,
      hint: widget.entries.isEmpty
          ? null
          : S.of(context).historyTimelineKeyboardHint,
      child: Focus(
        canRequestFocus: false,
        onKeyEvent: _handle,
        child: SizedBox(
          height: (widget.horizontal ? 7 : weeks) * step - 4,
          child: Stack(clipBehavior: Clip.none, children: days),
        ),
      ),
    );
  }
}

/// On very small screens the same days form a single, lazy reading order.
/// The picker scrolls away with the header to leave room on short bands.
class HistoryTimelineDayList extends StatefulWidget {
  const HistoryTimelineDayList({
    super.key,
    required this.year,
    required this.months,
    required this.initial,
    required this.focusDate,
    required this.onYear,
    required this.onVisible,
  });
  final int year;
  final Map<int, Map<int, HistoryTimelineDayEntry>> months;
  final DateTime? initial;
  final String? focusDate;
  final VoidCallback onYear;
  final ValueChanged<DateTime> onVisible;

  @override
  State<HistoryTimelineDayList> createState() => _HistoryTimelineDayListState();
}

class _HistoryTimelineDayListState extends State<HistoryTimelineDayList> {
  late List<HistoryTimelineDayEntry> _days;
  late Set<String?> _peaks;
  late int _mostPlays;
  late final _controller = ScrollController(keepScrollOffset: false);

  void _index() {
    _days = [for (final month in widget.months.values) ...month.values]
      ..sort((a, b) => b.localDate.compareTo(a.localDate));
    _peaks = {
      for (final month in widget.months.values) month[_peak(month)]?.localDate,
    };
    _mostPlays = _days.fold(1, (count, day) => math.max(count, day.plays));
  }

  @override
  void didUpdateWidget(HistoryTimelineDayList oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.months != oldWidget.months) _index();
  }

  @override
  void initState() {
    super.initState();
    _index();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final initial = widget.initial;
      if (!_controller.hasClients || initial == null) return;
      final month = formatLocalDate(initial).substring(0, 7);
      final focus = widget.focusDate;
      final focusIndex = focus != null && focus.startsWith(month)
          ? _days.indexWhere((day) => day.localDate == focus)
          : -1;
      final index = focusIndex >= 0
          ? focusIndex
          : _days.indexWhere((day) => day.localDate.startsWith(month));
      if (index > 0 || (index == 0 && focusIndex >= 0)) {
        _controller.jumpTo(
          (48 + index * _extent).clamp(
            0.0,
            _controller.position.maxScrollExtent,
          ),
        );
      }
    });
    _controller.addListener(() {
      if (_days.isEmpty) return;
      final i = ((_controller.offset - 48) ~/ _extent).clamp(
        0,
        _days.length - 1,
      );
      final date = parseCalendarDateUtc(_days[i].localDate);
      if (date != null) widget.onVisible(date);
    });
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  double _extent = 80;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final scale = math.max(
      1.0,
      MediaQuery.textScalerOf(context).scale(16) / 16,
    );
    return LayoutBuilder(
      builder: (context, bounds) {
        final stacked = bounds.maxWidth < 165 * scale;
        final art = math.min(stacked ? 96.0 : 60.0, bounds.maxWidth);
        _extent = (stacked ? art + 10 : 10) + math.max(60.0, 73 * scale);
        return ListView.builder(
          controller: _controller,
          padding: EdgeInsets.zero,
          itemExtentBuilder: (i, _) => i == 0 ? 48.0 : _extent,
          itemCount: _days.length + 1,
          findChildIndexCallback: (key) {
            if (key is! ValueKey<String>) return null;
            final index = _days.indexWhere((day) => day.localDate == key.value);
            return index == -1 ? null : index + 1;
          },
          itemBuilder: (context, i) {
            if (i == 0) {
              return HistoryAction(
                label: '${s.historyChooseYear}, ${widget.year}',
                header: true,
                onPressed: widget.onYear,
                child: Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          '${widget.year}',
                          style: m.type(
                            38,
                            weight: FontWeight.w200,
                            tracking: -.02,
                            height: 1,
                          ),
                        ),
                        const Icon(Symbols.expand_more, size: 22),
                      ],
                    ),
                  ),
                ),
              );
            }
            final entry = _days[i - 1];
            return HistoryEntrance(
              key: ValueKey(entry.localDate),
              child: _DayAction(
                day: entry,
                peak: _peaks.contains(entry.localDate),
                selected: entry.localDate == widget.focusDate,
                size: art,
                stacked: stacked,
                fraction: entry.plays / _mostPlays,
              ),
            );
          },
        );
      },
    );
  }
}

enum _Destination { album, track, calendar }

class _DayAction extends StatelessWidget {
  const _DayAction({
    super.key,
    required this.day,
    required this.peak,
    required this.selected,
    required this.size,
    this.focusNode,
    this.stacked,
    this.fraction,
  });

  final HistoryTimelineDayEntry day;
  final bool peak;
  final bool selected;
  final double size;
  final FocusNode? focusNode;
  final bool? stacked;
  final double? fraction;

  bool get _hasAlbum => day.topAlbumUuid?.isNotEmpty == true;
  bool get _hasTrack => day.topTrackKey?.isNotEmpty == true;

  // Match the calendar's rounded minutes once seconds are no longer shown.
  String _duration(BuildContext context, {required bool spoken}) {
    final ms = day.listenedMs;
    if (ms < Duration.millisecondsPerHour) {
      return spoken
          ? historySpokenDuration(context, ms)
          : historyDuration(context, ms);
    }
    return spoken
        ? historySpokenHours(context, ms)
        : historyHours(context, ms, compact: true);
  }

  void _open(BuildContext context, _Destination target) {
    // Browsing the timeline is independent of the period. Each destination
    // reads that period, so only widen it when the chosen day falls outside.
    final period = context.read<HistoryScopeProvider>();
    final date = parseCalendarDateUtc(day.localDate);
    if (date != null &&
        shouldSwitchCalendarScopeForDate(
          period.scope,
          day.localDate,
          todayLocalDate: period.todayLocalDate,
        )) {
      period.setScope(HistoryPeriodScopeYear(year: date.year));
    }
    if (target == _Destination.calendar) {
      $push(
        historyCalendarRoute,
        arguments: HistoryCalendarParameter(selectedDate: day.localDate),
      );
      return;
    }
    final s = S.of(context);
    final album = target == _Destination.album;
    showHistoryEntity(
      HistoryEntityParameter(
        kind: album
            ? HistoryEntityKindSignal.album
            : HistoryEntityKindSignal.track,
        key: album ? day.topAlbumUuid! : day.topTrackKey!,
        displayName: album
            ? (day.topAlbumTitle ?? s.unknownAlbum)
            : (day.topTrackTitle ?? s.unknownTrack),
        contextNote: [
          if (album) s.historyAlbumOfDay else ?day.topTrackArtist,
          historyDetailDate(context, day.localDate),
          s.historyPlaysCount(day.plays),
          if (peak) s.historyMonthPeak,
        ].join(', '),
      ),
    );
  }

  Future<void> _options(BuildContext context) async {
    final s = S.of(context);
    final chosen = await $showModal<_Destination>(
      context,
      (context, close) {
        final theme = FluentTheme.of(context);
        final summary = [
          s.historyPlaysCount(day.plays),
          _duration(context, spoken: false),
          if (peak) s.historyMonthPeak,
        ].join(', ');
        final spokenSummary = [
          s.historyPlaysCount(day.plays),
          _duration(context, spoken: true),
          if (peak) s.historyMonthPeak,
        ].join(', ');
        final albumTitle = day.topAlbumTitle ?? s.unknownAlbum;
        final trackTitle = day.topTrackTitle ?? s.unknownTrack;
        final hasAlbumRow = _hasAlbum || day.topAlbumTitle?.isNotEmpty == true;
        final hasTrackRow = _hasTrack || day.topTrackTitle?.isNotEmpty == true;
        return LayoutBuilder(
          builder: (context, constraints) {
            final compact =
                constraints.maxWidth < 260 || constraints.maxHeight < 220;
            return ContentDialog(
              constraints: const BoxConstraints(maxWidth: 420),
              style: compact
                  ? const ContentDialogThemeData(
                      padding: EdgeInsets.all(8),
                      bodyPadding: EdgeInsets.all(8),
                    )
                  : null,
              title: Semantics(
                header: true,
                namesRoute: true,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      historyDetailDate(context, day.localDate),
                      style: theme.typography.subtitle,
                    ),
                    const SizedBox(height: 4),
                    Text(
                      summary,
                      semanticsLabel: spokenSummary,
                      style: (theme.typography.caption ?? const TextStyle())
                          .copyWith(
                            color: theme.resources.textFillColorSecondary,
                          ),
                    ),
                  ],
                ),
              ),
              content: MetaData(
                metaData: ModalDragHitRegion.content,
                child: FocusTraversalGroup(
                  policy: OrderedTraversalPolicy(),
                  child: SingleChildScrollView(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      mainAxisSize: MainAxisSize.min,
                      spacing: 8,
                      children: [
                        if (hasAlbumRow)
                          _DayDialogRow(
                            title: albumTitle,
                            subtitle: s.historyAlbumOfDay,
                            artwork: HistoryArtwork(
                              size: 40,
                              title: albumTitle,
                              artist: day.topTrackArtist,
                              coverArtUuid: _hasAlbum
                                  ? null
                                  : day.topAlbumCoverArtUuid,
                              kind: HistoryEntityKindSignal.album,
                              entityKey: _hasAlbum ? day.topAlbumUuid : null,
                            ),
                            onPressed: _hasAlbum
                                ? () => close(_Destination.album)
                                : null,
                          ),
                        if (hasTrackRow)
                          _DayDialogRow(
                            title: trackTitle,
                            subtitle: [
                              s.historyTopTrack,
                              ?day.topTrackArtist,
                            ].join(', '),
                            artwork: HistoryArtwork(
                              size: 40,
                              title: trackTitle,
                              artist: day.topTrackArtist,
                              coverArtUuid: _hasAlbum
                                  ? null
                                  : day.topAlbumCoverArtUuid,
                              kind: HistoryEntityKindSignal.track,
                              entityKey: _hasTrack ? day.topTrackKey : null,
                            ),
                            onPressed: _hasTrack
                                ? () => close(_Destination.track)
                                : null,
                          ),
                      ],
                    ),
                  ),
                ),
              ),
              actions: [
                FilledButton(
                  onPressed: () => close(_Destination.calendar),
                  child: Text(s.historyOpenInCalendar),
                ),
                Button(
                  onPressed: () => close(null),
                  child: Text(s.close),
                ),
              ],
            );
          },
        );
      },
      name: 'history_timeline_day',
      dismissWithEsc: true,
      barrierDismissible: true,
      staysUsableWhenShrunk: false,
    );
    if (context.mounted && chosen != null) _open(context, chosen);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final date = parseCalendarDateUtc(day.localDate)!;
    final title = day.topAlbumTitle ?? day.topTrackTitle ?? s.unknownTrack;
    final label = [
      historyDetailDate(context, day.localDate),
      s.historyPlaysCount(day.plays),
      _duration(context, spoken: true),
      title,
      if (peak) s.historyMonthPeak,
    ].join(', ');
    final accent = m.accent;
    final cover = SizedBox.square(
      dimension: size,
      child: Stack(
        clipBehavior: Clip.none,
        fit: StackFit.expand,
        children: [
          HistoryArtwork(
            title: title,
            artist: day.topTrackArtist,
            // Older rollups cached the *track* sleeve here. An album's
            // portable identity always takes precedence over that hint.
            coverArtUuid: _hasAlbum ? null : day.topAlbumCoverArtUuid,
            kind: _hasAlbum
                ? HistoryEntityKindSignal.album
                : HistoryEntityKindSignal.track,
            entityKey: _hasAlbum ? day.topAlbumUuid : day.topTrackKey,
          ),
          if (stacked == null) ...[
            DecoratedBox(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topCenter,
                  end: Alignment.bottomCenter,
                  stops: [0, .54, 1],
                  colors: [
                    Colors.transparent,
                    Colors.transparent,
                    m.artworkCaption,
                  ],
                ),
              ),
            ),
            Align(
              alignment: AlignmentDirectional.bottomStart,
              child: Padding(
                padding: const EdgeInsetsDirectional.only(start: 7, bottom: 5),
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Text(
                    '${date.day}',
                    style: m
                        .type(
                          22,
                          color: peak ? accent : m.ink,
                          height: 1,
                          weight: peak ? FontWeight.w400 : FontWeight.w300,
                          tracking: -.01,
                          tabular: true,
                        )
                        .copyWith(
                          backgroundColor: m.highContrast ? m.plate : null,
                          shadows: [
                            Shadow(
                              color: m.plate,
                              blurRadius: 2,
                              offset: Offset(0, 1),
                            ),
                          ],
                        ),
                  ),
                ),
              ),
            ),
          ],
        ],
      ),
    );
    Widget body = cover;
    if (stacked case final stack?) {
      final text = Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            DateFormat.MMMd(verifiedHistoryDateLocale(context)).format(date),
            style: m.type(
              15,
              weight: FontWeight.w600,
              height: 1.2,
              color: accent,
            ),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
          Text(
            title,
            style: m.type(14, height: 1.25),
            maxLines: stack ? 2 : 1,
            overflow: TextOverflow.ellipsis,
          ),
          Text(
            s.historyPlaysCount(day.plays),
            style: m.type(12, height: 1.2, color: m.muted),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
          const SizedBox(height: 3),
          ColoredBox(
            color: m.bar,
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: FractionallySizedBox(
                widthFactor: fraction,
                child: ColoredBox(
                  color: accent,
                  child: const SizedBox(height: 2),
                ),
              ),
            ),
          ),
        ],
      );
      body = stack
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                cover,
                const SizedBox(height: 4),
                Flexible(child: text),
              ],
            )
          : Row(
              children: [
                cover,
                const SizedBox(width: 8),
                Expanded(child: text),
              ],
            );
    }
    final action = GestureDetector(
      excludeFromSemantics: true,
      onSecondaryTap: () => _options(context),
      child: HistoryAction(
        focusNode: focusNode,
        selected: selected,
        label: label,
        hint: s.historyTimelineActions,
        tooltip: label,
        reveal: stacked == null,
        onPressed: () => _options(context),
        child: body,
      ),
    );
    if (stacked == null && selected) {
      return Stack(
        clipBehavior: Clip.none,
        fit: StackFit.expand,
        children: [
          action,
          Positioned.fill(
            left: -5,
            top: -5,
            right: -5,
            bottom: -5,
            child: IgnorePointer(child: _DayOutline(accent)),
          ),
        ],
      );
    }
    return action;
  }
}

class _DayDialogRow extends StatelessWidget {
  const _DayDialogRow({
    required this.title,
    required this.subtitle,
    required this.artwork,
    required this.onPressed,
  });

  final String title;
  final String subtitle;
  final Widget artwork;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final row = Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
      child: Row(
        spacing: 12,
        children: [
          ClipRRect(
            borderRadius: BorderRadius.circular(Tile.defaultRadius),
            child: artwork,
          ),
          Expanded(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: typography.bodyStrong ?? typography.body,
                ),
                Text(
                  subtitle,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: (typography.caption ?? const TextStyle()).copyWith(
                    color: theme.resources.textFillColorSecondary,
                  ),
                ),
              ],
            ),
          ),
          if (onPressed != null)
            Icon(
              Symbols.chevron_right,
              size: 16,
              color: theme.resources.textFillColorSecondary,
            ),
        ],
      ),
    );
    if (onPressed == null) {
      return Opacity(opacity: 0.65, child: row);
    }
    return HistoryAction(
      label: '$title, $subtitle',
      showHoverDecoration: true,
      pressure: false,
      onPressed: onPressed!,
      child: row,
    );
  }
}

class _DayOutline extends StatelessWidget {
  const _DayOutline(this.accent);

  final Color accent;

  @override
  Widget build(BuildContext context) {
    Widget ring(double opacity) => DecoratedBox(
      decoration: BoxDecoration(
        border: Border.all(color: accent.withValues(alpha: opacity), width: 3),
      ),
    );
    if (MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      return ring(1);
    }
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0, end: 2600),
      duration: const Duration(milliseconds: 2600),
      builder: (context, t, _) {
        if (t >= 2600) return const SizedBox.shrink();
        final phase = t.clamp(0, 2400) % 1200 / 1200;
        final pulse = Curves.easeInOut.transform(1 - (2 * phase - 1).abs());
        return ring(1 - pulse * .75);
      },
    );
  }
}
