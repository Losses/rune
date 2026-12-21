import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/format_time.dart';
import '../../../utils/api/seek.dart';
import '../../../providers/status.dart';
import '../../../providers/request_capabilities.dart';
import '../../../widgets/capability_gate.dart';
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
            child: Selector<
              PlaybackStatusProvider,
              ({double duration, bool canSeek})
            >(
              selector: (_, p) {
                final s = p.playbackStatus;
                return (duration: s.duration, canSeek: s.canSeek);
              },
              builder: (selectorContext, meta, _) {
                return ValueListenableBuilder<
                  ({double progressSeconds, double progressPercentage})
                >(
                  valueListenable: provider.progressNotifier,
                  builder: (valueContext, progress, _) {
                    return CapabilityGate(
                      capability: seekCapability,
                      child: withLabMarkers(
                        valueContext,
                        duration: meta.duration,
                        slider: Slider(
                          value: progress.progressPercentage * 100,
                          onChanged: meta.canSeek
                              ? (v) => seek(v, provider.playbackStatus)
                              : null,
                          style: const SliderThemeData(useThumbBall: false),
                        ),
                      ),
                    );
                  },
                );
              },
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
                return ValueListenableBuilder<
                  ({double progressSeconds, double progressPercentage})
                >(
                  valueListenable: provider.progressNotifier,
                  builder: (_, progress, _) {
                    return Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        Text(
                          formatTime(progress.progressSeconds),
                          style: typography.caption?.apply(
                            shadows: widget.shadows,
                            fontSizeFactor: 0.9,
                          ),
                        ),
                        Text(
                          '-${formatTime(duration - progress.progressSeconds)}',
                          style: typography.caption?.apply(
                            shadows: widget.shadows,
                            fontSizeFactor: 0.9,
                          ),
                        ),
                      ],
                    );
                  },
                );
              },
            ),
          ),
        ),
      ],
    );
  }
}
