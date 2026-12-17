import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../utils/api/history/history_api.dart';
import '../../../utils/l10n.dart';
import '../widgets/history_raw_widgets.dart';
import '../widgets/history_scoped_loader.dart';
import 'history_detail_widgets.dart';
import 'history_volumes.dart';

/// Source of deep-page payloads. In Rune this is the call-ID-matched Rinf API.
typedef HistoryDetailQuery =
    Future<HistoryDeepPageResponse> Function(
      HistoryPeriodScope scope,
      HistoryDeepPageKind page, {
      required String todayLocalDate,
    });

/// Shared single-load state for the five history reports. Keep the stage and
/// scope picker available while showing one accessible status for the page.
abstract class HistoryDetailState<W extends StatefulWidget, D extends Object>
    extends State<W>
    with HistoryScopedLoaderMixin<W, D> {
  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  /// The scope's local day when loading began. A second request made after
  /// midnight should still compare the same two intervals.
  late String today;

  ({String name, bool partial})? _comparison(BuildContext context) {
    final scope = activeScope;
    if (scope == null) return null;
    final range = previousHistoryScope(scope, today);
    final start = parseCalendarDateUtc(range?.startDate);
    final end = parseCalendarDateUtc(range?.endDate);
    if (start == null || end == null) return null;
    final locale = verifiedHistoryDateLocale(context);
    final fullMonth = end.day == DateTime.utc(end.year, end.month + 1, 0).day;
    final partial =
        scope is HistoryPeriodScopeMonth && !fullMonth ||
        scope is HistoryPeriodScopeYear && (end.month != 12 || !fullMonth);
    final label = switch (scope) {
      HistoryPeriodScopeYear() => DateFormat.y(locale).format(start),
      HistoryPeriodScopeMonth() => DateFormat.yMMMM(locale).format(start),
      _ => formatHistoryPeriodScope(context, range!),
    };
    return (name: label, partial: partial);
  }

  /// The past period, without a comparison prefix, for narrative sentences.
  String? previousName(BuildContext context) => _comparison(context)?.name;

  /// Comparisons refer to the exact span used in the history query.
  String previousLabel(BuildContext context, {String? share}) {
    final s = S.of(context);
    final prior = _comparison(context);
    if (prior == null) return s.historyPreviousPeriod;
    if (share != null) return s.historyPreviousShare(share, prior.name);
    return prior.partial
        ? s.historySameDays(prior.name)
        : s.historyComparedWith(prior.name);
  }

  /// Primary heading to display while the report is loading or unavailable.
  String get reportTitle;

  /// Whether a report contains any plays for this period.
  bool hasEntries(D report);

  /// Builds the primary and supporting panes using the stage's response mode.
  List<Widget> sections(BuildContext context, D report);

  /// Loads a report, optionally taking a day or hour as its initial selection.
  HistoryDeepPageKind get kind;

  /// Unwraps and validates the response variant for this report.
  D unwrap(HistoryDeepPagePayload payload);

  /// Fetches a single report without subscribing to unrelated provider changes.
  Future<HistoryDeepPagePayload> request(
    HistoryPeriodScope scope,
    HistoryDeepPageKind kind,
  ) async {
    final query = context.read<HistoryDetailQuery?>() ?? fetchHistoryDeepPage;
    return (await query(scope, kind, todayLocalDate: today)).payload;
  }

  /// Render the primary figures while the slower artist aggregation runs.
  /// Only this portion of the report rebuilds once the credits arrive.
  Widget artistHighlights(
    HistoryArtistGrouping grouping,
    Widget Function(Map<int, HistoryRelatedEntityItem> artists) builder,
  ) => DetailLookup<Map<int, HistoryRelatedEntityItem>>(
    key: ValueKey((activeLibraryGeneration, activeScope, grouping)),
    report: data,
    load: () async {
      final payload = await request(
        activeScope!,
        HistoryDeepPageKindArtistLeaders(grouping: grouping),
      );
      return (payload as HistoryDeepPagePayloadArtistLeaders).value;
    },
    placeholder: const {},
    builder: (_, artists) => builder(artists),
  );

  @override
  Future<D> loadHistoryData(HistoryPeriodScope scope) async {
    today = context.read<HistoryScopeProvider>().todayLocalDate;
    return unwrap(await request(scope, kind));
  }

  @override
  Widget build(BuildContext context) {
    final report = data;
    return HistoryStageScrollView(
      key: ValueKey((activeLibraryGeneration, activeScope)),
      builder: (context, _) {
        if (report != null && hasEntries(report)) {
          return sections(context, report);
        }
        return [
          DetailPane(
            title: reportTitle,
            children: [
              HistoryRawStateBanner(
                isUnavailable: !isRequestAvailable,
                isLoading: isLoading,
                isEmpty: true,
                error: loadError,
                onRetry: retryHistoryLoad,
              ),
            ],
          ),
        ];
      },
    );
  }
}

/// A secondary lookup whose progress never discards the primary chart or its
/// keyboard focus. A key identifies the query, so obsolete results are ignored.
class DetailLookup<T extends Object> extends StatefulWidget {
  const DetailLookup({
    required super.key,
    required this.report,
    required this.load,
    required this.builder,
    this.initial,
    this.placeholder,
  });

  final Future<T> Function() load;
  final Widget Function(BuildContext context, T data) builder;
  final T? initial;

  /// A new report invalidates secondary data without replacing the focused
  /// subtree or starting a request on every build.
  final Object? report;

  /// When supplied, keep the same chart mounted during loading and errors.
  final T? placeholder;

  @override
  State<DetailLookup<T>> createState() => _DetailLookupState<T>();
}

class _DetailLookupState<T extends Object> extends State<DetailLookup<T>> {
  late Future<T>? _future = widget.initial == null ? widget.load() : null;

  @override
  void didUpdateWidget(DetailLookup<T> oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.report, widget.report)) {
      _future = widget.initial == null ? widget.load() : null;
    }
  }

  void _retry() {
    final next = widget.load();
    setState(() {
      _future = next;
    });
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<T>(
    initialData: widget.initial,
    future: _future,
    builder: (context, snapshot) {
      final result = widget.initial ?? snapshot.data;
      final placeholder = widget.placeholder;
      if (placeholder != null) {
        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            widget.builder(context, result ?? placeholder),
            if (snapshot.connectionState == ConnectionState.done &&
                snapshot.hasError)
              HistoryRawStateBanner(error: snapshot.error, onRetry: _retry),
          ],
        );
      }
      if (result != null) {
        return HistoryEntrance(child: widget.builder(context, result));
      }
      return HistoryRawStateBanner(
        isLoading: snapshot.connectionState == ConnectionState.waiting,
        error: snapshot.error,
        onRetry: _retry,
      );
    },
  );
}
