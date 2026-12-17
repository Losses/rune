import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' hide TextDirection;
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../screens/history/collection/history_picker.dart';
import '../../screens/history/details/history_detail_widgets.dart';
import '../../screens/history/widgets/history_interaction.dart';
import '../history/history_formatters.dart';
import '../l10n.dart';
import '../router/history.dart';
import '../router/navigation.dart';

export '../history/history_formatters.dart'
    show verifiedHistoryDateLocale, formatHistoryPeriodScope;

/// Opens the History period scope selector modal and applies the chosen scope
/// to [HistoryScopeProvider].
Future<HistoryPeriodScope?> showHistoryPeriodDialog(
  BuildContext context,
) async {
  if ($history.hasModalNamed('history_period_dialog')) {
    return null;
  }
  return await $showModal<HistoryPeriodScope>(
    context,
    (context, $close) => _HistoryPeriodDialog(close: $close),
    name: 'history_period_dialog',
    dismissWithEsc: true,
    barrierDismissible: true,
    staysUsableWhenShrunk: false,
  );
}

class _HistoryPeriodDialog extends StatefulWidget {
  final void Function(HistoryPeriodScope? result) close;

  const _HistoryPeriodDialog({required this.close});

  @override
  State<_HistoryPeriodDialog> createState() => _HistoryPeriodDialogState();
}

class _HistoryPeriodDialogState extends State<_HistoryPeriodDialog> {
  late int _selectedYear;
  int? _lastLibraryGeneration;
  bool _isJumpListAvailable = false;
  int? _lastHistoryRevision;

  @override
  void initState() {
    super.initState();
    _selectedYear = context.read<HistoryScopeProvider>().activeYear;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final jumpListAvailable = libraryRequestAvailable(
      context,
      (p) => p.historyJumpListRequest,
      listen: true,
    );
    final generation = scopeProvider.libraryGeneration;
    final libraryChanged =
        _lastLibraryGeneration != null && _lastLibraryGeneration != generation;
    final becameAvailable = !_isJumpListAvailable && jumpListAvailable;

    if (libraryChanged) {
      _selectedYear = scopeProvider.activeYear;
    }

    final shouldLoad =
        jumpListAvailable &&
        (_lastHistoryRevision != scopeProvider.historyRevision ||
            libraryChanged ||
            becameAvailable);

    _lastHistoryRevision = scopeProvider.historyRevision;
    _lastLibraryGeneration = generation;
    _isJumpListAvailable = jumpListAvailable;

    if (shouldLoad) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _isJumpListAvailable) {
          unawaited(
            context.read<HistoryScopeProvider>().ensureJumpListLoaded(),
          );
        }
      });
    }
  }

  void _selectScope(
    HistoryScopeProvider scopeProvider,
    HistoryPeriodScope scope,
  ) {
    scopeProvider.setScope(scope);
    widget.close(scope);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final provider = context.watch<HistoryScopeProvider>();
    final scope = provider.scope;
    final list = provider.jumpList;
    final locale = verifiedHistoryDateLocale(context);
    final today =
        parseCalendarDateUtc(provider.todayLocalDate) ?? DateTime.now();
    final week = HistoryPeriodScopeWeek(
      isoWeekStart: formatIsoWeekStart(today),
    );
    final years = [...?list?.years]..sort((a, b) => b.year.compareTo(a.year));
    if (years.isEmpty) {
      years.add(
        HistoryJumpListYear(
          year: today.year,
          months: const [],
          plays: 0,
          listenedMs: 0,
        ),
      );
    }
    final index = years.indexWhere((e) => e.year == _selectedYear);
    final active = index < 0 ? 0 : index;
    final year = years[active];
    final abbreviated = DateFormat.MMM(locale);
    final full = DateFormat.yMMMM(locale);
    final spans = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        _Heading(s.historyPeriodSpan),
        DetailGrid(
          maxColumns: 2,
          spacing: 8,
          minWidth: 100,
          children: [
            for (final entry in years)
              HistoryJumpTile(
                title: '${entry.year}',
                selected: scope == HistoryPeriodScopeYear(year: entry.year),
                plays: list == null ? null : entry.plays,
                onPressed: () => _selectScope(
                  provider,
                  HistoryPeriodScopeYear(year: entry.year),
                ),
              ),
            HistoryJumpTile(
              title: s.historyThisWeek,
              selected: scope == week,
              plays: list?.thisWeekPlays,
              onPressed: () => _selectScope(provider, week),
            ),
            HistoryJumpTile(
              title: s.historyAllTime,
              selected: scope is HistoryPeriodScopeAll,
              plays: list?.totalPlays,
              onPressed: () =>
                  _selectScope(provider, const HistoryPeriodScopeAll()),
            ),
          ],
        ),
      ],
    );
    Widget arrow(int offset, String label, IconData icon) {
      final target = active + offset;
      final child = SizedBox.square(
        dimension: 50,
        child: Center(child: Icon(icon, size: 20)),
      );
      if (target < 0 || target >= years.length) {
        return ExcludeSemantics(child: Opacity(opacity: .35, child: child));
      }
      return HistoryAction(
        label: label,
        tooltip: label,
        onPressed: () => setState(() => _selectedYear = years[target].year),
        child: child,
      );
    }

    final rtl = Directionality.of(context) == TextDirection.rtl;
    final months = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          alignment: WrapAlignment.spaceBetween,
          children: [
            Semantics(
              liveRegion: true,
              child: _Heading(s.historyMonthsInYear(year.year)),
            ),
            if (years.length > 1)
              Wrap(
                children: [
                  arrow(
                    1,
                    s.previousYear,
                    rtl ? Symbols.chevron_right : Symbols.chevron_left,
                  ),
                  arrow(
                    -1,
                    s.nextYear,
                    rtl ? Symbols.chevron_left : Symbols.chevron_right,
                  ),
                ],
              ),
          ],
        ),
        DetailGrid(
          key: ValueKey(year.year),
          maxColumns: 4,
          spacing: 8,
          minWidth: 86,
          children: [
            for (int month = 1; month <= 12; month++)
              HistoryJumpTile(
                title: abbreviated.format(DateTime.utc(year.year, month)),
                fullLabel: full.format(DateTime.utc(year.year, month)),
                selected:
                    scope ==
                    HistoryPeriodScopeMonth(year: year.year, month: month),
                plays:
                    year.monthPlays?.elementAtOrNull(month - 1) ??
                    (year.months.contains(month) ? null : 0),
                onPressed: year.months.contains(month)
                    ? () => _selectScope(
                        provider,
                        HistoryPeriodScopeMonth(year: year.year, month: month),
                      )
                    : null,
              ),
          ],
        ),
      ],
    );

    return HistoryPicker(
      title: s.historyPeriodScope,
      onClose: () => widget.close(null),
      maxWidth: 808,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (_isJumpListAvailable &&
              provider.isJumpListLoading &&
              list == null)
            Semantics(liveRegion: true, child: Text(s.historyLoading))
          else if (_isJumpListAvailable && provider.jumpListError != null)
            Wrap(
              spacing: 10,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Semantics(liveRegion: true, child: Text(s.historyLoadFailed)),
                Button(
                  onPressed: () =>
                      unawaited(provider.ensureJumpListLoaded(force: true)),
                  child: Text(s.retry),
                ),
              ],
            )
          else if (!_isJumpListAvailable)
            Text(s.historyFeatureUnavailable, style: theme.typography.caption),
          LayoutBuilder(
            builder: (context, constraints) {
              final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
              if (constraints.maxWidth < 660 * scale) {
                return Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    spans,
                    const SizedBox(height: 16),
                    if (list != null) months,
                  ],
                );
              }
              return Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(flex: 1, child: spans),
                  if (list != null) ...[
                    const SizedBox(width: 36),
                    Expanded(flex: 2, child: months),
                  ],
                ],
              );
            },
          ),
        ],
      ),
    );
  }
}

class _Heading extends StatelessWidget {
  const _Heading(this.label);
  final String label;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(minHeight: 44),
    child: Align(
      widthFactor: 1,
      alignment: AlignmentDirectional.centerStart,
      child: Semantics(
        header: true,
        child: Text(
          label,
          style: FluentTheme.of(
            context,
          ).typography.subtitle?.copyWith(fontWeight: FontWeight.w300),
        ),
      ),
    ),
  );
}
