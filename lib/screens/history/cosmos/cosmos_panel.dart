import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show DateFormat;
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/l10n.dart';
import '../collection/history_rankings.dart';
import '../widgets/cosmos_sidebar.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import '../widgets/history_tiles.dart';
import 'cosmos_controller.dart';
import 'cosmos_map.dart';

/// A browser inside the right-hand pane. Only the two lists that can grow
/// with the library (playlist names and occurrences) need lazy construction.
class CosmosPanel extends StatefulWidget {
  const CosmosPanel({
    super.key,
    required this.controller,
    required this.overlay,
    required this.drillDown,
    this.bottomInset = 0,
  });

  final CosmosController controller;
  final bool overlay, drillDown;
  final double bottomInset;

  @override
  State<CosmosPanel> createState() => _CosmosPanelState();
}

class _CosmosPanelState extends State<CosmosPanel> {
  CosmosController get _c => widget.controller;
  final _scroll = ScrollController();
  final _headerKey = GlobalKey();
  (String?, int, double, bool)? _visibleStep;
  double _headerHeight = 0;

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => switch (_c.sidebar.mode) {
    CosmosSidebarMode.nearby => _nearby(context),
    CosmosSidebarMode.routes => _paths(context, sessions: false),
    CosmosSidebarMode.journeys => _journeys(context),
  };

  Widget _caption(String text) {
    final m = HistoryMetro.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: Text(text, style: m.type(14, color: m.secondary)),
    );
  }

  String _traitName(CosmosTrait trait) {
    final s = S.of(context);
    return switch (trait) {
      CosmosTrait.ambient => s.historyCosmosAmbient,
      CosmosTrait.piano => s.historyCosmosPiano,
      CosmosTrait.synth => s.historyCosmosSynth,
      CosmosTrait.strings => s.historyCosmosStrings,
      CosmosTrait.melancholic => s.historyCosmosMelancholic,
      CosmosTrait.loFi => s.historyCosmosLoFi,
      CosmosTrait.acoustic => s.historyCosmosAcoustic,
      CosmosTrait.epic => s.historyCosmosEpic,
    };
  }

  Widget _steerControls(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final trait in CosmosTrait.values)
          HistoryEntrance(
            index: trait.index,
            child: _TraitRow(
              name: _traitName(trait),
              value: _c.weights[trait] ?? 0,
              onChanged: (direction) => _c.tune(trait, direction: direction),
            ),
          ),
      ],
    );
  }

  Widget _nearbyTracks(BuildContext context, {required bool canSteer}) {
    final s = S.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (!canSteer && _c.map.world(_c.selected) == null)
          _caption(s.historyCosmosAnalyze),
        if (_c.trackError != null)
          HistoryRawStateBanner(error: _c.trackError, onRetry: _c.retryMap)
        else if (_c.loadingTracks && _c.nearby.isEmpty)
          const HistoryRawStateBanner(isLoading: true)
        else if (_c.nearby.isEmpty)
          _caption(s.historyCosmosNoMatch)
        else
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            spacing: 4,
            children: [
              for (final (number, index) in _c.nearby.indexed)
                Builder(
                  key: ValueKey(_c.map.id(index)),
                  builder: (context) {
                    final row = _PanelTrackRow(
                      number: number + 1,
                      title: _title(_c.map.id(index)),
                      subtitle: _c.artist(_c.map.id(index)),
                      onPressed: () {
                        _c.select(index);
                        if (widget.overlay) _c.sidebar.collapseAll();
                      },
                    );
                    return number < 8
                        ? HistoryEntrance(index: number, child: row)
                        : row;
                  },
                ),
            ],
          ),
      ],
    );
  }

  Widget _nearby(BuildContext context) {
    final canSteer = _c.canSteer;
    final bottomPad = 28 + widget.bottomInset;
    return LayoutBuilder(
      builder: (context, limits) {
        final split =
            !widget.overlay &&
            canSteer &&
            limits.maxWidth >= 330 &&
            MediaQuery.textScalerOf(context).scale(15) <= 22;
        if (split) {
          final colWidth = math.min(172.0, limits.maxWidth * .38);
          return Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SizedBox(
                width: colWidth,
                child: SingleChildScrollView(
                  primary: false,
                  padding: EdgeInsets.fromLTRB(4, 4, 4, bottomPad),
                  child: _steerControls(context),
                ),
              ),
              const SizedBox(width: 24),
              Expanded(
                child: SingleChildScrollView(
                  primary: false,
                  padding: EdgeInsets.fromLTRB(4, 4, 4, bottomPad),
                  child: _nearbyTracks(context, canSteer: canSteer),
                ),
              ),
            ],
          );
        }
        return SingleChildScrollView(
          primary: false,
          padding: EdgeInsets.fromLTRB(4, 4, 4, bottomPad),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _nearbyTracks(context, canSteer: canSteer),
              if (canSteer) ...[
                const SizedBox(height: 16),
                _steerControls(context),
              ],
            ],
          ),
        );
      },
    );
  }

  String _title(int id) {
    final title = _c.title(id);
    final s = S.of(context);
    if (title != null && title.isNotEmpty) return title;
    return _c.loadingTracks ? s.historyLoading : '${s.historyTrack} $id';
  }

  String _date(String value) {
    final date = parseCalendarDateUtc(value);
    return date == null
        ? value
        : DateFormat.yMMMd(verifiedHistoryDateLocale(context)).format(date);
  }

  String _sessionDayTime(String localDate, String startedAt) {
    final date = parseCalendarDateUtc(localDate);
    final time = historyRecordedTime(startedAt);
    if (date == null) return time;
    final day = DateFormat.d(verifiedHistoryDateLocale(context)).format(date);
    return '$day, $time';
  }

  Widget _journeys(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final enabled = _c.access.resolve && _c.access.history;
    final day = _c.pathId == 'date';
    if (!enabled && !_c.access.months) {
      return SingleChildScrollView(
        primary: false,
        padding: EdgeInsets.fromLTRB(4, 4, 4, 16 + widget.bottomInset),
        child: _caption(s.historyJourneysUnavailable),
      );
    }
    if (day) {
      final header = _c.date == null
          ? null
          : Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Semantics(
                header: true,
                child: Text(
                  _date(_c.date!),
                  style: m.type(20, weight: FontWeight.w300, height: 1.3),
                ),
              ),
            );
      return LayoutBuilder(
        builder: (context, limits) {
          final pinned =
              header != null &&
              limits.maxHeight > MediaQuery.textScalerOf(context).scale(185);
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (pinned) header,
              Expanded(child: _stops(context, header: pinned ? null : header)),
            ],
          );
        },
      );
    }
    return _unifiedJourneys(context);
  }

  Widget _unifiedJourneys(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final theme = FluentTheme.of(context);
    final locale = verifiedHistoryDateLocale(context);
    final shortMonth = DateFormat.MMM(locale);
    final fullMonth = DateFormat.yMMMM(locale);
    final sessionsList = _c.sessions ?? const <HistorySessionSummary>[];
    final sessionsByMonth = <String, List<HistorySessionSummary>>{};
    for (final session in sessionsList) {
      final ym = session.localDate.length >= 7
          ? session.localDate.substring(0, 7)
          : session.localDate;
      sessionsByMonth.putIfAbsent(ym, () => []).add(session);
    }
    final monthStops = _c.monthStops;
    final seenMonths = <String>{};
    final groups = <({
      String yearMonth,
      int? monthIndex,
      CosmosStop? stop,
      List<HistorySessionSummary> sessions,
    })>[];
    for (var i = 0; i < monthStops.length; i++) {
      final stop = monthStops[i];
      final ym = stop.month?.yearMonth ?? '';
      if (ym.isNotEmpty) seenMonths.add(ym);
      groups.add((
        yearMonth: ym,
        monthIndex: i,
        stop: stop,
        sessions: sessionsByMonth[ym] ?? const [],
      ));
    }
    final extraMonths = sessionsByMonth.keys
        .where((ym) => !seenMonths.contains(ym))
        .toList()
      ..sort();
    for (final ym in extraMonths) {
      groups.add((
        yearMonth: ym,
        monthIndex: null,
        stop: null,
        sessions: sessionsByMonth[ym] ?? const [],
      ));
    }

    if (groups.isEmpty) {
      return ListView(
        primary: false,
        padding: EdgeInsets.fromLTRB(4, 4, 4, 16 + widget.bottomInset),
        children: [
          if (_c.loadingPanel ||
              _c.loadingSessions ||
              _c.panelError != null ||
              _c.sessionsError != null)
            HistoryRawStateBanner(
              isLoading: _c.loadingPanel || _c.loadingSessions,
              error: _c.panelError ?? _c.sessionsError,
              onRetry: () {
                if (_c.access.months && _c.monthStops.isEmpty) {
                  unawaited(_c.openPath(
                    'months',
                    preserveStep: _c.preservingMonth,
                    preview: !widget.drillDown || !_c.twoColumns,
                  ));
                }
                if (_c.access.resolve && _c.access.history) {
                  unawaited(_c.loadSessions());
                }
              },
            )
          else
            _caption(s.historyCosmosNoStops),
        ],
      );
    }

    Widget buildDetail() => _c.showingSession
        ? _stops(context)
        : _monthDetail(context, fullMonth: fullMonth);

    if (widget.drillDown && _c.sidebar.selectedItemId != null) {
      return buildDetail();
    }

    Widget buildSidebar() {
      return CustomScrollView(
        primary: false,
        slivers: [
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(4, 4, 4, 4),
            sliver: SliverList.builder(
              itemCount: groups.length,
              itemBuilder: (context, groupIndex) {
                final group = groups[groupIndex];
                final stop = group.stop;
                final month = stop?.month;
                final date = group.yearMonth.isEmpty
                    ? null
                    : parseCalendarDateUtc('${group.yearMonth}-01');
                final yearText = date != null
                    ? '${date.year}'
                    : group.yearMonth.split('-').first;
                final monthText = date != null
                    ? shortMonth.format(date)
                    : group.yearMonth.isNotEmpty
                    ? group.yearMonth
                    : stop != null
                    ? _title(stop.fileId)
                    : '';
                final monthAnalyzed =
                    group.monthIndex != null &&
                    _c.isMonthAnalyzed(group.monthIndex!);
                final monthSelected =
                    monthAnalyzed &&
                    !_c.showingSession &&
                    group.monthIndex == _c.stop;
                final label = [
                  if (date != null) fullMonth.format(date) else monthText,
                  if (month != null) s.historyPlaysCount(month.plays),
                ].join(', ');
                final disabledColor = theme.resources.textFillColorDisabled;
                final tileColor = !monthAnalyzed
                    ? theme.resources.cardBackgroundFillColorSecondary
                    : monthSelected
                    ? m.accent.withValues(alpha: 0.22)
                    : theme.resources.cardBackgroundFillColorDefault;
                return Padding(
                  padding: EdgeInsets.only(
                    bottom: groupIndex + 1 < groups.length ? 16 : 0,
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (stop != null && group.monthIndex != null)
                        Align(
                          alignment: AlignmentDirectional.centerStart,
                          child: HistoryEntrance(
                            index: groupIndex < 8 ? groupIndex : 0,
                            key: ValueKey((
                              'month',
                              month?.yearMonth ?? stop.fileId,
                            )),
                            child: HistoryStatTile(
                              size: 70,
                              fillColor: tileColor,
                              padding: const EdgeInsets.all(6),
                              alignment: AlignmentDirectional.bottomEnd,
                              label: monthAnalyzed
                                  ? label
                                  : '$label, ${s.historyCosmosAnalyze}',
                              tooltip: monthAnalyzed
                                  ? label
                                  : s.historyCosmosAnalyze,
                              selected: monthSelected,
                              onPressed: monthAnalyzed
                                  ? () {
                                      if (_scroll.hasClients) _scroll.jumpTo(0);
                                      _c.selectMonth(
                                        group.monthIndex!,
                                        openDetail: widget.drillDown,
                                      );
                                      if (widget.overlay && !widget.drillDown) {
                                        _c.sidebar.collapseAll();
                                      }
                                    }
                                  : null,
                              child: Column(
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: CrossAxisAlignment.end,
                                children: [
                                  if (yearText.isNotEmpty)
                                    Text(
                                      yearText,
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: m.type(
                                        10,
                                        color: !monthAnalyzed
                                            ? disabledColor
                                            : monthSelected
                                            ? m.accent
                                            : m.muted,
                                        tabular: true,
                                        height: 1.1,
                                      ),
                                    ),
                                  Text(
                                    monthText,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: m.type(
                                      13,
                                      weight: monthSelected
                                          ? FontWeight.w600
                                          : FontWeight.w500,
                                      color: !monthAnalyzed
                                          ? disabledColor
                                          : monthSelected
                                          ? m.accent
                                          : m.ink,
                                      height: 1.15,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        )
                      else if (monthText.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 4,
                            vertical: 4,
                          ),
                          child: Text(
                            date != null ? fullMonth.format(date) : monthText,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: m.type(
                              13,
                              weight: FontWeight.w600,
                              color: m.muted,
                              height: 1.2,
                            ),
                          ),
                        ),
                      if (group.sessions.isNotEmpty) ...[
                        const SizedBox(height: 4),
                        for (final session in group.sessions)
                          _PanelLinkRow(
                            key: ValueKey(('session', session.sessionId)),
                            title: _sessionDayTime(
                              session.localDate,
                              session.startedAt,
                            ),
                            selected: _c.pathId == session.sessionId,
                            onPressed: () {
                              if (_scroll.hasClients) _scroll.jumpTo(0);
                              unawaited(
                                _c.openPath(
                                  session.sessionId,
                                  preview: !widget.drillDown,
                                ),
                              );
                            },
                          ),
                      ],
                    ],
                  ),
                );
              },
            ),
          ),
          if (_c.loadingSessions || _c.sessionsError != null)
            SliverPadding(
              padding: const EdgeInsets.symmetric(horizontal: 4),
              sliver: SliverToBoxAdapter(
                child: HistoryRawStateBanner(
                  isLoading: _c.loadingSessions,
                  error: _c.sessionsError,
                  onRetry: _c.loadSessions,
                ),
              ),
            ),
          SliverToBoxAdapter(child: SizedBox(height: 28 + widget.bottomInset)),
        ],
      );
    }

    if (widget.drillDown) return buildSidebar();
    return LayoutBuilder(
      builder: (context, limits) {
        final split =
            !widget.overlay &&
            limits.maxWidth >= 330 &&
            MediaQuery.textScalerOf(context).scale(15) <= 22;
        final detail = buildDetail();
        if (split) {
          final colWidth = math.min(156.0, limits.maxWidth * .35);
          return Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SizedBox(width: colWidth, child: buildSidebar()),
              const SizedBox(width: 24),
              Expanded(child: detail),
            ],
          );
        }
        final available = limits.maxHeight * .38;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ConstrainedBox(
              constraints: BoxConstraints(maxHeight: available),
              child: buildSidebar(),
            ),
            const SizedBox(height: 12),
            Expanded(child: detail),
          ],
        );
      },
    );
  }

  Widget _monthDetail(BuildContext context, {required DateFormat fullMonth}) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    if (_c.stops.isEmpty || _c.stop < 0 || _c.stop >= _c.stops.length) {
      if (_c.loadingPanel || _c.panelError != null) {
        return ListView(
          primary: false,
          padding: EdgeInsets.fromLTRB(4, 4, 4, 16 + widget.bottomInset),
          children: [
            HistoryRawStateBanner(
              isLoading: _c.loadingPanel,
              error: _c.panelError,
              onRetry: () => _c.openPath(
                'months',
                preserveStep: _c.stops.isNotEmpty || _c.preservingMonth,
                preview: !widget.drillDown || !_c.twoColumns,
              ),
            ),
          ],
        );
      }
      return const SizedBox.shrink();
    }
    final activeStop = _c.stops[_c.stop];
    final month = activeStop.month;
    final date = month == null
        ? null
        : parseCalendarDateUtc('${month.yearMonth}-01');
    final heading = date != null
        ? fullMonth.format(date)
        : month?.yearMonth ?? _title(activeStop.fileId);
    final trackIds = <int>[
      activeStop.fileId,
      for (final nearbyIndex in _c.nearby)
        if (_c.map.id(nearbyIndex) != activeStop.fileId)
          _c.map.id(nearbyIndex),
    ];
    return CustomScrollView(
      controller: _scroll,
      slivers: [
        SliverPadding(
          padding: const EdgeInsets.fromLTRB(8, 4, 8, 10),
          sliver: SliverToBoxAdapter(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  heading,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: m.type(18, weight: FontWeight.w400, height: 1.2),
                ),
                if (month != null)
                  Text(
                    s.historyPlaysCount(month.plays),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: m.type(12, color: m.muted, height: 1.3),
                  ),
              ],
            ),
          ),
        ),
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 4),
          sliver: SliverList.builder(
            itemCount: trackIds.length,
            itemBuilder: (context, i) {
              final id = trackIds[i];
              final isSelected = id == _c.map.id(_c.selected);
              final row = _PanelTrackRow(
                number: i + 1,
                title: _title(id),
                subtitle: _c.artist(id),
                selected: isSelected,
                onPressed: () {
                  final mapIndex = _c.map.indexOf(id);
                  if (mapIndex != null) {
                    _c.select(mapIndex);
                    if (widget.overlay) _c.sidebar.collapseAll();
                  }
                },
              );
              final key = ValueKey(('month_track', id));
              final child = i < 8
                  ? HistoryEntrance(index: i, key: key, child: row)
                  : KeyedSubtree(key: key, child: row);
              return i + 1 < trackIds.length
                  ? Padding(padding: const EdgeInsets.only(bottom: 4), child: child)
                  : child;
            },
          ),
        ),
        if (_c.loadingPanel || _c.panelError != null)
          SliverPadding(
            padding: const EdgeInsets.symmetric(horizontal: 4),
            sliver: SliverToBoxAdapter(
              child: HistoryRawStateBanner(
                isLoading: _c.loadingPanel,
                error: _c.panelError,
                onRetry: () => _c.openPath(
                  'months',
                  preserveStep: _c.stops.isNotEmpty || _c.preservingMonth,
                  preview: !widget.drillDown || !_c.twoColumns,
                ),
              ),
            ),
          ),
        SliverToBoxAdapter(child: SizedBox(height: 28 + widget.bottomInset)),
      ],
    );
  }

  Widget _paths(
    BuildContext context, {
    required bool sessions,
    Widget? header,
  }) {
    final s = S.of(context);
    final count = sessions ? _c.sessions?.length : _c.playlists?.length;
    if (count == null || count == 0) {
      return ListView(
        primary: false,
        padding: EdgeInsets.fromLTRB(4, 4, 4, 16 + widget.bottomInset),
        children: [
          ?header,
          if (!sessions && !_c.access.playlists)
            _caption(s.historyRoutesUnavailable)
          else if (count == null)
            HistoryRawStateBanner(
              isLoading: _c.loadingPanel,
              error: _c.panelError,
              onRetry: _c.loadPanel,
            )
          else
            _caption(
              sessions ? s.historyNoDataForPeriod : s.historyCosmosNoRoutes,
            ),
        ],
      );
    }
    if (widget.drillDown && _c.sidebar.selectedItemId != null) {
      return _stops(context);
    }
    Widget option(int index, {bool inline = false}) {
      final session = sessions ? _c.sessions![index] : null;
      final playlist = sessions ? null : _c.playlists![index];
      final id = session?.sessionId ?? '${playlist!.id}';
      final label =
          playlist?.name ??
          '${_date(session!.localDate)}, ${historyRecordedTime(session.startedAt)}';
      return _PanelLinkRow(
        title: label,
        inline: inline,
        selected: _c.pathId == id,
        onPressed: () {
          if (_scroll.hasClients) _scroll.jumpTo(0);
          unawaited(_c.openPath(id, preview: !widget.drillDown));
        },
      );
    }

    final options = CustomScrollView(
      primary: false,
      slivers: [
        if (header != null)
          SliverPadding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
            sliver: SliverToBoxAdapter(child: header),
          ),
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
          sliver: SliverList.builder(
            itemCount: count,
            itemBuilder: (context, i) => option(i),
          ),
        ),
        SliverToBoxAdapter(child: SizedBox(height: 28 + widget.bottomInset)),
      ],
    );
    if (widget.drillDown) return options;
    return LayoutBuilder(
      builder: (context, limits) {
        final split =
            !widget.overlay &&
            limits.maxWidth >= 330 &&
            MediaQuery.textScalerOf(context).scale(15) <= 22;
        final rows = _stops(context);
        if (split) {
          return Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SizedBox(
                width: math.min(156, limits.maxWidth * .35),
                child: options,
              ),
              const SizedBox(width: 24),
              Expanded(child: rows),
            ],
          );
        }
        // A short list wraps above the stops. Reserve whole touch rows when
        // possible so the last visible date does not run into the stops.
        // Large catalogs keep a bounded, virtualized list.
        final wrap = count <= 24 && header == null;
        final rowHeight = math.max(
          historyActionExtent,
          MediaQuery.textScalerOf(context).scale(15) * 8 / 3 + 8,
        );
        final available = limits.maxHeight * .38;
        final height = wrap && available >= rowHeight
            ? (available / rowHeight).floor() * rowHeight
            : available;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ConstrainedBox(
              constraints: BoxConstraints(maxHeight: height),
              child: wrap
                  ? SingleChildScrollView(
                      primary: false,
                      child: Wrap(
                        spacing: 20,
                        children: [
                          for (var i = 0; i < count; i++)
                            SizedBox(
                              height: rowHeight,
                              child: option(i, inline: true),
                            ),
                        ],
                      ),
                    )
                  : options,
            ),
            const SizedBox(height: 12),
            Expanded(child: rows),
          ],
        );
      },
    );
  }

  double _inlineHeaderHeight(bool hasHeader) {
    if (!hasHeader) return 0;
    final box = _headerKey.currentContext?.findRenderObject();
    if (box is RenderBox && box.hasSize) {
      _headerHeight = box.size.height;
    }
    return _headerHeight;
  }

  void _revealStep(double extent, {required bool hasHeader}) {
    final target = (_c.pathId, _c.stop, extent, hasHeader);
    if (_c.stops.isEmpty || _visibleStep == target) return;
    _visibleStep = target;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scroll.hasClients || _visibleStep != target) return;
      final p = _scroll.position;
      final start = _inlineHeaderHeight(hasHeader) + target.$2 * extent;
      if (start >= p.pixels &&
          start + extent <= p.pixels + p.viewportDimension) {
        return;
      }
      final offset = (start - (p.viewportDimension - extent) / 2).clamp(
        0.0,
        p.maxScrollExtent,
      );
      if (MediaQuery.disableAnimationsOf(context) ||
          MediaQuery.accessibleNavigationOf(context)) {
        _scroll.jumpTo(offset);
      } else {
        _scroll.animateTo(
          offset,
          duration: const Duration(milliseconds: 220),
          curve: Curves.easeOutCubic,
        );
      }
    });
  }

  Widget _stops(BuildContext context, {Widget? header}) {
    final s = S.of(context);
    final scale = MediaQuery.textScalerOf(context);
    const rowGap = 4.0;
    final rowHeight = math.max(
      historyActionExtent,
      scale.scale(18) * 1.25 + scale.scale(13) * 1.35 + 1 + 2 + 4,
    );
    final extent = rowHeight + rowGap;
    final monthFormat = DateFormat.yMMMM(verifiedHistoryDateLocale(context));
    _revealStep(extent, hasHeader: header != null);
    final path = _c.pathId;
    return CustomScrollView(
      controller: _scroll,
      slivers: [
        if (header != null)
          SliverPadding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
            sliver: SliverToBoxAdapter(
              child: KeyedSubtree(key: _headerKey, child: header),
            ),
          ),
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
          sliver: SliverFixedExtentList.builder(
            itemExtent: extent,
            itemCount: _c.stops.length,
            itemBuilder: (context, index) {
              final stop = _c.stops[index];
              final month = stop.month;
              final date = month == null
                  ? null
                  : parseCalendarDateUtc('${month.yearMonth}-01');
              final analyzed = _c.isStopAnalyzed(index);
              final row = _PanelTrackRow(
                number: index + 1,
                title: date == null
                    ? _title(stop.fileId)
                    : monthFormat.format(date),
                subtitle: month == null
                    ? _c.artist(stop.fileId)
                    : s.historyPlaysCount(month.plays),
                selected: analyzed && index == _c.stop,
                disabledTooltip: analyzed ? null : s.historyCosmosAnalyze,
                onPressed: analyzed
                    ? () {
                        _c.selectStop(index);
                        if (widget.overlay) _c.sidebar.collapseAll();
                      }
                    : null,
              );
              // Never fade in every new row while scrolling a long playlist.
              final key = ValueKey((path, index));
              final child = index < 8
                  ? HistoryEntrance(index: index, key: key, child: row)
                  : KeyedSubtree(key: key, child: row);
              return Padding(
                padding: const EdgeInsets.only(bottom: rowGap),
                child: child,
              );
            },
          ),
        ),
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 4),
          sliver: SliverToBoxAdapter(
            child: _c.loadingPanel || _c.panelError != null
                ? HistoryRawStateBanner(
                    isLoading: _c.loadingPanel,
                    error: _c.panelError,
                    onRetry:
                        path == null ||
                            (_c.sidebar.mode == CosmosSidebarMode.journeys &&
                                _c.bySession &&
                                _c.sessions == null)
                        ? _c.loadPanel
                        : () => _c.openPath(
                            path,
                            // Only a failed playlist page has a continuation.
                            // A lens refresh leaves old month markers visible.
                            append: _c.hasMore,
                            preserveStep:
                                path == 'months' &&
                                (_c.stops.isNotEmpty || _c.preservingMonth),
                            preview: !widget.drillDown || !_c.twoColumns,
                          ),
                  )
                : _c.hasMore && path != null
                ? _PanelLinkRow(
                    title: s.historyCosmosLoadMore,
                    onPressed: () => _c.openPath(
                      path,
                      append: true,
                      preview: !widget.drillDown,
                    ),
                  )
                : _c.stops.isEmpty
                ? _caption(s.historyCosmosNoStops)
                : const SizedBox.shrink(),
          ),
        ),
        SliverToBoxAdapter(child: SizedBox(height: 28 + widget.bottomInset)),
      ],
    );
  }
}

class _TraitRow extends StatelessWidget {
  const _TraitRow({
    required this.name,
    required this.value,
    required this.onChanged,
  });
  final String name;
  final int value;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final theme = FluentTheme.of(context);
    final strokeColor = theme.resources.controlStrokeColorDefault;
    Widget option(
      int v,
      String label,
      IconData icon, {
      required BorderRadiusGeometry borderRadius,
    }) {
      final active = v == value;
      final actionLabel = '$name, $label';
      final shape = WidgetStatePropertyAll<OutlinedBorder>(
        RoundedRectangleBorder(
          borderRadius: borderRadius,
          side: BorderSide.none,
        ),
      );
      final buttonStyle = ButtonStyle(
        padding: const WidgetStatePropertyAll(EdgeInsets.zero),
        shape: shape,
      );
      final checkedColor = v == 1 ? m.accent : m.down;
      final checkedStyle = buttonStyle.copyWith(
        backgroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.pressed)) {
            return checkedColor.withValues(alpha: 0.8);
          }
          if (states.contains(WidgetState.hovered)) {
            return checkedColor.withValues(alpha: 0.9);
          }
          return checkedColor;
        }),
        foregroundColor: WidgetStatePropertyAll(historyOnColor(checkedColor)),
      );
      return Semantics(
        label: actionLabel,
        hint: s.historyCosmosSteerHint,
        selected: active,
        button: true,
        child: Tooltip(
          message: actionLabel,
          child: SizedBox(
            width: 26,
            height: 24,
            child: ToggleButton(
              checked: active,
              onChanged: (_) => onChanged(v),
              style: ToggleButtonThemeData(
                checkedButtonStyle: checkedStyle,
                uncheckedButtonStyle: buttonStyle,
              ),
              child: Icon(icon, size: 13),
            ),
          ),
        ),
      );
    }

    final plusButton = option(
      1,
      s.historyCosmosFavor,
      Symbols.add,
      borderRadius: const BorderRadiusDirectional.horizontal(
        start: Radius.circular(4),
      ),
    );
    final minusButton = option(
      -1,
      s.historyCosmosAvoid,
      Symbols.remove,
      borderRadius: const BorderRadiusDirectional.horizontal(
        end: Radius.circular(4),
      ),
    );
    final pair = Container(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(4),
        border: Border.all(color: strokeColor, width: 1),
      ),
      clipBehavior: Clip.antiAlias,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          plusButton,
          Container(width: 1, height: 24, color: strokeColor),
          minusButton,
        ],
      ),
    );
    // Each option already speaks its trait and direction together.
    final title = ExcludeSemantics(
      child: Text(
        name,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: m.type(15),
      ),
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: LayoutBuilder(
        builder: (context, limits) {
          if (limits.maxWidth < 55 + 40) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              spacing: 4,
              children: [title, pair],
            );
          }
          return Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              Expanded(child: title),
              const SizedBox(width: 8),
              pair,
            ],
          );
        },
      ),
    );
  }
}

class _PanelTrackRow extends StatelessWidget {
  const _PanelTrackRow({
    required this.number,
    required this.title,
    this.onPressed,
    this.subtitle,
    this.selected,
    this.disabledTooltip,
  });

  final int number;
  final String title;
  final String? subtitle;
  final bool? selected;
  final VoidCallback? onPressed;
  final String? disabledTooltip;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final theme = FluentTheme.of(context);
    final isSelected = selected == true && onPressed != null;
    final label = [
      '$number',
      title,
      if (subtitle?.isNotEmpty ?? false) subtitle!,
    ].join(', ');
    final decoration = m.highContrast && isSelected
        ? TextDecoration.underline
        : null;
    final content = Padding(
      padding: const EdgeInsets.only(top: 2, bottom: 4),
      child: HistoryTrackRow(
        rank: number,
        title: title,
        subtitle: subtitle,
        highlighted: isSelected,
        highlightColor: m.accent,
        highlightTitle: isSelected,
        disabled: onPressed == null,
        disabledColor: theme.resources.textFillColorDisabled,
        decoration: decoration,
      ),
    );
    if (onPressed == null) {
      final tip = disabledTooltip ?? S.of(context).historyCosmosAnalyze;
      return Semantics(
        enabled: false,
        label: '$label, $tip',
        excludeSemantics: true,
        child: Tooltip(
          message: tip,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: historyActionExtent),
            child: content,
          ),
        ),
      );
    }
    return HistoryAction(
      label: label,
      tooltip: label,
      selected: selected,
      onPressed: onPressed!,
      showHoverDecoration: false,
      child: content,
    );
  }
}

class _PanelLinkRow extends StatefulWidget {
  const _PanelLinkRow({
    super.key,
    required this.title,
    required this.onPressed,
    this.selected,
    this.inline = false,
  });

  final String title;
  final bool? selected;
  final bool inline;
  final VoidCallback onPressed;

  @override
  State<_PanelLinkRow> createState() => _PanelLinkRowState();
}

class _PanelLinkRowState extends State<_PanelLinkRow> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final selected = widget.selected == true;
    final color = selected
        ? m.accent
        : _hover
        ? m.ink
        : m.secondary;
    final decoration = m.highContrast && selected
        ? TextDecoration.underline
        : null;
    return HistoryAction(
      label: widget.title,
      tooltip: widget.title,
      selected: widget.selected,
      onPressed: widget.onPressed,
      showHoverDecoration: false,
      onHover: (v) => setState(() => _hover = v),
      child: Align(
        alignment: AlignmentDirectional.centerStart,
        widthFactor: widget.inline ? 1 : null,
        heightFactor: 1,
        child: Padding(
          padding: EdgeInsets.symmetric(vertical: widget.inline ? 4 : 6),
          child: Text(
            widget.title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: m
                .type(14, color: color, height: 4 / 3)
                .copyWith(decoration: decoration),
          ),
        ),
      ),
    );
  }
}
