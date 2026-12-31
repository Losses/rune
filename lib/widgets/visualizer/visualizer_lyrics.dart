import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/visualizer_scenes.dart';
import 'visualizer_controller.dart';

/// The path of the scene that draws the lyrics.
const kCityCraftScenePath = 'builtin:City Craft';

/// Whether the scene at [path] can draw [lyrics]: it needs their times.
bool sceneDrawsLyrics(String? path, List<LyricContentLine> lyrics) =>
    path == kCityCraftScenePath &&
    lyrics.any((line) => line.startTime > 0 || line.endTime > 0);

/// Gives the visualizer the [lyrics] of the song that plays while a scene that
/// draws them is on screen. It draws nothing itself.
class VisualizerLyrics extends StatefulWidget {
  const VisualizerLyrics({
    super.key,
    required this.controller,
    required this.lyrics,
    this.send = sendToRust,
  });

  /// Tells which scene is on screen.
  final VisualizerController controller;

  /// The lyrics of the song that plays; empty while there are none.
  final List<LyricContentLine> lyrics;

  /// Takes the requests; the hub by default.
  final void Function(SetVisualizerLyricsRequest request) send;

  /// Sends [request] to the hub.
  static void sendToRust(SetVisualizerLyricsRequest request) =>
      request.sendSignalToRust();

  @override
  State<VisualizerLyrics> createState() => _VisualizerLyricsState();
}

class _VisualizerLyricsState extends State<VisualizerLyrics> {
  late final VisualizerScenesProvider _scenes;
  bool _onStage = true;

  /// What the visualizer has now.
  List<LyricContentLine> _sent = const [];
  CityLyrics? _sentStyle;

  @override
  void initState() {
    super.initState();
    _scenes = context.read<VisualizerScenesProvider>()..addListener(_sync);
    widget.controller.scenePath.addListener(_sync);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _onStage = TickerMode.valuesOf(context).enabled;
    _sync();
  }

  @override
  void didUpdateWidget(VisualizerLyrics oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(widget.controller, oldWidget.controller)) {
      oldWidget.controller.scenePath.removeListener(_sync);
      widget.controller.scenePath.addListener(_sync);
    }
    _sync();
  }

  @override
  void dispose() {
    _scenes.removeListener(_sync);
    widget.controller.scenePath.removeListener(_sync);
    _give(const []);
    super.dispose();
  }

  void _sync() {
    final path = widget.controller.scenePath.value;
    final wanted = _onStage && sceneDrawsLyrics(path, widget.lyrics);
    _give(wanted ? widget.lyrics : const []);
  }

  void _give(List<LyricContentLine> lyrics) {
    final style = _scenes.cityLyrics;
    if (lyrics.isEmpty
        ? _sent.isEmpty
        : identical(lyrics, _sent) && style == _sentStyle) {
      return;
    }
    _sent = lyrics;
    _sentStyle = style;
    widget.send(
      SetVisualizerLyricsRequest(
        lines: lyrics,
        standing: style == CityLyrics.standing,
      ),
    );
  }

  @override
  Widget build(BuildContext context) => const SizedBox.shrink();
}
