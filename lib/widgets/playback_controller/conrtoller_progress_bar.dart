import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/status.dart';
import '../../utils/format_time.dart';
import '../../utils/playing_item.dart';
import '../../utils/api/seek.dart';
import '../../widgets/playback_controller/like_button.dart';

import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/request_capabilities.dart';
import '../capability_gate.dart';

import '../visualizer/lab/lab_progress_markers.dart';

import 'cover_wall_button.dart';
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

    Widget buildSlider(
      BuildContext controlContext, {
      required double duration,
      required double progressPercentage,
      required bool canSeek,
      required PlaybackStatusState? seekStatus,
    }) {
      return RepaintBoundary(
        child: CapabilityGate(
          capability: seekCapability,
          child: withLabMarkers(
            controlContext,
            duration: duration,
            slider: Slider(
              value: progressPercentage * 100,
              onChanged: canSeek && seekStatus != null
                  ? (value) => seek(value, seekStatus)
                  : null,
              style: const SliderThemeData(useThumbBall: false),
            ),
          ),
        ),
      );
    }

    Widget buildTimeLabels({
      required String elapsed,
      required String remaining,
    }) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            Text(
              elapsed,
              style: typography.caption,
            ),
            Text(
              remaining,
              style: typography.caption,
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
                Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    buildSlider(
                      context,
                      duration: status!.duration,
                      progressPercentage: status!.progressPercentage,
                      canSeek: status!.canSeek,
                      seekStatus: status,
                    ),
                    buildTimeLabels(
                      elapsed: formatTime(status!.progressSeconds),
                      remaining:
                          '-${formatTime(status!.duration - status!.progressSeconds)}',
                    ),
                  ],
                )
              else
                Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Selector<
                      PlaybackStatusProvider,
                      ({
                        double duration,
                        double progressPercentage,
                        bool canSeek,
                      })
                    >(
                      selector: (_, provider) {
                        final s = provider.playbackStatus;
                        return (
                          duration: s.duration,
                          progressPercentage: s.progressPercentage,
                          canSeek: s.canSeek,
                        );
                      },
                      builder: (selectorContext, progress, _) => buildSlider(
                        selectorContext,
                        duration: progress.duration,
                        progressPercentage: progress.progressPercentage,
                        canSeek: progress.canSeek,
                        seekStatus: selectorContext
                            .read<PlaybackStatusProvider>()
                            .playbackStatus,
                      ),
                    ),
                    Selector<
                      PlaybackStatusProvider,
                      ({int elapsedSec, int remainingSec})
                    >(
                      selector: (_, provider) {
                        final s = provider.playbackStatus;
                        return (
                          elapsedSec: s.progressSeconds.floor(),
                          remainingSec: (s.duration - s.progressSeconds)
                              .floor(),
                        );
                      },
                      builder: (_, labels, _) => buildTimeLabels(
                        elapsed: formatTime(labels.elapsedSec.toDouble()),
                        remaining:
                            '-${formatTime(labels.remainingSec.toDouble())}',
                      ),
                    ),
                  ],
                ),
            ],
          ),
        );
      },
    );
  }
}
