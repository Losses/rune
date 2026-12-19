import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/router_path.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'details/history_detail_state.dart';
import 'details/history_detail_widgets.dart';
import 'details/history_volumes.dart';
import 'history_entity_flyout.dart';
import 'history_route_parameters.dart';
import 'widgets/history_charts.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';

/// Interactive calendar, selected-day log and ranked listening days.
class HistoryCalendarPage extends StatefulWidget {
  const HistoryCalendarPage({super.key});

  @override
  State<HistoryCalendarPage> createState() => _HistoryCalendarPageState();
}

class _HistoryCalendarPageState
    extends HistoryDetailState<HistoryCalendarPage, HistoryCalendarPayload> {
  final _dayAnchor = GlobalKey();
  final _dayFocus = FocusNode();
  final _monthFocus = FocusNode();
  final _pickerKey = GlobalKey();
  final _gridKey = GlobalKey();
  final _byMonth = <DateTime, List<HistoryCalendarDayCell>>{};
  final _years = <int>[];
  bool _initialRequest = true;
  bool _keepSelection = false;
  HistoryPeriodScope? _lastScope;
  int? _lastLibrary;
  HistoryRange? _range;
  late DateTime _month;
  late int _year;
  String? _date;
  bool _showMonth = false;
  int _plays = 0;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_lastScope != null &&
        (_lastScope != activeScope ||
            _lastLibrary != activeLibraryGeneration)) {
      _initialRequest = false;
    }
    _lastScope = activeScope;
    _lastLibrary = activeLibraryGeneration;
  }

  @override
  void dispose() {
    _dayFocus.dispose();
    _monthFocus.dispose();
    super.dispose();
  }

  // The compact and full calendar replace one another. Return focus to
  // the corresponding month or day instead of starting at the page header.
  void _toggleMonth(DateTime? month) {
    setState(() {
      _showMonth = month != null;
      if (month != null) _month = month;
    });
    final target = _showMonth ? _dayFocus : _monthFocus;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || target.context == null || !target.canRequestFocus) return;
      target.requestFocus();
      final picker = _pickerKey.currentContext;
      if (_showMonth && picker != null) {
        // Reveal the whole grid, including the readout and the month controls.
        // The focused first week can already be visible near the bottom edge.
        final reduced =
            MediaQuery.disableAnimationsOf(picker) ||
            MediaQuery.accessibleNavigationOf(picker);
        final height = Scrollable.maybeOf(
          picker,
          axis: Axis.vertical,
        )?.position.viewportDimension;
        final clipped = height != null && picker.size!.height > height;
        // The grid anchor lives outside the entrance translation. Its final
        // position is valid even on the first frame of the transition.
        final anchor = clipped ? _gridKey.currentContext : picker;
        if (anchor == null) return;
        Scrollable.ensureVisible(
          anchor,
          alignment: clipped ? 0 : .05,
          duration: reduced ? Duration.zero : const Duration(milliseconds: 300),
          curve: HistoryMetro.ease,
        );
        return;
      }
      Scrollable.ensureVisible(
        target.context!,
        alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtStart,
      );
    });
  }

  @override
  String get reportTitle => S.of(context).historyDays;

  @override
  HistoryDeepPageKind get kind => kindFor(activeScope!, today);

  @override
  HistoryDeepPageKind kindFor(
    HistoryPeriodScope scope,
    String todayLocalDate,
  ) {
    final range = currentHistoryRange(scope, todayLocalDate);
    _keepSelection = report != null && _byMonth.isNotEmpty;
    if (_keepSelection) {
      final current = parseCalendarDateUtc(_date);
      return HistoryDeepPageKindCalendar(
        selectedDate:
            current != null && _inRange(current, range) ? _date : null,
      );
    }
    final parameter = _initialRequest
        ? extractHistoryRouteParameter<HistoryCalendarParameter>(
            ModalRoute.of(context)?.settings.arguments ?? $router.parameter,
          )
        : null;
    final provider = context.read<HistoryScopeProvider>();
    final selected = parameter?.selectedDate ?? provider.selectedCalendarDate;
    final target = parseCalendarDateUtc(selected);
    _date = target != null && _inRange(target, range) ? selected : null;
    return HistoryDeepPageKindCalendar(selectedDate: _date);
  }

  bool _inRange(DateTime date, [HistoryRange? range]) {
    final bounds = range ?? _range;
    return bounds == null ||
        (!date.isBefore(bounds.start) && !date.isAfter(bounds.end));
  }

  @override
  HistoryCalendarPayload unwrap(HistoryDeepPagePayload payload) =>
      (payload as HistoryDeepPagePayloadCalendar).value;

  @override
  bool hasEntries(HistoryCalendarPayload report) => _byMonth.isNotEmpty;

  @override
  void onReportLoaded(HistoryCalendarPayload data) {
    _range = currentHistoryRange(activeScope!, today);
    _initialRequest = false;
    _plays = 0;
    _byMonth.clear();
    _years.clear();
    String? latest;
    for (final day in data.days) {
      final date = parseCalendarDateUtc(day.localDate);
      if (date == null || day.plays <= 0) continue;
      final month = DateTime.utc(date.year, date.month);
      (_byMonth[month] ??= []).add(day);
      _plays += day.plays;
      if (latest == null || latest.compareTo(day.localDate) < 0) {
        latest = day.localDate;
      }
    }
    if (latest == null) return;
    _years.addAll(_byMonth.keys.map((m) => m.year).toSet().toList()..sort());
    final target = parseCalendarDateUtc(_date);
    final explicit = target != null && _inRange(target);
    // A play may finish while the user is inspecting a different month.
    // Preserve that viewport, including any selection made during the query.
    if (_keepSelection && explicit && _months.contains(_month)) {
      return;
    }
    final selected = explicit ? target : parseCalendarDateUtc(latest)!;
    _date = formatLocalDate(selected);
    _year = selected.year;
    _month = DateTime.utc(selected.year, selected.month);
    _showMonth = explicit;
    if (explicit && !_keepSelection) revealHistoryDetail(_dayAnchor);
  }

  // Keep at most twelve month painters mounted for long histories.
  List<DateTime> get _months {
    final range = _range;
    var first = DateTime.utc(_year);
    var last = DateTime.utc(_year, 12);
    if (range != null) {
      final from = DateTime.utc(range.start.year, range.start.month);
      final to = DateTime.utc(range.end.year, range.end.month);
      if ((to.year - from.year) * 12 + to.month - from.month < 12) {
        first = from;
        last = to;
      } else {
        if (first.isBefore(from)) first = from;
        if (last.isAfter(to)) last = to;
      }
    }
    return [
      for (
        var m = first;
        !m.isAfter(last);
        m = DateTime.utc(m.year, m.month + 1)
      )
        m,
    ];
  }

  void _selectDate(String date) {
    final parsed = parseCalendarDateUtc(date);
    if (parsed == null || !_inRange(parsed)) return;
    setState(() {
      _date = date;
      _month = DateTime.utc(parsed.year, parsed.month);
      _year = parsed.year;
    });
    context.read<HistoryScopeProvider>().setSelectedCalendarDate(date);
    revealHistoryDetail(_dayAnchor);
  }

  Future<HistorySelectedDayDetail> _loadDay(String date) async {
    // Only this day's log is needed after selecting a cell. Asking for the
    // entire history again makes an all-time calendar grow slower over time.
    final result = unwrap(
      await request(
        HistoryPeriodScopeCustom(startDate: date, endDate: date),
        HistoryDeepPageKindCalendar(selectedDate: date),
      ),
    );
    final selected = result.selectedDay;
    if (selected == null || selected.localDate != date) {
      throw StateError('Missing selected calendar day');
    }
    return selected;
  }

  Widget _picker(BuildContext context, List<DateTime> months) {
    final s = S.of(context);
    final locale = verifiedHistoryDateLocale(context);
    final title = DateFormat.yMMM(locale);
    final multiyear =
        (_years.length > 1 || (_years.isNotEmpty && !_years.contains(_year))) &&
        months.first.year == months.last.year;
    final full = _showMonth || (months.length == 1 && !multiyear);
    final hasControls = (full && months.length > 1) || multiyear;
    final layout = HistoryStageLayoutScope.of(context);
    final cell = ((layout.detailHeight - 300) ~/ 12 - 2).clamp(10, 18);
    final iconsOnly =
        !layout.isHorizontal &&
        layout.paneWidth < 142 + MediaQuery.textScalerOf(context).scale(104);
    int? boundary(DateTime month, DateTime? date) =>
        date != null && month.year == date.year && month.month == date.month
        ? date.day
        : null;
    Widget grid(DateTime month, {bool compact = false}) => HistoryMonthGrid(
      compact: compact,
      month: month,
      firstDay: boundary(month, _range?.start),
      lastDay: boundary(month, _range?.end),
      days: _byMonth[month] ?? const [],
      selected: _date,
      showTitle: compact || (!hasControls && !historyDetailStrip(context)),
      showReadout: !compact,
      onSelected: compact ? null : _selectDate,
      focusNode: compact ? null : _dayFocus,
    );
    int stepYear(bool next) {
      final index = _years.indexOf(_year);
      if (index != -1) {
        return _years[(index + (next ? 1 : -1)) % _years.length];
      }
      if (next) {
        for (final year in _years) {
          if (year > _year) return year;
        }
        return _years.first;
      }
      for (final year in _years.reversed) {
        if (year < _year) return year;
      }
      return _years.last;
    }
    Widget step(bool next) {
      final change = next ? 1 : -1;
      final monthIndex = months.indexOf(_month);
      final target = full
          ? months[((monthIndex == -1 ? 0 : monthIndex) + change) %
                months.length]
          : DateTime.utc(stepYear(next));
      final label = full
          ? '${next ? s.historyNextMonth : s.historyPreviousMonth}, ${DateFormat.yMMMM(locale).format(target)}'
          : '${next ? s.nextYear : s.previousYear}, ${target.year}';
      return HistoryAction(
        label: label,
        tooltip: label,
        onPressed: () {
          setState(() {
            if (full) {
              _month = target;
            } else {
              _year = target.year;
              _month = _months.first;
            }
          });
        },
        child: SizedBox.square(
          dimension: 44,
          child: Icon(
            next ? Symbols.chevron_right : Symbols.chevron_left,
            size: 22,
          ),
        ),
      );
    }

    return Column(
      key: _pickerKey,
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (hasControls)
          Wrap(
            alignment: WrapAlignment.start,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              step(false),
              if (full)
                HistoryAction(
                  label: '${s.historyCalendar}, ${_month.year}',
                  onPressed: () => _toggleMonth(null),
                  child: Padding(
                    padding: const EdgeInsets.all(8),
                    child: Wrap(
                      spacing: 6,
                      children: [
                        const Icon(Symbols.grid_view, size: 18),
                        if (!iconsOnly) Text(title.format(_month)),
                      ],
                    ),
                  ),
                )
              else
                Semantics(liveRegion: true, child: Text('$_year')),
              step(true),
            ],
          ),
        if (full)
          KeyedSubtree(
            key: _gridKey,
            child: HistoryEntrance(key: ValueKey(_month), child: grid(_month)),
          )
        else
          DetailGrid(
            maxColumns: 6,
            minWidth: layout.isHorizontal ? 7.0 * (cell + 2) - 6 : 112,
            spacing: layout.isHorizontal ? cell + 4.0 : 12,
            children: [
              for (final month in months)
                HistoryAction(
                  key: ValueKey(month),
                  label:
                      '${title.format(month)}, ${s.historyPlaysCount(_byMonth[month]?.fold<int>(0, (sum, item) => sum + item.plays) ?? 0)}',
                  hint: s.historyOpenCalendar,
                  focusNode: month == _month ? _monthFocus : null,
                  selected: month == _month,
                  onPressed: () => _toggleMonth(month),
                  child: grid(month, compact: true),
                ),
            ],
          ),
      ],
    );
  }

  Widget _days(BuildContext context, HistoryCalendarPayload report) {
    final s = S.of(context);
    final range = _range;
    final possible = range == null
        ? null
        : range.end.difference(range.start).inDays + 1;
    final months = _months;
    final strip = historyDetailStrip(context);
    final layout = HistoryStageLayoutScope.of(context);
    final cell = ((layout.detailHeight - 300) ~/ 12 - 2).clamp(10, 18);
    final calendarWidth = 6 * (7 * (cell + 2) - 2) + 5 * (cell + 4) + 50.0;
    final active = HistoryFigure(
      value: [report.activeDays, ?possible].join('/'),
      label: s.historyActiveDays,
      detail: report.previousActiveDays == null
          ? null
          : '${detailChange(report.activeDays - report.previousActiveDays!)} ${s.historyDays}, ${previousLabel(context)}',
      size: 42,
    );
    return DetailPane(
      title: reportTitle,
      width: months.length == 1 || _showMonth ? 440 : calendarWidth,
      summary: strip ? active : null,
      children: [
        DetailGrid(
          minWidth: 108,
          spacing: 30,
          children: [
            if (!strip) active,
            HistoryFigure(
              value: s.historyDaysCount(report.longestStreak),
              label: s.historyLongestStreak,
              size: 42,
            ),
            HistoryFigure(
              value: '${(_plays / math.max(1, report.activeDays)).round()}',
              label: s.historyActiveDayAverage,
              size: 42,
            ),
          ],
        ),
        if (report.bestGapDays > 0)
          DetailClaim(
            [
              s.historyLongestGap,
              s.historyDaysCount(report.bestGapDays),
              if (report.gapEndDate != null)
                historyDetailDate(context, report.gapEndDate!, short: true),
            ].join(', '),
          ),
        _picker(context, months),
      ],
    );
  }

  Widget _log(BuildContext context, HistorySelectedDayDetail day) {
    final s = S.of(context);
    if (day.plays == 0) return const HistoryRawStateBanner(isEmpty: true);
    final m = HistoryMetro.of(context);
    final layout = HistoryStageLayoutScope.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        DetailLabel(s.historyThisDay),
        const SizedBox(height: 20),
        Semantics(
          liveRegion: true,
          child: DetailGrid(
            minWidth: 130,
            spacing: 40,
            children: [
              HistoryFigure(
                value: '${day.plays}',
                label: s.historyPlays,
                size: 42,
              ),
              HistoryFigure(
                value: historyHours(context, day.listenedMs),
                spokenValue: historySpokenHours(context, day.listenedMs),
                label: s.historyListened,
                size: 42,
              ),
            ],
          ),
        ),
        const SizedBox(height: 30),
        HistoryColumns(
          label: s.historyHours,
          height: 90,
          items: [
            for (var hour = 0; hour < day.hourlyPlays.length; hour++)
              (
                label: hour.toString().padLeft(2, '0'),
                value: day.hourlyPlays[hour].toDouble(),
                description:
                    '${formatHourLabel(hour)}, ${s.historyPlaysCount(day.hourlyPlays[hour])}',
              ),
          ],
        ),
        const SizedBox(height: 10),
        DetailPager(
          itemCount: day.events.length,
          pageSize: layout.isHorizontal
              ? ((layout.detailHeight - 420) ~/ 48).clamp(3, 14)
              : 5,
          builder: (context, index) => _LogEntry(event: day.events[index]),
        ),
        HistoryAction(
          label:
              '${s.historyOpenInTimeline}, ${historyDetailDate(context, day.localDate)}',
          onPressed: () => $push(
            historyTimelineRoute,
            arguments: HistoryTimelineParameter(
              year: parseCalendarDateUtc(day.localDate)?.year,
              focusDate: day.localDate,
            ),
          ),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 12),
            child: Text(
              s.historyOpenInTimeline,
              style: m.type(16),
            ),
          ),
        ),
      ],
    );
  }

  Widget _biggest(BuildContext context, HistoryCalendarPayload report) {
    final s = S.of(context);
    final dates = report.biggestDays;
    return DetailPane(
      title: s.historyBiggestDays,
      children: [
        if (dates.isNotEmpty)
          DetailClaim(
            s.historyTopDay(
              historyDetailDate(context, dates.first.localDate, short: true),
              s.historyPlaysCount(dates.first.plays),
              (dates.first.plays * report.activeDays / math.max(_plays, 1))
                  .toStringAsFixed(1),
            ),
          ),
        DetailGrid(
          minWidth: 105,
          spacing: 10,
          children: [
            for (var i = 0; i < dates.length; i++)
              _DateLeaf(
                day: dates[i],
                lead: i == 0,
                selected: _date == dates[i].localDate,
                onPressed: () => _selectDate(dates[i].localDate),
              ),
          ],
        ),
      ],
    );
  }

  @override
  List<Widget> sections(BuildContext context, HistoryCalendarPayload report) {
    final date = _date!;
    final parsed = parseCalendarDateUtc(date)!;
    final initial = report.selectedDay;
    final hasPlays =
        _byMonth[DateTime.utc(parsed.year, parsed.month)]?.any(
          (d) => d.localDate == date,
        ) ??
        false;
    return [
      _days(context, report),
      DetailPane(
        key: _dayAnchor,
        title: historyDetailDate(
          context,
          date,
          short: HistoryStageLayoutScope.of(context).isHorizontal,
        ),
        width: 440,
        children: [
          if (!hasPlays)
            Semantics(
              liveRegion: true,
              child: Text(S.of(context).historyPlaysCount(0)),
            )
          else
            DetailLookup<HistorySelectedDayDetail>(
              key: ValueKey(date),
              report: report,
              initial: initial?.localDate == date ? initial : null,
              load: () => _loadDay(date),
              builder: _log,
            ),
        ],
      ),
      if (report.biggestDays.isNotEmpty) _biggest(context, report),
    ];
  }
}

/// Compact log entries retain the full playback outcome and source for
/// assistive technology, keyboard focus and touch-and-hold tooltips.
class _LogEntry extends StatelessWidget {
  const _LogEntry({required this.event});
  final HistoryDayEventEntry event;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final start = historyRecordedTime(event.startedAt);
    final duration = historyDuration(context, event.listenedMs);
    final outcome = historyOutcomeName(context, event.outcome);
    final source = historySourceName(context, event.sourceContext);
    final label = [
      start,
      event.title,
      event.artist,
      event.album,
      outcome,
      historySpokenDuration(context, event.listenedMs),
      source,
    ].where((s) => s.isNotEmpty).join(', ');
    final skipped = event.outcome == HistoryPlayOutcome.skipped;
    final caption = m.type(12, color: m.muted, tabular: true);
    return HistoryAction(
      label: label,
      tooltip: label,
      onPressed: () => showHistoryEntity(
        HistoryEntityParameter(
          kind: HistoryEntityKindSignal.track,
          key: event.trackKey,
          displayName: event.title,
          contextNote: event.artist,
        ),
      ),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final compact =
              constraints.maxWidth <
              MediaQuery.textScalerOf(context).scale(305);
          final title = Text(
            event.title,
            style: m.type(15),
            maxLines: compact ? 2 : 1,
            overflow: TextOverflow.ellipsis,
          );
          final artist = Text(
            event.artist,
            style: caption,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          );
          final stamp = Text(start, style: caption);
          final skip = Text(
            '$outcome $duration',
            style: m.type(12, color: m.down),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          );
          return Padding(
            padding: const EdgeInsets.symmetric(vertical: 5),
            child: compact
                ? Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [stamp, title, artist, if (skipped) skip],
                  )
                : Row(
                    spacing: 8,
                    children: [
                      stamp,
                      Expanded(flex: 3, child: title),
                      Expanded(flex: 2, child: artist),
                      if (skipped) Flexible(flex: 2, child: skip),
                    ],
                  ),
          );
        },
      ),
    );
  }
}

class _DateLeaf extends StatelessWidget {
  const _DateLeaf({
    required this.day,
    required this.lead,
    required this.selected,
    required this.onPressed,
  });

  final HistoryBiggestDayEntry day;
  final bool lead;
  final bool selected;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final date = parseCalendarDateUtc(day.localDate);
    final locale = verifiedHistoryDateLocale(context);
    final label = date == null
        ? day.localDate
        : '${DateFormat.MMM(locale).format(date)} ${DateFormat.E(locale).format(date)}';
    final background = lead ? m.accentFill : m.tile;
    final ink = lead ? (historyOnColor(background)) : m.ink;
    final count = S.of(context).historyPlaysCount(day.plays);
    final caption = m.type(
      12,
      color: lead ? ink : m.muted,
      height: 1.3,
      tabular: true,
    );
    return HistoryAction(
      label:
          '${historyDetailDate(context, day.localDate)}, $count, ${historySpokenHours(context, day.listenedMs)}',
      selected: selected,
      reveal: true,
      onPressed: onPressed,
      child: Container(
        constraints: const BoxConstraints(minHeight: 120),
        padding: const EdgeInsets.all(8),
        decoration: BoxDecoration(
          color: background,
          borderRadius: BorderRadius.circular(3),
          border: Border.all(
            color: selected ? ink : Colors.transparent,
            width: 2,
          ),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(label, style: caption),
            const SizedBox(height: 4),
            FittedBox(
              fit: BoxFit.scaleDown,
              child: Text(
                '${date?.day ?? '—'}',
                style: m.type(
                  46,
                  color: ink,
                  weight: FontWeight.w200,
                  height: 1,
                  tabular: true,
                ),
              ),
            ),
            Text(
              count,
              style: caption.copyWith(color: lead ? ink : m.secondary),
            ),
            Text(historyHours(context, day.listenedMs), style: caption),
          ],
        ),
      ),
    );
  }
}
