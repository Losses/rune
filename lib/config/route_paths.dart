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

/// Whether the shared History navigation applies to [path].
/// Timeline and Cosmos have their own time controls.
bool isHistoryRoute(String? path) =>
    isHistoryPeriodScopedRoute(path) ||
    path == historyTimelineRoute ||
    path == historyCosmosRoute;
