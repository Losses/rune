import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/section/section_container.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';

class HistoryClockPage extends StatefulWidget {
  const HistoryClockPage({super.key});

  @override
  State<HistoryClockPage> createState() => _HistoryClockPageState();
}

class _HistoryClockPageState extends State<HistoryClockPage> {
  HistoryPeriodScope? _activeScope;
  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  int? _loadedSelectedHour;
  bool _hasInitialized = false;
  int _requestGeneration = 0;

  HistoryClockPayload? _payload;
  bool _isLoading = true;
  Object? _error;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyDeepPageRequest,
      listen: true,
    );
    final scopeChanged = _activeScope != scopeProvider.scope;
    final libraryChanged =
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _isAvailable != available;
    final targetHour = scopeProvider.selectedClockHour;
    final hourChanged = _loadedSelectedHour != targetHour;

    if (!_hasInitialized ||
        scopeChanged ||
        libraryChanged ||
        availabilityChanged ||
        hourChanged) {
      _hasInitialized = true;
      _activeScope = scopeProvider.scope;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isAvailable = available;
      _loadedSelectedHour = targetHour;

      if (!available) {
        _requestGeneration++;
        _payload = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(
          _loadClock(
            scopeProvider.scope,
            selectedHour: targetHour,
            todayLocalDate: scopeProvider.todayLocalDate,
          ),
        );
      }
    }
  }

  Future<void> _loadClock(
    HistoryPeriodScope scope, {
    required int? selectedHour,
    required String todayLocalDate,
  }) async {
    final generation = ++_requestGeneration;
    setState(() {
      _payload = null;
      _isLoading = true;
      _error = null;
    });

    try {
      final response = await fetchHistoryDeepPage(
        scope,
        HistoryDeepPageKindClock(selectedHour: selectedHour),
        todayLocalDate: todayLocalDate,
      );
      if (!mounted || generation != _requestGeneration) return;

      final payload = response.payload;
      if (payload is HistoryDeepPagePayloadClock) {
        setState(() {
          _payload = payload.value;
          _isLoading = false;
          _error = null;
        });
      } else {
        setState(() {
          _payload = null;
          _isLoading = false;
          _error = StateError('Unexpected deep-page payload for Clock');
        });
      }
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _payload = null;
        _isLoading = false;
        _error = error;
      });
    }
  }

  void _selectHour(int hour) {
    final scopeProvider = context.read<HistoryScopeProvider>();
    if (scopeProvider.selectedClockHour == hour &&
        _loadedSelectedHour == hour) {
      return;
    }
    scopeProvider.setSelectedClockHour(hour);
  }

  void _retry() {
    if (!_isAvailable) return;
    final scopeProvider = context.read<HistoryScopeProvider>();
    unawaited(
      _loadClock(
        scopeProvider.scope,
        selectedHour: _loadedSelectedHour ?? scopeProvider.selectedClockHour,
        todayLocalDate: scopeProvider.todayLocalDate,
      ),
    );
  }

  String _formatToneValue(double value, {required int analyzedPlays}) {
    if (analyzedPlays <= 0 || !value.isFinite) return '\u2014';
    return value.toStringAsFixed(3);
  }

  SectionTitleOrientation _orientation(bool isHorizontal) => isHorizontal
      ? SectionTitleOrientation.vertical
      : SectionTitleOrientation.horizontal;

  EdgeInsets? _sectionPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(bottom: 24.0);

  EdgeInsets? _sectionChildPadding(bool isHorizontal) =>
      isHorizontal ? null : const EdgeInsets.only(top: 32.0);

  Widget _buildHoursPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;
    final selectedHourIndex = payload?.selectedHour?.hour ?? _loadedSelectedHour;

    return SectionContainer(
      title: 'Hours',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
          else if (payload == null)
            const HistoryRawStateBanner(isEmpty: true)
          else
            for (int hour = 0; hour < 24; hour++)
              HistoryRawInteractiveRow(
                title: formatHourLabel(hour),
                subtitle: s.historyPlaysCount(
                  hour < payload.hourlyPlays.length
                      ? payload.hourlyPlays[hour]
                      : 0,
                ),
                trailing: selectedHourIndex == hour ? 'Selected' : null,
                isSelected: selectedHourIndex == hour,
                onTap: () => _selectHour(hour),
              ),
        ],
      ),
    );
  }

  Widget _buildSelectedHourPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final typography = FluentTheme.of(context).typography;
    final payload = _payload;
    final selectedHour = payload?.selectedHour;

    return SectionContainer(
      title: 'Selected hour',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
          else if (selectedHour == null)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'Select an hour to inspect its listening profile',
            )
          else ...[
            HistoryRawMetricRow(
              label: 'Hour',
              value: formatHourLabel(selectedHour.hour),
            ),
            HistoryRawMetricRow(
              label: 'Plays',
              value: '${selectedHour.plays}',
            ),
            HistoryRawMetricRow(
              label: 'Average BPM',
              value:
                  selectedHour.toneProfile.analyzedPlays > 0 &&
                          selectedHour.toneProfile.avgBpm.isFinite
                      ? selectedHour.toneProfile.avgBpm.toStringAsFixed(1)
                      : '\u2014',
            ),
            HistoryRawMetricRow(
              label: 'Analyzed plays',
              value: '${selectedHour.toneProfile.analyzedPlays}',
            ),
            const SizedBox(height: 4),
            Text('Tone profile', style: typography.bodyStrong),
            HistoryRawMetricRow(
              label: 'Valence',
              value: _formatToneValue(
                selectedHour.toneProfile.valence,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            HistoryRawMetricRow(
              label: 'Arousal',
              value: _formatToneValue(
                selectedHour.toneProfile.arousal,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            HistoryRawMetricRow(
              label: 'Energy',
              value: _formatToneValue(
                selectedHour.toneProfile.energy,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            HistoryRawMetricRow(
              label: 'Danceability',
              value: _formatToneValue(
                selectedHour.toneProfile.danceability,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            HistoryRawMetricRow(
              label: 'Acousticness',
              value: _formatToneValue(
                selectedHour.toneProfile.acousticness,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            HistoryRawMetricRow(
              label: 'Instrumentalness',
              value: _formatToneValue(
                selectedHour.toneProfile.instrumentalness,
                analyzedPlays: selectedHour.toneProfile.analyzedPlays,
              ),
            ),
            if (selectedHour.topTracks.isEmpty)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No tracks recorded for this hour',
              )
            else ...[
              const SizedBox(height: 4),
              Text(s.historyTopTracks, style: typography.bodyStrong),
              for (final track in selectedHour.topTracks)
                HistoryRawInteractiveRow(
                  title: track.title,
                  subtitle:
                      '${track.artist} · ${s.historyPlaysCount(track.plays)}',
                  trailing: formatDurationMs(track.listenedMs),
                  onTap: () => $push(
                    historyEntityRoute,
                    arguments: HistoryEntityParameter(
                      kind: HistoryEntityKindSignal.track,
                      key: track.trackKey,
                      displayName: track.title,
                      contextNote: track.artist,
                    ),
                  ),
                ),
            ],
          ],
        ],
      ),
    );
  }

  Widget _buildDaypartsPane(BuildContext context, bool isHorizontal) {
    final s = S.of(context);
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final payload = _payload;

    return SectionContainer(
      title: 'Through the day',
      orientation: _orientation(isHorizontal),
      maxTitleHeight: layout?.availableHeight,
      padding: _sectionPadding(isHorizontal),
      childPadding: _sectionChildPadding(isHorizontal),
      child: HistoryRawPane(
        children: [
          if (!_isAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (_isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (_error != null)
            HistoryRawStateBanner(error: _error, onRetry: _retry)
          else if (payload == null || payload.dayparts.isEmpty)
            const HistoryRawStateBanner(
              isEmpty: true,
              emptyMessage: 'No daypart summary available for this period',
            )
          else
            for (final daypart in payload.dayparts)
              HistoryRawMetricRow(
                label:
                    '${daypart.name} (${formatHourLabel(daypart.startHour)}–${formatHourLabel(daypart.endHour)})',
                value: s.historyPlaysCount(daypart.plays),
                detail: formatPercent(daypart.sharePct),
              ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return HistoryStageScrollView(
      builder: (context, isHorizontal) => [
        _buildHoursPane(context, isHorizontal),
        _buildSelectedHourPane(context, isHorizontal),
        _buildDaypartsPane(context, isHorizontal),
      ],
    );
  }
}
