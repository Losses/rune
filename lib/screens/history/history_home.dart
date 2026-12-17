import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/dialogs/show_history_period_dialog.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/section/section_container.dart';
import 'history_route_parameters.dart';
import 'overview/history_overview.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

/// A single phase of the overview query. Both phases share one local date,
/// even if the search starts just before midnight.
typedef HistoryOverviewQuery<T> =
    Future<T> Function(
      HistoryPeriodScope scope, {
      required String todayLocalDate,
    });

/// Library-scoped listening history. Show rankings as soon as the core query
/// finishes, then fill the calendar and analysis without blocking navigation.
class HistoryHomePage extends StatefulWidget {
  const HistoryHomePage({super.key});

  @override
  State<HistoryHomePage> createState() => _HistoryHomePageState();
}

class _HistoryHomePageState extends State<HistoryHomePage>
    with
        HistoryScopedLoaderMixin<HistoryHomePage, HistoryOverviewCoreResponse> {
  late String _today;
  late String _requestedDay;
  int _revision = 0;

  @override
  RequestCapability selectCapability(RequestCapabilities p) =>
      p.historyOverviewCoreRequest;

  @override
  Future<HistoryOverviewCoreResponse> loadHistoryData(
    HistoryPeriodScope scope,
  ) {
    _requestedDay = context.read<HistoryScopeProvider>().todayLocalDate;
    final query =
        context.read<HistoryOverviewQuery<HistoryOverviewCoreResponse>?>() ??
        fetchHistoryOverviewCore;
    return query(scope, todayLocalDate: _requestedDay);
  }

  void _refresh() {
    if (isLoading) return;
    if (libraryRequestAvailable(context, (p) => p.historyJumpListRequest)) {
      unawaited(
        context.read<HistoryScopeProvider>().ensureJumpListLoaded(force: true),
      );
    }
    reloadHistoryData(retainData: true);
  }

  @override
  void onDataLoaded(HistoryOverviewCoreResponse data) {
    _today = _requestedDay;
    _revision++;
    if (libraryRequestAvailable(context, (p) => p.historyJumpListRequest)) {
      unawaited(context.read<HistoryScopeProvider>().ensureJumpListLoaded());
    }
  }

  @override
  Widget build(BuildContext context) {
    final core = data;
    if (core != null && core.plays > 0) {
      return _HistoryBreakdown(
        key: ValueKey((activeLibraryGeneration, activeScope)),
        core: core,
        revision: _revision,
        refreshing: isLoading,
        refreshError: loadError,
        today: _today,
        onRefresh: _refresh,
      );
    }

    final s = S.of(context);
    return HistoryStageScrollView(
      children: [
        HistoryStageSection(
          title: s.historyListening,
          desktopOrientation: SectionTitleOrientation.horizontal,
          child: HistoryRawPane(
            children: [
              HistoryRawStateBanner(
                isUnavailable: !isRequestAvailable,
                isLoading: isLoading,
                error: loadError,
                onRetry: retryHistoryLoad,
                isEmpty: core?.plays == 0,
                emptyMessage: activeScope is HistoryPeriodScopeAll
                    ? s.historyNoActivity
                    : s.historyNoDataForPeriod,
              ),
              if (core != null && core.plays == 0) ...[
                HistoryAction(
                  label: s.historyOpenPeriod,
                  onPressed: () => showHistoryPeriodDialog(context),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    child: Text(
                      s.historyOpenPeriod,
                      style: FluentTheme.of(context).typography.bodyStrong
                          ?.copyWith(color: historyAccent(context)),
                    ),
                  ),
                ),
                if (activeScope is! HistoryPeriodScopeAll)
                  HistoryAction(
                    label: s.historyAllTime,
                    onPressed: () => context
                        .read<HistoryScopeProvider>()
                        .setScope(const HistoryPeriodScopeAll()),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(vertical: 12),
                      child: Text(s.historyAllTime),
                    ),
                  ),
                HistoryAction(
                  label: s.historyOpenTimeline,
                  onPressed: () => $push(historyTimelineRoute),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    child: Text(s.historyOpenTimeline),
                  ),
                ),
                HistoryAction(
                  label: s.refresh,
                  onPressed: _refresh,
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    child: Text(s.refresh),
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}

class _HistoryBreakdown extends StatefulWidget {
  const _HistoryBreakdown({
    super.key,
    required this.core,
    required this.revision,
    required this.refreshing,
    required this.refreshError,
    required this.today,
    required this.onRefresh,
  });
  final HistoryOverviewCoreResponse core;
  final int revision;
  final bool refreshing;
  final Object? refreshError;
  final String today;
  final VoidCallback onRefresh;

  @override
  State<_HistoryBreakdown> createState() => _HistoryBreakdownState();
}

class _HistoryBreakdownState extends State<_HistoryBreakdown>
    with
        HistoryScopedLoaderMixin<
          _HistoryBreakdown,
          HistoryOverviewLazyResponse
        > {
  // didUpdateWidget pairs each new core with exactly one breakdown.
  @override
  bool get reloadsOnHistoryChange => false;

  @override
  RequestCapability selectCapability(RequestCapabilities p) =>
      p.historyOverviewLazyRequest;

  @override
  Future<HistoryOverviewLazyResponse> loadHistoryData(
    HistoryPeriodScope scope,
  ) {
    final query =
        context.read<HistoryOverviewQuery<HistoryOverviewLazyResponse>?>() ??
        fetchHistoryOverviewLazy;
    return query(scope, todayLocalDate: widget.today);
  }

  // During a manual refresh keep a coherent pair of responses visible.
  // A cached core can arrive within a single frame, so reloading cannot
  // depend on the breakdown widget being unmounted in between.
  late HistoryOverviewCoreResponse _pairedCore;
  late String _pairedDay;
  late int _pairedRevision;

  // Keep the previous pair only until the new breakdown settles. On failure
  // show the fresh core with an inline retry for just the missing details.
  bool get _hasPair => data != null && loadError == null;

  @override
  void onDataLoaded(HistoryOverviewLazyResponse data) {
    _pairedCore = widget.core;
    _pairedDay = widget.today;
    _pairedRevision = widget.revision;
  }

  @override
  void didUpdateWidget(_HistoryBreakdown oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.revision != oldWidget.revision) {
      reloadHistoryData(notify: false, retainData: _hasPair);
    }
  }

  @override
  Widget build(BuildContext context) {
    final paired = _hasPair;
    return HistoryOverview(
      scope: activeScope ?? context.read<HistoryScopeProvider>().scope,
      todayLocalDate: paired ? _pairedDay : widget.today,
      core: paired ? _pairedCore : widget.core,
      revision: paired ? _pairedRevision : widget.revision,
      breakdown: paired ? data : null,
      onRefresh: widget.onRefresh,
      refreshing: widget.refreshing || (paired && isLoading),
      refreshError: widget.refreshError,
      pending: HistoryRawStateBanner(
        isUnavailable: !isRequestAvailable,
        isLoading: isLoading,
        error: loadError,
        onRetry: retryHistoryLoad,
      ),
    );
  }
}
