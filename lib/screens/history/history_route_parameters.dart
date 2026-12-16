import '../../bindings/bindings.dart';

export '../../config/route_paths.dart';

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
