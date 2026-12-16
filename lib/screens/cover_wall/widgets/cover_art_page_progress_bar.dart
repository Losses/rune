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

    return Selector<
      PlaybackStatusProvider,
      ({
        double progressSeconds,
        double duration,
        double progressPercentage,
        bool canSeek,
      })
    >(
      selector: (_, provider) {
        final s = provider.playbackStatus;
        return (
          progressSeconds: s.progressSeconds,
          duration: s.duration,
          progressPercentage: s.progressPercentage,
          canSeek: s.canSeek,
        );
      },
      builder: (context, progress, _) {
        return Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Expanded(
              child: CapabilityGate(
                capability: seekCapability,
                child: withLabMarkers(
                  context,
                  duration: progress.duration,
                  slider: Slider(
                    value: progress.progressPercentage * 100,
                    onChanged: progress.canSeek
                        ? (v) => seek(
                            v,
                            context.read<PlaybackStatusProvider>().playbackStatus,
                          )
                        : null,
                    style: const SliderThemeData(useThumbBall: false),
                  ),
                ),
              ),
            ),
            Transform.translate(
              offset: const Offset(0, -24),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10),
                child: Row(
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
                      '-${formatTime(progress.duration - progress.progressSeconds)}',
                      style: typography.caption?.apply(
                        shadows: widget.shadows,
                        fontSizeFactor: 0.9,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}
