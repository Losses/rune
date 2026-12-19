import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/status.dart';
import '../../utils/api/seek.dart';
import '../../utils/api/seek_absolute.dart';

import '../directional_input/directional_slider.dart';

/// How far one press moves the position while it is chosen with a remote.
const _stepSeconds = 10.0;

/// Lays out a progress bar from its [slider] and the position to show beside
/// it, [shownSeconds].
typedef SeekBarBuilder =
    Widget Function(BuildContext context, Widget slider, double shownSeconds);

/// The slider of a progress bar, and the position the bar shows.
///
/// With a pointer, dragging the slider seeks as it goes. With a remote the
/// slider is a [DirectionalSlider]: the position is chosen in steps of ten
/// seconds, shown in place of the playing one meanwhile, and sent as one seek
/// when it is confirmed. Nothing is sent before that, and the choice is given
/// up when the track changes. While the length of the track is not known
/// there is no position to choose, and the slider takes no focus.
class SeekBar extends StatefulWidget {
  const SeekBar({
    super.key,
    required this.progressSeconds,
    required this.progressPercentage,
    required this.duration,
    required this.canSeek,
    required this.track,
    required this.status,
    required this.builder,
    this.seekTo = seekAbsolute,
  });

  /// The playing position, in seconds.
  final double progressSeconds;

  /// The playing position, from 0 to 1.
  final double progressPercentage;

  /// The length of the track in seconds, and zero while it is not known.
  final double duration;

  /// Whether the track can be played from another position.
  final bool canSeek;

  /// What tells the playing track from the one before it.
  final Object? track;

  /// Reads the status a seek is checked against when it is sent.
  final PlaybackStatusState? Function() status;

  /// Lays the bar out around the slider.
  final SeekBarBuilder builder;

  /// Sends the seek a remote confirmed.
  final bool Function(double positionSeconds, PlaybackStatusState? status)
  seekTo;

  @override
  State<SeekBar> createState() => _SeekBarState();
}

class _SeekBarState extends State<SeekBar> {
  /// The position being chosen with a remote, as the slider's value.
  double? _preview;

  void _previewChanged(double? value) {
    if (mounted) setState(() => _preview = value);
  }

  @override
  Widget build(BuildContext context) {
    final duration = widget.duration;
    final onChanged = widget.canSeek
        ? (double value) => seek(value, widget.status())
        : null;
    final slider = DirectionalSlider(
      value: (widget.progressPercentage * 100).clamp(0.0, 100.0),
      step: duration > 0 ? _stepSeconds / duration * 100 : 0,
      resetKey: widget.track,
      onCommit: widget.canSeek && duration > 0
          ? (value) => widget.seekTo(value / 100 * duration, widget.status())
          : null,
      onPreview: _previewChanged,
      builder: (context, value) => Slider(
        value: value,
        onChanged: onChanged,
        style: const SliderThemeData(useThumbBall: false),
      ),
    );
    final preview = _preview;
    return widget.builder(
      context,
      slider,
      preview == null ? widget.progressSeconds : preview / 100 * duration,
    );
  }
}
