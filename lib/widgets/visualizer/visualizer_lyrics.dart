import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/visualizer_scenes.dart';

/// The path of the scene that draws the lyrics.
const kCityCraftScenePath = 'builtin:City Craft';

final _letter = RegExp(r'[\p{L}\p{M}]', unicode: true);

/// The letters that the font of the scene has: `pixel_city/lyrics.rs` leaves
/// out a line that has too many others.
final _drawnLetter = RegExp(
  r'[\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}\p{scx=Han}'
  r'\p{scx=Hiragana}\p{scx=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}]',
  unicode: true,
);

bool _canBeDrawn(LyricContentLine line) {
  final text = line.sections.map((section) => section.content).join();
  final letters = _letter.allMatches(text).map((match) => match[0]!);
  final lacking = letters.where((letter) => !_drawnLetter.hasMatch(letter));
  return lacking.length * 10 <= letters.length;
}

/// Whether the scene at [path] can draw all of [lyrics]: it needs their times,
/// and letters that it has.
bool sceneDrawsLyrics(String? path, List<LyricContentLine> lyrics) =>
    path == kCityCraftScenePath &&
    lyrics.any((line) => line.startTime > 0 || line.endTime > 0) &&
    lyrics.every(_canBeDrawn);

/// Gives the visualizer the [lyrics] that its scene is to draw. It draws
/// nothing itself.
class VisualizerLyrics extends StatefulWidget {
  const VisualizerLyrics({
    super.key,
    required this.lyrics,
    this.send = sendToRust,
  });

  /// The lyrics of the song that plays; empty while the scene is to draw none.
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
    _sync();
  }

  @override
  void dispose() {
    _scenes.removeListener(_sync);
    _give(const []);
    super.dispose();
  }

  void _sync() => _give(_onStage ? widget.lyrics : const []);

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
