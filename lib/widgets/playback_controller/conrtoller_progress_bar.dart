import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/status.dart';
import '../../utils/format_time.dart';
import '../../utils/playing_item.dart';
import '../../widgets/playback_controller/like_button.dart';

import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/request_capabilities.dart';
import '../capability_gate.dart';

import '../visualizer/lab/lab_progress_markers.dart';

import 'cover_wall_button.dart';
import 'seek_bar.dart';
import 'track_title.dart';

class ControllerProgressBar extends StatelessWidget {
  const ControllerProgressBar({
    super.key,
    this.item,
    this.status,
    this.title,
  });

  final PlayingItem? item;
  final PlaybackStatusState? status;
  final String? title;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;

    final controllerProvider = Provider.of<PlaybackControllerProvider>(context);
    final entries = controllerProvider.availableEntries(context);
    final hiddenIndex = entries.indexWhere((entry) => entry.id == 'hidden');
    final reduceCount = (hiddenIndex - 6).clamp(0, 5);
    final seekCapability = capabilityForRequest(
      context,
      (capabilities) => capabilities.seekRequest,
    );

    Widget buildProgressControls({
      required double progressSeconds,
      required double duration,
      required double progressPercentage,
      required bool canSeek,
      required Object? track,
      required PlaybackStatusState? Function() seekStatus,
    }) {
      return SeekBar(
        progressSeconds: progressSeconds,
        progressPercentage: progressPercentage,
        duration: duration,
        canSeek: canSeek,
        track: track,
        status: seekStatus,
        builder: (context, slider, shownSeconds) => Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            CapabilityGate(
              capability: seekCapability,
              child: withLabMarkers(
                context,
                duration: duration,
                slider: slider,
              ),
            ),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(formatTime(shownSeconds), style: typography.caption),
                  Text(
                    '-${formatTime(duration - shownSeconds)}',
                    style: typography.caption,
                  ),
                ],
              ),
            ),
          ],
        ),
      );
    }

    return SmallerOrEqualTo(
      deviceType: DeviceType.tablet,
      builder: (context, isTable) {
        return Container(
          constraints: BoxConstraints(
            minWidth: 200,
            maxWidth: isTable ? 320 : 360 - reduceCount * 40,
          ),
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    Expanded(
                      child: TrackTitle(
                        title: title ?? status?.title ?? "",
                        style: typography.caption,
                        onPressed: showCoverArtWall,
                      ),
                    ),
                    Padding(
                      padding: const EdgeInsetsDirectional.only(start: 16),
                      child: LikeButton(item: item),
                    ),
                  ],
                ),
              ),
              if (status != null)
                buildProgressControls(
                  progressSeconds: status!.progressSeconds,
                  duration: status!.duration,
                  progressPercentage: status!.progressPercentage,
                  canSeek: status!.canSeek,
                  track: (status!.item, status!.index),
                  seekStatus: () => status,
                )
              else
                Selector<
                  PlaybackStatusProvider,
                  ({
                    double progressSeconds,
                    double duration,
                    double progressPercentage,
                    bool canSeek,
                    String? item,
                    int? index,
                  })
                >(
                  selector: (_, provider) {
                    final s = provider.playbackStatus;
                    return (
                      progressSeconds: s.progressSeconds,
                      duration: s.duration,
                      progressPercentage: s.progressPercentage,
                      canSeek: s.canSeek,
                      item: s.item,
                      index: s.index,
                    );
                  },
                  builder: (selectorContext, progress, _) =>
                      buildProgressControls(
                        progressSeconds: progress.progressSeconds,
                        duration: progress.duration,
                        progressPercentage: progress.progressPercentage,
                        canSeek: progress.canSeek,
                        track: (progress.item, progress.index),
                        // Read when a seek is sent: the status moves on to the
                        // next track before this is built again.
                        seekStatus: () => selectorContext
                            .read<PlaybackStatusProvider>()
                            .playbackStatus,
                      ),
                ),
            ],
          ),
        );
      },
    );
  }
}
