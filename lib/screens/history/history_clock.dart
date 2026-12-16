import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import 'history_route_parameters.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';

class HistoryClockPage extends StatefulWidget {
  const HistoryClockPage({super.key});

  @override
  State<HistoryClockPage> createState() => _HistoryClockPageState();
}

class _HistoryClockPageState extends State<HistoryClockPage>
    with HistoryScopedLoaderMixin<HistoryClockPage, HistoryClockPayload> {
  int? _loadedSelectedHour;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyDeepPageRequest;

  @override
  void didChangeDependencies() {
    if (ModalRoute.of(context)?.isCurrent == false) {
      super.didChangeDependencies();
      return;
    }

    final scopeProvider = context.read<HistoryScopeProvider>();
    final prevScope = activeScope;
    final prevLibrary = activeLibraryGeneration;
    final prevAvailable = isRequestAvailable;
    final targetHour = scopeProvider.selectedClockHour;
    final willMixinReload =
        prevScope == null ||
        prevScope != scopeProvider.scope ||
        prevLibrary != scopeProvider.libraryGeneration;
    final hourChanged = !willMixinReload && _loadedSelectedHour != targetHour;
    _loadedSelectedHour = targetHour;

    super.didChangeDependencies();

    if (hourChanged && isRequestAvailable && prevAvailable) {
      reloadHistoryData(notify: false);
    }
  }

  @override
  Future<HistoryClockPayload> loadHistoryData(HistoryPeriodScope scope) async {
    final scopeProvider = context.read<HistoryScopeProvider>();
    final response = await fetchHistoryDeepPage(
      scope,
      HistoryDeepPageKindClock(selectedHour: _loadedSelectedHour),
      todayLocalDate: scopeProvider.todayLocalDate,
    );
    final payload = response.payload;
    if (payload is HistoryDeepPagePayloadClock) {
      return payload.value;
    }
    throw StateError('Unexpected deep-page payload for Clock');
  }

  void _selectHour(int hour) {
    final scopeProvider = context.read<HistoryScopeProvider>();
    if (scopeProvider.selectedClockHour == hour &&
        _loadedSelectedHour == hour) {
      return;
    }
    scopeProvider.setSelectedClockHour(hour);
  }

  String _formatToneValue(double value, {required int analyzedPlays}) {
    if (analyzedPlays <= 0 || !value.isFinite) return '\u2014';
    return value.toStringAsFixed(3);
  }

  Widget _buildHoursPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;
    final selectedHourIndex = payload?.selectedHour?.hour ?? _loadedSelectedHour;

    return HistoryStageSection(
      title: 'Hours',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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
    final typography = FluentTheme.of(context).typography;
    final payload = data;
    final selectedHour = payload?.selectedHour;

    return HistoryStageSection(
      title: 'Selected hour',
      child: HistoryRawPane(
        width: isHorizontal ? 380.0 : null,
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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

  Widget _buildDaypartsPane(BuildContext context) {
    final s = S.of(context);
    final payload = data;

    return HistoryStageSection(
      title: 'Through the day',
      child: HistoryRawPane(
        children: [
          if (!isRequestAvailable)
            const HistoryRawStateBanner(isUnavailable: true)
          else if (isLoading)
            const HistoryRawStateBanner(isLoading: true)
          else if (loadError != null)
            HistoryRawStateBanner(error: loadError, onRetry: retryHistoryLoad)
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
        _buildHoursPane(context),
        _buildSelectedHourPane(context, isHorizontal),
        _buildDaypartsPane(context),
      ],
    );
  }
}
