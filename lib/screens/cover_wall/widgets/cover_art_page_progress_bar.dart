import 'package:flutter/foundation.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../l10n/app_localizations.dart';
import '../../../utils/format_time.dart';
import '../../../utils/api/seek.dart';
import '../../../providers/status.dart';
import '../../../providers/request_capabilities.dart';
import '../../../widgets/capability_gate.dart';
import '../../../widgets/playback_controller/conrtoller_progress_bar.dart';
import '../../../widgets/visualizer/lab/lab_progress_markers.dart';

class CoverArtPageProgressBar extends StatefulWidget {
  final List<Shadow> shadows;
  const CoverArtPageProgressBar({super.key, required this.shadows});

  @override
  CoverArtPageProgressBarState createState() => CoverArtPageProgressBarState();
}

class CoverArtPageProgressBarState extends State<CoverArtPageProgressBar> {
  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final seekCapability = capabilityForRequest(
      context,
      (capabilities) => capabilities.seekRequest,
    );

    final provider = context.read<PlaybackStatusProvider>();

    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        Expanded(
          child: RepaintBoundary(
            child: CapabilityGate(
              capability: seekCapability,
              child: Selector<
                PlaybackStatusProvider,
                ({double duration, bool canSeek, bool buffering})
              >(
                selector: (_, p) {
                  final s = p.playbackStatus;
                  return (
                    duration: s.duration,
                    canSeek: s.canSeek,
                    buffering: s.buffering,
                  );
                },
                builder: (selectorContext, meta, _) {
                  final canAdjust = meta.canSeek;
                  final seekStatus = provider.playbackStatus;
                  final sliderValue =
                      provider.progressNotifier.value.progressPercentage * 100;
                  final bufferingLabel =
                      AppLocalizations.of(selectorContext)?.playbackBuffering ??
                      'Buffering';
                  final bar = ExcludeSemantics(
                    child: withLabMarkers(
                      selectorContext,
                      duration: meta.duration,
                      slider: ControllerProgressSlider(
                        value: sliderValue,
                        progressNotifier: provider.progressNotifier,
                        isBuffering: meta.buffering,
                        onChanged: canAdjust
                            ? (v) => seek(v, provider.playbackStatus)
                            : null,
                      ),
                    ),
                  );
                  return ProgressSliderSemantics(
                    sliderValue: sliderValue,
                    progressNotifier: provider.progressNotifier,
                    canAdjust: canAdjust,
                    seekStatus: seekStatus,
                    isBuffering: meta.buffering,
                    bufferingLabel: bufferingLabel,
                    child: bar,
                  );
                },
              ),
            ),
          ),
        ),
        Transform.translate(
          offset: const Offset(0, -24),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10),
            child: Selector<PlaybackStatusProvider, double>(
              selector: (_, p) => p.playbackStatus.duration,
              builder: (_, duration, _) {
                return _CoverArtPageTimeLabels(
                  progressNotifier: provider.progressNotifier,
                  duration: duration,
                  style: typography.caption?.apply(
                    shadows: widget.shadows,
                    fontSizeFactor: 0.9,
                  ),
                );
              },
            ),
          ),
        ),
      ],
    );
  }
}

class _CoverArtPageTimeLabels extends StatefulWidget {
  final ValueListenable<({double progressSeconds, double progressPercentage})>
  progressNotifier;
  final double duration;
  final TextStyle? style;

  const _CoverArtPageTimeLabels({
    required this.progressNotifier,
    required this.duration,
    required this.style,
  });

  @override
  State<_CoverArtPageTimeLabels> createState() =>
      _CoverArtPageTimeLabelsState();
}

class _CoverArtPageTimeLabelsState extends State<_CoverArtPageTimeLabels> {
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
  void didUpdateWidget(covariant _CoverArtPageTimeLabels oldWidget) {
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
    return Row(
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
    );
  }
}
