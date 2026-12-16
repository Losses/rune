import '../../bindings/bindings.dart';

const String historyRoute = '/history';
const String historyActivityRoute = '/history/activity';
const String historyTopChartsRoute = '/history/top_charts';
const String historyCalendarRoute = '/history/calendar';
const String historyClockRoute = '/history/clock';
const String historyTasteRoute = '/history/taste';
const String historyHabitsRoute = '/history/habits';
const String historyCosmosRoute = '/history/cosmos';
const String historyTimelineRoute = '/history/timeline';
const String historyEntityRoute = '/history/entity';

const Set<String> _historyPeriodScopedRoutes = {
  historyRoute,
  historyActivityRoute,
  historyTopChartsRoute,
  historyCalendarRoute,
  historyClockRoute,
  historyTasteRoute,
  historyHabitsRoute,
  historyEntityRoute,
};

/// Returns whether [path] participates in the shared History period scope.
bool isHistoryPeriodScopedRoute(String? path) =>
    path != null && _historyPeriodScopedRoutes.contains(path);

class HistoryEntityParameter {
  final HistoryEntityKindSignal kind;
  final String key;
  final String displayName;
  final String? contextNote;

  const HistoryEntityParameter({
    required this.kind,
    required this.key,
    required this.displayName,
    this.contextNote,
  });
}

class HistoryCalendarParameter {
  final String? selectedDate;

  const HistoryCalendarParameter({this.selectedDate});
}

class HistoryTimelineParameter {
  final int? year;
  final String? focusDate;

  const HistoryTimelineParameter({this.year, this.focusDate});
}

class HistoryCosmosParameter {
  final int? focusFileId;
  final String? focusTrackKey;
  final String? initialMode;
  final String? focusDate;

  const HistoryCosmosParameter({
    this.focusFileId,
    this.focusTrackKey,
    this.initialMode,
    this.focusDate,
  });
}
