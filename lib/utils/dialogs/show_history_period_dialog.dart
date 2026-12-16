import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../l10n.dart';
import '../router/navigation.dart';

bool _isPeriodDialogOpen = false;

/// Resolves an `intl`-verified locale tag for [DateFormat] from [context],
/// safely mapping custom Rune locales to supported ICU locales.
String verifiedHistoryDateLocale(BuildContext context) {
  final locale = Localizations.localeOf(context);
  final tag = locale.toLanguageTag();
  if (DateFormat.localeExists(tag)) {
    return tag;
  }
  if (locale.languageCode == 'zh') {
    if (locale.scriptCode == 'Hant' && DateFormat.localeExists('zh_TW')) {
      return 'zh_TW';
    }
    if (locale.scriptCode == 'Hans' && DateFormat.localeExists('zh_CN')) {
      return 'zh_CN';
    }
  }
  return Intl.verifiedLocale(
        locale.languageCode,
        DateFormat.localeExists,
        onFailure: (_) => 'en',
      ) ??
      'en';
}

/// Formats [scope] into a concise localized label for the History header and
/// period selector controls.
String formatHistoryPeriodScope(
  BuildContext context,
  HistoryPeriodScope scope,
) {
  final s = S.of(context);
  final localeTag = verifiedHistoryDateLocale(context);

  return switch (scope) {
    HistoryPeriodScopeYear(:final year) => '$year',
    HistoryPeriodScopeMonth(:final year, :final month) =>
      DateFormat.yMMM(localeTag).format(DateTime(year, month)),
    HistoryPeriodScopeWeek() => s.historyThisWeek,
    HistoryPeriodScopeAll() => s.historyAllTime,
    HistoryPeriodScopeRollingDays(:final days) => s.historyLastDays(days),
    HistoryPeriodScopeCustom(:final startDate, :final endDate) =>
      '$startDate – $endDate',
    _ => s.historyAllTime,
  };
}

/// Opens the History period scope selector modal and applies the chosen scope
/// to [HistoryScopeProvider].
Future<HistoryPeriodScope?> showHistoryPeriodDialog(
  BuildContext context,
) async {
  if (_isPeriodDialogOpen) {
    return Future<HistoryPeriodScope?>.value(null);
  }
  _isPeriodDialogOpen = true;
  try {
    return await $showModal<HistoryPeriodScope>(
      context,
      (context, $close) => _HistoryPeriodDialog(close: $close),
      name: 'history_period_dialog',
      dismissWithEsc: true,
      barrierDismissible: true,
    );
  } finally {
    _isPeriodDialogOpen = false;
  }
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
  bool _hasInitialized = false;

  @override
  void initState() {
    super.initState();
    _selectedYear = context.read<HistoryScopeProvider>().activeYear;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scopeProvider = context.read<HistoryScopeProvider>();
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
        (!_hasInitialized || libraryChanged || becameAvailable);

    _hasInitialized = true;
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

  Widget _buildScopeButton({
    required String label,
    required bool isSelected,
    required VoidCallback? onPressed,
    bool singleLine = false,
  }) {
    final child = singleLine
        ? Text(label, maxLines: 1, overflow: TextOverflow.ellipsis)
        : Text(label);
    final Widget button = isSelected
        ? FilledButton(onPressed: onPressed, child: child)
        : Button(onPressed: onPressed, child: child);
    return Semantics(selected: isSelected, child: button);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final currentScope = scopeProvider.scope;
    final jumpList = scopeProvider.jumpList;
    final localeTag = verifiedHistoryDateLocale(context);

    final List<HistoryJumpListYear> years =
        jumpList != null && jumpList.years.isNotEmpty
        ? ([...jumpList.years]..sort((a, b) => b.year.compareTo(a.year)))
        : [
            HistoryJumpListYear(
              year: DateTime.now().year,
              months: const [],
              plays: 0,
              listenedMs: 0,
            ),
          ];

    final int selectedYearIndex = years.indexWhere(
      (entry) => entry.year == _selectedYear,
    );
    final int effectiveYearIndex = selectedYearIndex >= 0
        ? selectedYearIndex
        : 0;
    final HistoryJumpListYear activeYearEntry = years[effectiveYearIndex];
    final int displayYear = activeYearEntry.year;
    final Set<int> availableMonths = activeYearEntry.months.toSet();

    final bool isWeekSelected = currentScope is HistoryPeriodScopeWeek;
    final bool isAllSelected = currentScope is HistoryPeriodScopeAll;
    final String allTimeLabel = jumpList != null && jumpList.totalPlays > 0
        ? '${s.historyAllTime} (${jumpList.totalPlays})'
        : s.historyAllTime;

    return ContentDialog(
      constraints: const BoxConstraints(maxWidth: 400),
      title: Text(s.historyPeriodScope),
      content: SingleChildScrollView(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          children: [
            Row(
              children: [
                Flexible(
                  child: Text(
                    s.historyPeriodSpan,
                    style: typography.bodyStrong,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                if (_isJumpListAvailable &&
                    scopeProvider.isJumpListLoading &&
                    jumpList == null) ...[
                  const SizedBox(width: 8),
                  const SizedBox(
                    width: 14,
                    height: 14,
                    child: ProgressRing(strokeWidth: 2),
                  ),
                ],
              ],
            ),
            if (_isJumpListAvailable &&
                scopeProvider.jumpListError != null &&
                jumpList == null) ...[
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: Text(
                      s.historyLoadFailed,
                      style: typography.caption,
                    ),
                  ),
                  const SizedBox(width: 8),
                  Button(
                    onPressed: () {
                      unawaited(
                        scopeProvider.ensureJumpListLoaded(force: true),
                      );
                    },
                    child: Text(s.retry),
                  ),
                ],
              ),
            ],
            const SizedBox(height: 8),
            Wrap(
              spacing: 4,
              runSpacing: 4,
              children: [
                for (final yearEntry in years)
                  _buildScopeButton(
                    label: yearEntry.plays > 0
                        ? '${yearEntry.year} (${yearEntry.plays})'
                        : '${yearEntry.year}',
                    isSelected:
                        currentScope ==
                        HistoryPeriodScopeYear(year: yearEntry.year),
                    onPressed: () => _selectScope(
                      scopeProvider,
                      HistoryPeriodScopeYear(year: yearEntry.year),
                    ),
                  ),
                _buildScopeButton(
                  label: s.historyThisWeek,
                  isSelected: isWeekSelected,
                  onPressed: () => _selectScope(
                    scopeProvider,
                    HistoryPeriodScopeWeek(
                      isoWeekStart: formatIsoWeekStart(DateTime.now()),
                    ),
                  ),
                ),
                _buildScopeButton(
                  label: allTimeLabel,
                  isSelected: isAllSelected,
                  onPressed: () => _selectScope(
                    scopeProvider,
                    const HistoryPeriodScopeAll(),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                Expanded(
                  child: Text(
                    s.historyMonthsInYear(displayYear),
                    style: typography.bodyStrong,
                  ),
                ),
                if (years.length > 1) ...[
                  Tooltip(
                    message: s.previousYear,
                    child: IconButton(
                      icon: const Icon(Symbols.chevron_left, size: 16),
                      onPressed: effectiveYearIndex < years.length - 1
                          ? () => setState(() {
                              _selectedYear =
                                  years[effectiveYearIndex + 1].year;
                            })
                          : null,
                    ),
                  ),
                  Tooltip(
                    message: s.nextYear,
                    child: IconButton(
                      icon: const Icon(Symbols.chevron_right, size: 16),
                      onPressed: effectiveYearIndex > 0
                          ? () => setState(() {
                              _selectedYear =
                                  years[effectiveYearIndex - 1].year;
                            })
                          : null,
                    ),
                  ),
                ],
              ],
            ),
            const SizedBox(height: 8),
            LayoutBuilder(
              builder: (context, constraints) {
                const int columns = 4;
                const double spacing = 4;
                final double itemWidth = math.max(
                  0.0,
                  (constraints.maxWidth - spacing * (columns - 1)) / columns,
                );

                return Wrap(
                  spacing: spacing,
                  runSpacing: spacing,
                  children: [
                    for (int month = 1; month <= 12; month++)
                      SizedBox(
                        width: itemWidth,
                        child: _buildScopeButton(
                          label: DateFormat.MMM(
                            localeTag,
                          ).format(DateTime(displayYear, month)),
                          isSelected:
                              currentScope ==
                              HistoryPeriodScopeMonth(
                                year: displayYear,
                                month: month,
                              ),
                          singleLine: true,
                          onPressed: availableMonths.contains(month)
                              ? () => _selectScope(
                                  scopeProvider,
                                  HistoryPeriodScopeMonth(
                                    year: displayYear,
                                    month: month,
                                  ),
                                )
                              : null,
                        ),
                      ),
                  ],
                );
              },
            ),
          ],
        ),
      ),
      actions: [
        Button(
          onPressed: () => widget.close(null),
          child: Text(s.cancel),
        ),
      ],
    );
  }
}
