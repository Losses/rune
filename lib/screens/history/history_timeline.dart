import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/router_path.dart';
import '../../providers/responsive_providers.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import 'collection/history_timeline_view.dart';
import 'details/history_detail_widgets.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

export '../../utils/history/history_formatters.dart'
    show
        parseCalendarDateUtc,
        isDateInIsoWeekUtc,
        shouldSwitchCalendarScopeForDate;

/// A continuous photo calendar, independent of the current period filter.
class HistoryTimelinePage extends StatefulWidget {
  const HistoryTimelinePage({super.key});

  @override
  State<HistoryTimelinePage> createState() => _HistoryTimelinePageState();
}

class _HistoryTimelinePageState extends State<HistoryTimelinePage>
    with
        HistoryScopedLoaderMixin<HistoryTimelinePage, HistoryTimelineResponse> {
  bool _hasInitializedRoute = false;
  bool _hasEntered = false;
  int? _lastLibraryGeneration;
  int? _selectedYear;
  int? _initialYear;
  String? _focusDate;
  DateTime? _initialMonth;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _hasEntered = true;
    });
  }

  @override
  bool get reloadsOnScopeChange => false;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyTimelineRequest;

  @override
  void didChangeDependencies() {
    if (ModalRoute.of(context)?.isCurrent == false) {
      super.didChangeDependencies();
      return;
    }

    final libraryGeneration = context
        .read<HistoryScopeProvider>()
        .libraryGeneration;
    if (!_hasInitializedRoute) {
      _hasInitializedRoute = true;
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      final param = extractHistoryRouteParameter<HistoryTimelineParameter>(
        rawArgs,
      );
      _focusDate = param?.focusDate;
      _selectedYear = parseCalendarDateUtc(_focusDate)?.year ?? param?.year;
      if (_selectedYear == null) {
        final scope = context.read<HistoryScopeProvider>().scope;
        if (scope case HistoryPeriodScopeMonth(:final year, :final month)) {
          _initialMonth = DateTime.utc(year, month);
          _selectedYear = year;
        } else if (scope case HistoryPeriodScopeYear(:final year)) {
          _initialYear = year;
          _selectedYear = year;
        }
      }
    } else if (_lastLibraryGeneration != null &&
        _lastLibraryGeneration != libraryGeneration) {
      _selectedYear = null;
      _initialYear = null;
      _focusDate = null;
      _initialMonth = null;
    }
    _lastLibraryGeneration = libraryGeneration;

    super.didChangeDependencies();
  }

  HistoryTimelineQuery get _query =>
      context.read<HistoryTimelineQuery?>() ?? fetchHistoryTimeline;

  @override
  Future<HistoryTimelineResponse> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final query = _query;
    final response = await query(year: _selectedYear);
    // A saved scope or deep link can refer to an empty or deleted year.
    if (response.days.isEmpty && response.availableYears.isNotEmpty) {
      final fallback = response.availableYears.firstWhere(
        (year) => year != response.year,
        orElse: () => response.year,
      );
      if (fallback != response.year) {
        return query(year: fallback);
      }
    }
    return response;
  }

  @override
  void onDataLoaded(HistoryTimelineResponse response) {
    _selectedYear = response.year > 0 ? response.year : null;
  }

  @override
  Widget build(BuildContext context) {
    final response = data;
    if (response == null || response.days.isEmpty) {
      return HistoryStageScrollView(
        showCompactPeriodButton: false,
        children: [
          DetailPane(
            title: S.of(context).historyTimeline,
            children: [
              HistoryRawStateBanner(
                isUnavailable: !isRequestAvailable,
                isLoading: isLoading,
                error: loadError,
                isEmpty: true,
                onRetry: retryHistoryLoad,
              ),
            ],
          ),
        ],
      );
    }
    final today = context.watch<HistoryScopeProvider>().todayLocalDate;
    final initial = parseCalendarDateUtc(_focusDate) ?? _initialMonth;
    return PageContentFrame(
      builder: (context) => DeviceTypeBuilder(
        deviceType: DeviceType.values,
        builder: (context, breakpoint) {
          final padding = getScrollContainerPadding(context);
          final scale = MediaQuery.textScalerOf(context).scale(16) / 16;
          return LayoutBuilder(
            builder: (context, constraints) {
              final usable = constraints.maxWidth - padding.horizontal;
              final height = constraints.maxHeight - padding.vertical;
              final horizontal = historyUsesPanorama(
                breakpoint,
                usable,
                height,
                scale,
              );
              final gutter = usable < 200
                  ? 4.0
                  : height < 190
                  ? 8.0
                  : 14.0;
              return Padding(
                padding:
                    padding +
                    (horizontal
                        ? const EdgeInsetsDirectional.only(
                            start: 40,
                            top: 20,
                          ).resolve(Directionality.of(context))
                        : EdgeInsets.symmetric(
                            horizontal: gutter,
                            vertical: 2,
                          )),
                child: Align(
                  alignment: AlignmentDirectional.topCenter,
                  child: ConstrainedBox(
                    constraints: BoxConstraints(
                      maxWidth: horizontal ? double.infinity : 620,
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (loadError != null)
                          HistoryRawStateBanner(
                            error: loadError,
                            isLoading: isLoading,
                            onRetry: () => retryHistoryLoad(retainData: true),
                          ),
                        Expanded(
                          child: HistoryEntranceGuard(
                            skipAnimation: _hasEntered,
                            child: HistoryTimelineView(
                              key: ValueKey(activeLibraryGeneration),
                              response: response,
                              horizontal: horizontal,
                              initial: initial?.year == response.year
                                  ? initial
                                  : null,
                              startOfYear: _initialYear == response.year,
                              focusDate: _focusDate,
                              today: today,
                              query: _query,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              );
            },
          );
        },
      ),
    );
  }
}
