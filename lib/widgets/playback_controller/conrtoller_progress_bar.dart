import 'package:flutter/foundation.dart' show ValueListenable;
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
      final sliderValue = progressPercentage * 100;
      final canAdjust = canSeek && seekStatus != null;
      return RepaintBoundary(
        child: CapabilityGate(
          capability: seekCapability,
          child: _ProgressSliderSemantics(
            sliderValue: sliderValue,
            canAdjust: canAdjust,
            seekStatus: seekStatus,
            child: ExcludeSemantics(
              child: withLabMarkers(
                controlContext,
                duration: duration,
                slider: Slider(
                  value: sliderValue,
                  onChanged: canAdjust
                      ? (value) => seek(value, seekStatus)
                      : null,
                  style: const SliderThemeData(useThumbBall: false),
                ),
              ),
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
                Builder(
                  builder: (builderContext) {
                    final provider = builderContext
                        .read<PlaybackStatusProvider>();
                    return Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Selector<
                          PlaybackStatusProvider,
                          ({double duration, bool canSeek})
                        >(
                          selector: (_, p) {
                            final s = p.playbackStatus;
                            return (duration: s.duration, canSeek: s.canSeek);
                          },
                          builder: (selectorContext, meta, _) =>
                              ValueListenableBuilder<
                                ({
                                  double progressSeconds,
                                  double progressPercentage,
                                })
                              >(
                                valueListenable: provider.progressNotifier,
                                builder: (valueContext, progress, _) =>
                                    buildSlider(
                                      valueContext,
                                      duration: meta.duration,
                                      progressPercentage:
                                          progress.progressPercentage,
                                      canSeek: meta.canSeek,
                                      seekStatus: provider.playbackStatus,
                                    ),
                              ),
                        ),
                        Selector<PlaybackStatusProvider, double>(
                          selector: (_, p) => p.playbackStatus.duration,
                          builder: (_, duration, _) =>
                              _ControllerProgressBarTimeLabels(
                                progressNotifier: provider.progressNotifier,
                                duration: duration,
                                style: typography.caption,
                              ),
                        ),
                      ],
                    );
                  },
                ),
            ],
          ),
        );
      },
    );
  }
}

class _ControllerProgressBarTimeLabels extends StatefulWidget {
  final ValueListenable<({double progressSeconds, double progressPercentage})>
  progressNotifier;
  final double duration;
  final TextStyle? style;

  const _ControllerProgressBarTimeLabels({
    required this.progressNotifier,
    required this.duration,
    required this.style,
  });

  @override
  State<_ControllerProgressBarTimeLabels> createState() =>
      _ControllerProgressBarTimeLabelsState();
}

class _ControllerProgressBarTimeLabelsState
    extends State<_ControllerProgressBarTimeLabels> {
  late int _elapsedSeconds;
  late int _remainingSeconds;

  void _syncFromNotifier() {
    final progressSeconds = widget.progressNotifier.value.progressSeconds;
    _elapsedSeconds = progressSeconds.floor();
    _remainingSeconds = (widget.duration - progressSeconds).floor();
  }

  void _onProgressChanged() {
    final progressSeconds = widget.progressNotifier.value.progressSeconds;
    final nextElapsed = progressSeconds.floor();
    final nextRemaining = (widget.duration - progressSeconds).floor();
    if (nextElapsed == _elapsedSeconds && nextRemaining == _remainingSeconds) {
      return;
    }
    setState(() {
      _elapsedSeconds = nextElapsed;
      _remainingSeconds = nextRemaining;
    });
  }

  @override
  void initState() {
    super.initState();
    _syncFromNotifier();
    widget.progressNotifier.addListener(_onProgressChanged);
  }

  @override
  void didUpdateWidget(covariant _ControllerProgressBarTimeLabels oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.progressNotifier != widget.progressNotifier) {
      oldWidget.progressNotifier.removeListener(_onProgressChanged);
      widget.progressNotifier.addListener(_onProgressChanged);
    }
    _syncFromNotifier();
  }

  @override
  void dispose() {
    widget.progressNotifier.removeListener(_onProgressChanged);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return RepaintBoundary(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            Text(
              formatTime(_elapsedSeconds.toDouble()),
              style: widget.style,
            ),
            Text(
              '-${formatTime(_remainingSeconds.toDouble())}',
              style: widget.style,
            ),
          ],
        ),
      ),
    );
  }
}

/// Exposes slider accessibility semantics using integer-percent strings and
/// stable callback identities so 10 Hz progress updates only notify Android's
/// accessibility bridge when the announced percentage or enabled state changes.
class _ProgressSliderSemantics extends StatefulWidget {
  final double sliderValue;
  final bool canAdjust;
  final PlaybackStatusState? seekStatus;
  final Widget child;

  const _ProgressSliderSemantics({
    required this.sliderValue,
    required this.canAdjust,
    required this.seekStatus,
    required this.child,
  });

  @override
  State<_ProgressSliderSemantics> createState() =>
      _ProgressSliderSemanticsState();
}

class _ProgressSliderSemanticsState extends State<_ProgressSliderSemantics> {
  void _handleIncrease() {
    final status = widget.seekStatus;
    if (!widget.canAdjust || status == null) return;
    seek((widget.sliderValue + 5).clamp(0.0, 100.0), status);
  }

  void _handleDecrease() {
    final status = widget.seekStatus;
    if (!widget.canAdjust || status == null) return;
    seek((widget.sliderValue - 5).clamp(0.0, 100.0), status);
  }

  @override
  Widget build(BuildContext context) {
    final roundedPercent = widget.sliderValue.round().clamp(0, 100);
    return Semantics(
      slider: true,
      enabled: widget.canAdjust,
      value: '$roundedPercent%',
      increasedValue: '${(roundedPercent + 5).clamp(0, 100)}%',
      decreasedValue: '${(roundedPercent - 5).clamp(0, 100)}%',
      onIncrease: widget.canAdjust ? _handleIncrease : null,
      onDecrease: widget.canAdjust ? _handleDecrease : null,
      child: widget.child,
    );
  }
}
