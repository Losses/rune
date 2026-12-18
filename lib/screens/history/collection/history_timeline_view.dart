import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:flutter/gestures.dart'
    show DragStartBehavior, PointerDeviceKind;
import 'package:intl/intl.dart' hide TextDirection;
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart'
    show HistoryTimelineDayEntry, HistoryTimelineResponse;
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/smooth_horizontal_scroll.dart';
import '../details/history_detail_widgets.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import 'history_picker.dart';
import 'history_timeline_day.dart';

/// One year is the storage unit. Adjacent years are fetched on first reveal.
typedef HistoryTimelineQuery =
    Future<HistoryTimelineResponse> Function({int? year});

class _Year {
  _Year(HistoryTimelineResponse data) {
    for (final entry in data.days) {
      final parsed = parseCalendarDateUtc(entry.localDate);
      if (parsed == null || parsed.year != data.year) continue;
      final month = months.putIfAbsent(
        parsed.month,
        () => <int, HistoryTimelineDayEntry>{},
      );
      month[parsed.day] = entry;
    }
  }

  final months = <int, Map<int, HistoryTimelineDayEntry>>{};
}

/// The Timeline's lazy month viewport. Landscape uses weeks as columns and
/// portrait uses weeks as rows. A very narrow display becomes a day list.
class HistoryTimelineView extends StatefulWidget {
  const HistoryTimelineView({
    super.key,
    required this.response,
    required this.horizontal,
    required this.initial,
    this.startOfYear = false,
    required this.focusDate,
    required this.today,
    required this.query,
  });

  final HistoryTimelineResponse response;
  final bool horizontal;
  final DateTime? initial;
  final bool startOfYear;
  final String? focusDate;
  final String today;
  final HistoryTimelineQuery query;

  @override
  State<HistoryTimelineView> createState() => _HistoryTimelineViewState();
}

class _HistoryTimelineViewState extends State<HistoryTimelineView> {
  late _Year _first;
  late List<int> _years;
  late List<DateTime> _months;
  // A whole year has different starting points in the ascending calendar
  // and descending day list. Only an actual month or day pins both views.
  late int _selectedYear = widget.response.year;
  int _yearJumpSeq = 0;
  DateTime? _visible;
  int get _visibleYear => _visible?.year ?? _selectedYear;
  final _pending = <int, Future<_Year>>{};

  @override
  void initState() {
    super.initState();
    _index();
    _visible =
        widget.initial ??
        (widget.startOfYear
            ? null
            : DateTime.utc(
                widget.response.year,
                _first.months.keys.fold(1, math.max),
              ));
  }

  @override
  void didUpdateWidget(HistoryTimelineView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (identical(oldWidget.response, widget.response)) return;
    _pending.clear();
    _index();
    if (!_years.contains(_visibleYear)) {
      _selectedYear = widget.response.year;
      _visible = null;
    }
  }

  void _index() {
    final primary = widget.response.year;
    _first = _Year(widget.response);
    _years = {...widget.response.availableYears, primary}.toList()..sort();
    final earliest = _first.months.keys.fold(12, math.min);
    final latest = _first.months.keys.fold(1, math.max);
    _months = [
      for (final year in _years)
        for (int month = 1; month <= 12; month++)
          if (year != primary ||
              _first.months.isEmpty ||
              ((year != _years.first || month >= earliest) &&
                  (year != _years.last || month <= latest)))
            DateTime.utc(year, month),
    ];
  }

  Future<_Year> _load(int year, int capacity) {
    final cached = _pending.remove(year);
    if (cached != null) return _pending[year] = cached;
    while (_pending.length >= capacity) {
      _pending.remove(_pending.keys.first);
    }
    return _pending[year] = widget.query(year: year).then(_Year.new);
  }

  Widget _year(int year, Widget Function(_Year) builder, {int capacity = 3}) {
    if (year == widget.response.year) return builder(_first);
    return FutureBuilder<_Year>(
      key: ValueKey(year),
      future: _load(year, capacity),
      builder: (context, snapshot) {
        if (snapshot.data case final result?) return builder(result);
        final waiting = snapshot.connectionState == ConnectionState.waiting;
        return SingleChildScrollView(
          child: HistoryRawStateBanner(
            isLoading: waiting || !snapshot.hasError,
            error: waiting ? null : snapshot.error,
            onRetry: () => setState(() {
              _pending.remove(year);
            }),
          ),
        );
      },
    );
  }

  Future<void> _chooseYear() async {
    final chosen = await $showModal<int>(
      context,
      (context, close) => HistoryPicker(
        title: S.of(context).historyChooseYear,
        onClose: () => close(null),
        child: DetailGrid(
          minWidth: 94,
          spacing: 6,
          children: [
            for (final year in _years.reversed)
              HistoryJumpTile(
                title: '$year',
                selected: _visibleYear == year,
                onPressed: () => close(year),
              ),
          ],
        ),
      ),
      name: 'history_timeline_year',
      dismissWithEsc: true,
      barrierDismissible: true,
      staysUsableWhenShrunk: false,
    );
    if (mounted && chosen != null) {
      setState(() {
        _selectedYear = chosen;
        _visible = null;
        _yearJumpSeq++;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scale = math.max(
      1.0,
      MediaQuery.textScalerOf(context).scale(16) / 16,
    );
    return LayoutBuilder(
      builder: (context, bounds) {
        final width = bounds.maxWidth;
        final height = bounds.maxHeight;
        if (!widget.horizontal &&
            (width < math.max(265, 185 * scale) || height < 166)) {
          return _year(
            _visibleYear,
            (data) => HistoryTimelineDayList(
              key: ValueKey(_visibleYear),
              year: _visibleYear,
              months: data.months,
              initial: _visible,
              focusDate: widget.focusDate,
              onYear: _chooseYear,
              onVisible: (date) => _visible = date,
            ),
          );
        }
        final compact = height < 660;
        final label = (compact ? 92 : 124) * scale;
        final cell = widget.horizontal
            ? ((height - label - 20 - 24) / 7).floorToDouble().clamp(22.0, 88.0)
            : (width - 24) / 7;
        // A full year spans at least 52 week cells. Keep partial years at
        // both edges too, so a wide viewport cannot evict its own requests
        // on every rebuild. Ordinary screens still cache just three years.
        final extent = widget.horizontal ? width : height;
        final capacity = 2 + (extent / (52 * cell)).ceil();
        return _MonthList(
          key: ValueKey(widget.horizontal),
          horizontal: widget.horizontal,
          cell: cell,
          compact: compact,
          scale: scale,
          initial: _visible ?? DateTime.utc(_selectedYear),
          selectedYear: _selectedYear,
          yearJumpSeq: _yearJumpSeq,
          months: _months,
          years: _years,
          today: widget.today,
          focusDate: widget.focusDate,
          year: (year, builder) => _year(year, builder, capacity: capacity),
          onChooseYear: _chooseYear,
          onVisible: (date) => _visible = date,
        );
      },
    );
  }
}

// Extrapolating from the visible months moves the end of the list whenever
// a six-week month or a year gap enters the viewport. We already measure
// the entire range for year navigation, even for months not yet built.
class _MonthDelegate extends SliverChildBuilderDelegate {
  const _MonthDelegate(
    super.builder, {
    required super.childCount,
    required this.extent,
  });

  final double extent;

  @override
  double estimateMaxScrollOffset(
    int firstIndex,
    int lastIndex,
    double leadingScrollOffset,
    double trailingScrollOffset,
  ) => extent;
}

class _MonthList extends StatefulWidget {
  const _MonthList({
    super.key,
    required this.horizontal,
    required this.cell,
    required this.compact,
    required this.scale,
    required this.initial,
    required this.selectedYear,
    required this.yearJumpSeq,
    required this.months,
    required this.years,
    required this.today,
    required this.focusDate,
    required this.year,
    required this.onChooseYear,
    required this.onVisible,
  });

  final bool horizontal;
  final double cell;
  final bool compact;
  final double scale;
  final DateTime initial;
  final int selectedYear;
  final int yearJumpSeq;
  final List<DateTime> months;
  final List<int> years;
  final String today;
  final String? focusDate;
  final Widget Function(int, Widget Function(_Year)) year;
  final VoidCallback onChooseYear;
  final ValueChanged<DateTime> onVisible;

  @override
  State<_MonthList> createState() => _MonthListState();
}

class _MonthListState extends State<_MonthList>
    with SingleTickerProviderStateMixin {
  late final SmoothScrollController _scroll;
  late final ValueNotifier<int> _active;
  late List<double> _offsets;
  late List<double> _yearStarts;
  final _yearPosition = ValueNotifier<double>(0);
  double _dragOrigin = 0;
  double _dragDistance = 0;

  // The sticky year rail and weekdays occupy 88px. The first month has a
  // 30px lead-in under the fading edge of the rail.
  static const _inset = 30.0;
  static const _rail = 88.0;
  double get _yearHeight => (_gridSide / 2).roundToDouble();

  double _gap(int i) =>
      i + 1 < widget.months.length &&
          widget.months[i].year != widget.months[i + 1].year
      ? 120
      : 40;
  double get _gridSide => 7 * widget.cell + 24;

  static int _weekCount(DateTime month) =>
      ((month.weekday - 1 + DateTime.utc(month.year, month.month + 1, 0).day) /
              7)
          .ceil();

  void _measure() {
    _offsets = [0];
    _yearStarts = [];
    for (final (i, month) in widget.months.indexed) {
      if (i == 0 || month.year != widget.months[i - 1].year) {
        _yearStarts.add(_offsets.last);
      }
      final side = _weekCount(month) * (widget.cell + 4) - 4;
      _offsets.add(
        _offsets.last +
            side +
            (widget.horizontal ? _gap(i) : 114 * widget.scale),
      );
    }
    _yearStarts.add(_offsets.last);
  }

  @override
  void initState() {
    super.initState();
    _measure();
    final target = DateTime.utc(widget.initial.year, widget.initial.month);
    final i = widget.months.indexWhere((month) => !month.isBefore(target));
    final index = i < 0 ? widget.months.length - 1 : i;
    _active = ValueNotifier(index);
    _yearPosition.value = widget.years
        .indexOf(widget.months[index].year)
        .toDouble();
    _scroll = SmoothScrollController(
      vsync: this,
      initialScrollOffset: _offsets[index],
      keepScrollOffset: false,
    )..addListener(_track);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (widget.focusDate != null && widget.horizontal) {
        _jump(index, immediate: true, center: true);
      }
      _track();
    });
  }

  @override
  void didUpdateWidget(_MonthList oldWidget) {
    super.didUpdateWidget(oldWidget);
    final resized =
        widget.cell != oldWidget.cell || widget.scale != oldWidget.scale;
    if (resized || !listEquals(widget.months, oldWidget.months)) {
      final previous = oldWidget.months[_active.value];
      final index = widget.months.indexOf(previous);
      final keep = index < 0
          ? _active.value.clamp(0, widget.months.length - 1)
          : index;
      final moved = _active.value != keep;
      _active.value = keep;
      _measure();
      if (!resized && !moved && index >= 0) return;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _jump(keep, immediate: true);
      });
    }
    if (widget.yearJumpSeq != oldWidget.yearJumpSeq) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _jumpYear(widget.selectedYear);
      });
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
    _active.dispose();
    _yearPosition.dispose();
    super.dispose();
  }

  // Reading lines are relative to the entire viewport, including the rail.
  double _readingLine(double fraction) =>
      (_scroll.position.viewportDimension + _rail + 40) * fraction -
      _rail -
      40 -
      _inset;

  int _interval(List<double> offsets, double point) {
    var lo = 0;
    var hi = offsets.length - 1;
    while (lo + 1 < hi) {
      final mid = (lo + hi) ~/ 2;
      if (offsets[mid] > point) {
        hi = mid;
      } else {
        lo = mid;
      }
    }
    return lo;
  }

  double _currentYearPosition() {
    final point = _scroll.offset + _readingLine(.45);
    final k = _interval(_yearStarts, point);
    final w = _yearStarts[k + 1] - _yearStarts[k];
    return k + ((point - _yearStarts[k]) / w).clamp(0.0, .999);
  }

  void _track() {
    if (!_scroll.hasClients || !_scroll.position.hasViewportDimension) return;
    final point =
        _scroll.offset +
        (widget.horizontal
            ? _readingLine(.4)
            : _scroll.position.viewportDimension * .23);
    var i = _interval(_offsets, point);
    if (widget.horizontal) {
      if (i + 1 < widget.months.length &&
          point > _offsets[i + 1] - _gap(i) / 2) {
        i++;
      }
      final year = _currentYearPosition();
      final k = year.floor();
      // During the final 15% of a year the next label rolls down into place.
      final t = ((year - k - .85) / .15).clamp(0.0, 1.0);
      _yearPosition.value = math.min(
        widget.years.length - 1.0,
        k + t * t * (3 - 2 * t),
      );
    }
    _active.value = i;
    widget.onVisible(widget.months[i]);
  }

  void _jump(int i, {bool immediate = false, bool center = false}) {
    if (!mounted || !_scroll.hasClients || i < 0 || i >= widget.months.length) {
      return;
    }
    final position = _scroll.position;
    final focus = center ? parseCalendarDateUtc(widget.focusDate) : null;
    final week = (widget.months[i].weekday - 2 + (focus?.day ?? 1)) ~/ 7;
    final lead = widget.horizontal
        ? _readingLine(.4)
        : position.viewportDimension * .23;
    final target = focus != null && widget.horizontal
        ? _offsets[i] +
              week * (widget.cell + 4) +
              widget.cell / 2 -
              _readingLine(.5)
        : i == 0
        ? 0.0
        : i == widget.months.length - 1
        ? position.maxScrollExtent
        : _offsets[i] - lead;
    final value = target.clamp(0.0, position.maxScrollExtent);
    if (immediate ||
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context) ||
        (value - position.pixels).abs() > 4 * position.viewportDimension) {
      _scroll.jumpTo(value);
    } else {
      _scroll.animateTo(
        value,
        duration: const Duration(milliseconds: 320),
        curve: HistoryMetro.ease,
      );
    }
  }

  void _jumpYear(int year) =>
      _jump(widget.months.indexWhere((date) => date.year == year));

  void _drag(double delta) {
    if (!_scroll.hasClients || _scroll.position.maxScrollExtent <= 0) return;
    _scroll.jumpTo(
      (_scroll.offset + delta).clamp(0.0, _scroll.position.maxScrollExtent),
    );
  }

  void _dragYear(DragUpdateDetails details) {
    if (!_scroll.hasClients) return;
    _dragDistance += details.delta.dy;
    final p = (_dragOrigin + _dragDistance / _yearHeight).clamp(
      0.0,
      widget.years.length - .001,
    );
    final year = p.floor();
    final span = _yearStarts[year + 1] - _yearStarts[year];
    _drag(
      _yearStarts[year] +
          (p - year) * span -
          _readingLine(.45) -
          _scroll.offset,
    );
  }

  Duration get _transition =>
      MediaQuery.disableAnimationsOf(context) ||
          MediaQuery.accessibleNavigationOf(context)
      ? Duration.zero
      : const Duration(milliseconds: 300);

  Color _dim(HistoryMetro m) =>
      m.highContrast ? m.secondary : m.ink.withValues(alpha: .22);

  Widget _yearButton(int index, bool active) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final year = widget.years[index];
    return HistoryAction(
      label: active
          ? '${s.historyChooseYear}, $year'
          : '${s.historyYears} $year',
      tooltip: active ? s.historyChooseYear : '$year',
      header: true,
      onPressed: active ? widget.onChooseYear : () => _jumpYear(year),
      child: Padding(
        padding: const EdgeInsets.only(bottom: 4),
        child: Align(
          alignment: Alignment.bottomCenter,
          child: RotatedBox(
            quarterTurns: 3,
            child: FittedBox(
              fit: BoxFit.scaleDown,
              child: AnimatedDefaultTextStyle(
                duration: _transition,
                curve: HistoryMetro.ease,
                style: m.type(
                  widget.compact ? 42 : 56,
                  height: 1,
                  weight: FontWeight.w200,
                  tracking: -.02,
                  color: active ? m.ink : _dim(m),
                ),
                child: Text('$year'),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _rollingYears() => MouseRegion(
    cursor: SystemMouseCursors.resizeUpDown,
    child: GestureDetector(
      excludeFromSemantics: true,
      dragStartBehavior: DragStartBehavior.down,
      onVerticalDragStart: (_) {
        _dragOrigin = _currentYearPosition();
        _dragDistance = 0;
      },
      onVerticalDragUpdate: _dragYear,
      child: ValueListenableBuilder<double>(
        valueListenable: _yearPosition,
        builder: (context, raw, _) {
          final p = raw.clamp(0.0, widget.years.length - 1.0);
          final first = p.floor();
          return Stack(
            children: [
              for (var i = first; i < widget.years.length && i < first + 3; i++)
                if ((i - p) * _yearHeight < _gridSide)
                  Positioned(
                    key: ValueKey(widget.years[i]),
                    bottom: (i - p) * _yearHeight,
                    left: 0,
                    right: 0,
                    height: _yearHeight,
                    child: _yearButton(i, p.round() == i),
                  ),
            ],
          );
        },
      ),
    ),
  );

  Widget _axis(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final horizontal = widget.horizontal;
    final locale = verifiedHistoryDateLocale(context);
    final symbols = DateFormat.E(locale).dateSymbols.NARROWWEEKDAYS;
    final labels = [
      for (var i = 0; i < 7; i++)
        SizedBox(
          width: horizontal ? 22 : widget.cell,
          height: horizontal ? widget.cell : 28,
          child: Align(
            alignment: horizontal
                ? AlignmentDirectional.centerStart
                : Alignment.center,
            child: FittedBox(
              fit: BoxFit.scaleDown,
              child: Text(
                symbols[(i + 1) % 7].toLowerCase(),
                style: m.type(12, color: m.muted),
              ),
            ),
          ),
        ),
    ];
    return HistoryEntrance(
      horizontal: horizontal,
      child: horizontal
          ? SizedBox(
              height: _gridSide,
              width: _rail,
              child: Row(
                children: [
                  SizedBox(width: 66, child: _rollingYears()),
                  ExcludeSemantics(
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: labels,
                    ),
                  ),
                ],
              ),
            )
          : Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                ValueListenableBuilder<int>(
                  valueListenable: _active,
                  builder: (context, i, _) {
                    final year = widget.months[i].year;
                    return SizedBox(
                      height: 48,
                      child: Align(
                        alignment: AlignmentDirectional.centerStart,
                        child: HistoryAction(
                          label: '${s.historyChooseYear}, $year',
                          tooltip: s.historyChooseYear,
                          header: true,
                          onPressed: widget.onChooseYear,
                          child: FittedBox(
                            fit: BoxFit.scaleDown,
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Text(
                                  '$year',
                                  style: m.type(
                                    38,
                                    height: 1,
                                    weight: FontWeight.w200,
                                    tracking: -.02,
                                  ),
                                ),
                                Icon(
                                  Symbols.expand_more,
                                  size: 24,
                                  color: m.muted,
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    );
                  },
                ),
                ExcludeSemantics(
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: labels,
                  ),
                ),
              ],
            ),
    );
  }

  Widget _month(BuildContext context, int i) {
    final date = widget.months[i];
    final horizontal = widget.horizontal;
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final locale = verifiedHistoryDateLocale(context);
    final title = DateFormat.yMMMM(locale).format(date);
    final visibleName =
        (horizontal ? DateFormat.MMM(locale) : DateFormat.MMMM(locale)).format(
          date,
        );
    return Padding(
      padding: EdgeInsetsDirectional.only(end: horizontal ? _gap(i) : 0),
      child: widget.year(date.year, (year) {
        final entries = year.months[date.month] ?? const {};
        final total = entries.values.fold(0, (sum, entry) => sum + entry.plays);
        final summary = entries.isEmpty
            ? s.historySilent
            : '${s.historyDaysCount(entries.length)}, ${s.historyPlaysCount(total)}';
        final label = MouseRegion(
          cursor: horizontal
              ? SystemMouseCursors.resizeLeftRight
              : MouseCursor.defer,
          child: GestureDetector(
            excludeFromSemantics: true,
            dragStartBehavior: DragStartBehavior.down,
            behavior: HitTestBehavior.opaque,
            onHorizontalDragUpdate: horizontal
                ? (d) => _drag(
                    d.delta.dx *
                        (Directionality.of(context) == TextDirection.rtl
                            ? 4
                            : -4),
                  )
                : null,
            child: Semantics(
              header: true,
              label: '$title, $summary',
              excludeSemantics: true,
              child: SizedBox(
                height:
                    (horizontal ? (widget.compact ? 92 : 124) : 90) *
                    widget.scale,
                child: Padding(
                  padding: EdgeInsets.only(
                    top: horizontal && !widget.compact ? 18 : 12,
                  ),
                  child: Align(
                    alignment: AlignmentDirectional.topStart,
                    child: FittedBox(
                      fit: BoxFit.scaleDown,
                      child: ValueListenableBuilder<int>(
                        valueListenable: _active,
                        builder: (context, selected, _) => Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            AnimatedDefaultTextStyle(
                              duration: _transition,
                              curve: HistoryMetro.ease,
                              style: m.type(
                                horizontal ? (widget.compact ? 56 : 72) : 42,
                                weight: FontWeight.w200,
                                tracking: -.03,
                                height: .9,
                                color: i == selected || !horizontal
                                    ? m.ink
                                    : _dim(m),
                              ),
                              child: Text(visibleName.toLowerCase()),
                            ),
                            const SizedBox(height: 6),
                            AnimatedOpacity(
                              duration: _transition,
                              curve: HistoryMetro.ease,
                              opacity: i == selected || !horizontal ? 1 : 0,
                              child: Text(
                                summary,
                                style: m.type(
                                  12,
                                  color: m.muted,
                                  tabular: true,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        final grid = HistoryTimelineGrid(
          month: date,
          cell: widget.cell,
          horizontal: horizontal,
          entries: entries,
          today: widget.today,
          focusDate: widget.focusDate,
        );
        return HistoryEntrance(
          index: math.min(3, (i - _active.value).abs()),
          horizontal: horizontal,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [if (!horizontal) label, grid, if (horizontal) label],
          ),
        );
      }),
    );
  }

  Widget _list(ScrollController controller) => ListView.custom(
    key: const ValueKey('history-months'),
    scrollDirection: widget.horizontal ? Axis.horizontal : Axis.vertical,
    controller: controller,
    primary: false,
    padding: EdgeInsetsDirectional.only(start: widget.horizontal ? _inset : 0),
    semanticChildCount: widget.months.length,
    itemExtentBuilder: (i, _) =>
        i < widget.months.length ? _offsets[i + 1] - _offsets[i] : null,
    childrenDelegate: _MonthDelegate(
      _month,
      childCount: widget.months.length,
      extent: _offsets.last,
    ),
  );

  @override
  Widget build(BuildContext context) {
    final direction = Directionality.of(context);
    return FocusTraversalGroup(
      policy: WidgetOrderTraversalPolicy(),
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.home): () => _jump(0),
          const SingleActivator(LogicalKeyboardKey.end): () =>
              _jump(widget.months.length - 1),
          const SingleActivator(LogicalKeyboardKey.pageUp): () =>
              _jump(_active.value - 1),
          const SingleActivator(LogicalKeyboardKey.pageDown): () =>
              _jump(_active.value + 1),
        },
        child: widget.horizontal
            ? Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  _axis(context),
                  Expanded(
                    child: SmoothHorizontalScroll(
                      controller: _scroll,
                      builder: (context, controller) => ShaderMask(
                        // Fade the month cells themselves so the leading edge
                        // also works over the native window material.
                        blendMode: BlendMode.dstIn,
                        shaderCallback: (bounds) => LinearGradient(
                          begin: AlignmentDirectional.centerStart,
                          end: AlignmentDirectional.centerEnd,
                          colors: const [Colors.transparent, Colors.white],
                          stops: [0, 36 / math.max(36, bounds.width)],
                        ).createShader(bounds, textDirection: direction),
                        child: ScrollConfiguration(
                          behavior: ScrollConfiguration.of(context).copyWith(
                            dragDevices: {
                              ...ScrollConfiguration.of(context).dragDevices,
                              PointerDeviceKind.mouse,
                            },
                          ),
                          child: MouseRegion(
                            cursor: SystemMouseCursors.grab,
                            child: _list(controller),
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              )
            : Column(
                children: [
                  _axis(context),
                  Expanded(child: _list(_scroll)),
                ],
              ),
      ),
    );
  }
}
