import 'dart:convert';

import 'package:collection/collection.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/visualizer_scenes.dart';
import 'pixel_font_characters.dart';

/// The path of the scene that draws the lyrics.
const kCityCraftScenePath = 'builtin:City Craft';

/// The most that the visualizer takes: `SONG_LINES` and `LINE_LETTERS` in
/// `visualizer/src/lyrics.rs`.
const _songLines = 2000;
const _lineLetters = 240;

final _letter = RegExp(r'[\p{Alphabetic}\p{N}]', unicode: true);

/// The marks that belong on the letter before them, but not those that only
/// choose the look of an emoji or a kanji.
final _mark = RegExp(
  r'(?![\uFE00-\uFE0F\u{E0100}-\u{E01EF}])\p{M}',
  unicode: true,
);

final _sign = RegExp(r'[^\p{L}\p{N}]', unicode: true);

/// Where the characters of the font begin and end, in turns.
final List<int> _fontEdges = () {
  final edges = <int>[];
  var edge = 0, gap = 0, shift = 0;
  for (final byte in base64.decode(kPixelFontCharacters)) {
    gap |= (byte & 127) << shift;
    shift += 7;
    if (byte > 127) continue;
    edges.add(edge += gap);
    gap = shift = 0;
  }
  return edges;
}();

/// Whether the font of City Craft has the character [rune].
@visibleForTesting
bool pixelFontHas(int rune) {
  var from = 0, to = _fontEdges.length;
  while (from < to) {
    final middle = (from + to) ~/ 2;
    if (_fontEdges[middle] <= rune) {
      from = middle + 1;
    } else {
      to = middle;
    }
  }
  return from.isOdd;
}

/// Whether the scene shows [line] whole, but for signs such as emoji. It leaves
/// out what the font lacks, and a line that lacks more than a quarter of its
/// letters; this asks for more, so that the page never loses a line.
bool _canBeDrawn(LyricContentLine line) {
  final text = line.sections.map((section) => section.content).join();
  if (line.sections.length > _lineLetters || text.runes.length > _lineLetters) {
    return false;
  }
  // The scene cannot put a separate mark on its letter.
  if (_mark.hasMatch(text)) return false;
  var letters = 0, lacking = 0;
  for (final match in _letter.allMatches(text)) {
    letters++;
    if (!pixelFontHas(match[0]!.runes.single)) lacking++;
  }
  return lacking * 10 <= letters;
}

/// Whether some of [lyrics] begin together but differ, as a line and its
/// translation do: the scene shows only the first of them.
bool _haveTranslations(List<LyricContentLine> lyrics) {
  final lines = lyrics.sortedBy((line) => line.startTime);
  var (start, before) = (0, '');
  for (final line in lines) {
    final text = line.sections
        .map((section) => section.content)
        .join()
        .replaceAll(_sign, '')
        .toLowerCase();
    if (text.isEmpty) continue;
    // The visualizer counts in seconds, where 50 ms can be a little less.
    if (before.isNotEmpty && line.startTime - start <= 50 && text != before) {
      return true;
    }
    (start, before) = (line.startTime, text);
  }
  return false;
}

/// Whether the scene at [path] can draw all of [lyrics]: it needs their times,
/// one line at a time, and letters that it has.
bool sceneDrawsLyrics(String? path, List<LyricContentLine> lyrics) =>
    path == kCityCraftScenePath &&
    lyrics.length <= _songLines &&
    lyrics.any((line) => line.startTime > 0 || line.endTime > 0) &&
    lyrics.every(_canBeDrawn) &&
    !_haveTranslations(lyrics);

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
