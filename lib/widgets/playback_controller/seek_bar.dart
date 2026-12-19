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
/// up when the track changes: a position chosen on one track is never sent to
/// another, also when the track changed since the bar was last built. While
/// the length of the track is not known there is no position to choose, and
/// the slider takes no focus.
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

  /// Reads the status as it is now, and not as it was when the bar was built.
  /// It tells which track a position is chosen on, and a seek is checked
  /// against it when it is sent.
  final PlaybackStatusState? Function() status;

  /// Lays the bar out around the slider.
  final SeekBarBuilder builder;

  /// Sends the seek a remote confirmed.
  final bool Function(double positionSeconds, PlaybackStatusState? status)
  seekTo;

  @override
  State<SeekBar> createState() => _SeekBarState();
}

/// What tells the playing item from every other: the library it is played
/// from, and the item and its place in the queue, which [SeekBar.track] is
/// made of.
typedef _PlayingIdentity = (String? libPath, String? item, int? index);

_PlayingIdentity? _identityOf(PlaybackStatusState? status) =>
    status == null ? null : (status.libPath, status.item, status.index);

class _SeekBarState extends State<SeekBar> {
  /// The position being chosen with a remote, in seconds.
  double? _preview;

  /// What was playing when the choice of a position started. The position is
  /// meant for that and nothing else.
  _PlayingIdentity? _chosenOn;

  /// The position that was chosen last, in seconds. It is kept as seconds so
  /// that a length that is corrected meanwhile does not move it.
  double _chosenSeconds = 0;

  void _previewChanged(double? value) {
    if (!mounted) return;
    if (value == null) {
      setState(() => _preview = null);
      return;
    }
    if (_preview == null) _chosenOn = _identityOf(widget.status());
    final seconds = value / 100 * widget.duration;
    _chosenSeconds = seconds;
    setState(() => _preview = seconds);
  }

  /// Sends the position that was chosen, unless something else is playing by
  /// now than when the choice started. The bar is only built again in the
  /// frame after the track changes, and Select can come before that.
  void _commit() {
    final status = widget.status();
    if (_identityOf(status) != _chosenOn) return;
    final duration = status?.duration ?? widget.duration;
    if (duration <= 0) return;
    widget.seekTo(_chosenSeconds.clamp(0.0, duration), status);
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
      onCommit: widget.canSeek && duration > 0 ? (_) => _commit() : null,
      onPreview: _previewChanged,
      builder: (context, value) => Slider(
        value: value,
        onChanged: onChanged,
        style: const SliderThemeData(useThumbBall: false),
      ),
    );
    final preview = _preview;
    return widget.builder(context, slider, preview ?? widget.progressSeconds);
  }
}
