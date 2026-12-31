import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/playing_item_capabilities.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_scenes.dart';
import '../../utils/api/get_lyric_by_track_id.dart';
import '../../utils/playing_item.dart';
import '../../utils/rune_log.dart';
import 'visualizer_controller.dart';

/// The path of the scene that draws the lyrics.
const kCityCraftScenePath = 'builtin:City Craft';

/// Gives the visualizer the lyrics of the song that plays while City Craft is
/// on screen and the user wants them there. It draws nothing itself.
class VisualizerLyrics extends StatefulWidget {
  const VisualizerLyrics({
    super.key,
    required this.controller,
    this.loadLyrics = getLyricByTrackId,
    this.onlineLyricsUpdates,
    @visibleForTesting this.debugSend,
  });

  /// Tells which scene is on screen.
  final VisualizerController controller;

  /// Reads the lyrics of an item; the hub's by default.
  final Future<List<LyricContentLine>> Function(PlayingItem? item) loadLyrics;

  /// Notifies when device-wide online lyrics are toggled; the hub's broadcast
  /// by default.
  final Stream<bool>? onlineLyricsUpdates;

  /// Takes the requests instead of the hub.
  final void Function(SetVisualizerLyricsRequest request)? debugSend;

  @override
  State<VisualizerLyrics> createState() => _VisualizerLyricsState();
}

class _VisualizerLyricsState extends State<VisualizerLyrics> {
  late final PlaybackStatusProvider _status;
  late final VisualizerScenesProvider _scenes;
  late final PlayingItemCapabilitiesProvider? _capabilities;
  late final StreamSubscription<bool> _onlineLyrics;
  bool _onStage = true;

  /// The item whose lyrics are loaded or loading, while there is one.
  PlayingItem? _item;
  List<LyricContentLine> _lines = const [];
  CityLyrics _style = CityLyrics.off;

  /// Counts the loads: only the latest load's answer is kept.
  int _load = 0;
  bool _sentAny = false;

  @override
  void initState() {
    super.initState();
    _status = context.read<PlaybackStatusProvider>()..addListener(_sync);
    _scenes = context.read<VisualizerScenesProvider>()..addListener(_sync);
    _capabilities = context.read<PlayingItemCapabilitiesProvider?>()
      ?..addListener(_sync);
    widget.controller.scenePath.addListener(_sync);
    final updates =
        widget.onlineLyricsUpdates ??
        OnlineLyricsSettingsUpdated.rustSignalStream.map(
          (event) => event.message.enabled,
        );
    _onlineLyrics = updates.listen((enabled) {
      final item = _item;
      if (item == null) return;
      // Those on screen may come from the service that was just turned off.
      if (!enabled) _send(const []);
      unawaited(_loadLyrics(item));
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _onStage = TickerMode.valuesOf(context).enabled;
    _sync();
  }

  @override
  void dispose() {
    _load++;
    _status.removeListener(_sync);
    _scenes.removeListener(_sync);
    _capabilities?.removeListener(_sync);
    widget.controller.scenePath.removeListener(_sync);
    _onlineLyrics.cancel();
    _send(const []);
    super.dispose();
  }

  void _sync() {
    if (!mounted) return;
    final style = _scenes.cityLyrics;
    final wanted =
        _onStage &&
        style != CityLyrics.off &&
        widget.controller.scenePath.value == kCityCraftScenePath;
    final playing = wanted ? _status.playingItem : null;
    final offered =
        _capabilities?.capabilityFor(
          playing,
          (capabilities) => capabilities.getLyricByTrackIdRequest,
        ) ??
        const RequestCapabilityAvailable();
    final item = offered is RequestCapabilityAvailable ? playing : null;

    final restyled = style != _style;
    _style = style;
    if (item != _item) {
      _item = item;
      _load++;
      _send(const []);
      if (item != null) unawaited(_loadLyrics(item));
    } else if (restyled && _lines.isNotEmpty) {
      _send(_lines);
    }
  }

  Future<void> _loadLyrics(PlayingItem item) async {
    final load = ++_load;
    try {
      final lines = await widget.loadLyrics(item);
      if (mounted && load == _load) _send(lines);
    } catch (error) {
      warn$('Could not read the lyrics for City Craft: $error');
      if (mounted && load == _load) _send(const []);
    }
  }

  void _send(List<LyricContentLine> lines) {
    _lines = lines;
    if (lines.isEmpty && !_sentAny) return;
    _sentAny = lines.isNotEmpty;
    final request = SetVisualizerLyricsRequest(
      lines: lines,
      standing: _style == CityLyrics.standing,
    );
    final send = widget.debugSend;
    if (send != null) {
      send(request);
    } else {
      request.sendSignalToRust();
    }
  }

  @override
  Widget build(BuildContext context) => const SizedBox.shrink();
}
