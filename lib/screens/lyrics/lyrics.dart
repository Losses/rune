import 'dart:async';
import 'dart:math';

import 'package:provider/provider.dart';
import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/playing_item.dart';
import '../../utils/api/get_lyric_by_track_id.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/status.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/playing_item_capabilities.dart';

import 'band_screen_lyrics.dart';
import 'widgets/lyrics_layout.dart';

class LyricsPage extends StatefulWidget {
  const LyricsPage({
    super.key,
    this.loadLyrics,
    this.onlineLyricsUpdates,
  });

  /// Reads the lyrics of an item; the hub's by default.
  final Future<List<LyricContentLine>> Function(PlayingItem? item)? loadLyrics;

  /// Notifies when device-wide online lyrics are toggled; the hub's broadcast
  /// by default.
  final Stream<bool>? onlineLyricsUpdates;

  @override
  State<LyricsPage> createState() => _LyricsPageState();
}

// The end time the lyric parser gives the last line (`DUMMY_END_TIME`, 9999
// minutes); it is replaced with the track duration.
const _sentinelEndTime = 599940000;

// How far the interpolated position may run ahead of the last real update.
const _maxInterpolationLeadMs = 150.0;

// A real position further than this from the extrapolated one is a seek.
const _seekThresholdMs = 300.0;

class _LyricsPageState extends State<LyricsPage>
    with SingleTickerProviderStateMixin, WidgetsBindingObserver {
  PlayingItem? _cachedPlayingItem;
  Future<List<LyricContentLine>>? _lyric;
  List<LyricContentLine> _rawLyrics = [];

  // What the playing item's library declares about its lyrics.
  RequestCapability _offered = const RequestCapabilityAvailable();
  // Counts the loads of lyrics. Only the latest load's answer is kept, as an
  // earlier one for the same song may answer after it.
  int _lyricLoad = 0;
  PlayingItemCapabilitiesProvider? _capabilities;
  StreamSubscription<bool>? _onlineLyricsSubscription;

  List<LyricContentLine> _normalizedLyrics = [];
  List<LyricContentLine>? _normalizedSource;
  int _normalizedDuration = -1;

  late PlaybackStatusProvider playbackStatus;
  // Whether [playbackStatus] has the listener, which is added once however
  // often the dependencies change.
  bool _listeningToStatus = false;

  // Playback position in milliseconds, extrapolated between the 100 ms status
  // updates. Only the active line's sections listen to it.
  final ValueNotifier<double> _interpolatedTime = ValueNotifier(0);
  final Stopwatch _clock = Stopwatch()..start();
  late final Ticker _ticker = createTicker(_onTick);
  double _anchorMs = 0;
  int _anchorMicros = 0;
  double _durationMs = 0;
  bool _isPlaying = false;
  bool _appPaused = false;
  bool _tickerEnabled = true;
  bool _hasWordTimedLyrics = false;

  // Cached display widget to skip rebuilding LyricsLayoutDisplay/LyricsDisplay
  // on 100ms ticks when no visible line state or blur bucket changed.
  Widget? _cachedDisplay;
  PlayingItem? _cachedDisplayItem;
  List<LyricContentLine>? _cachedDisplayLyrics;
  bool? _cachedDisplayIsBandOrDock;
  List<int> _cachedDisplayActiveLines = const [];
  int _cachedDisplayNextUpcoming = -1;
  List<int> _cachedDisplayLineStates = const [];

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  void _setRawLyrics(List<LyricContentLine> lyrics) {
    _rawLyrics = lyrics;
    _hasWordTimedLyrics = lyrics.any((line) => line.sections.length > 1);
  }

  void _updateTickerState() {
    final shouldRun =
        _isPlaying && _hasWordTimedLyrics && !_appPaused && _tickerEnabled;
    if (shouldRun && !_ticker.isActive) {
      _ticker.start();
    } else if (!shouldRun && _ticker.isActive) {
      _ticker.stop();
    }
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appPaused = _isBackgroundState(WidgetsBinding.instance.lifecycleState);
    _subscribeOnlineLyrics();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final paused = _isBackgroundState(state);
    if (paused == _appPaused) return;
    _appPaused = paused;
    if (!paused) {
      _anchorMicros = _clock.elapsedMicroseconds;
      _syncInterpolatedTime();
    }
    _updateTickerState();
  }

  @override
  void didUpdateWidget(covariant LyricsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.onlineLyricsUpdates != oldWidget.onlineLyricsUpdates) {
      _onlineLyricsSubscription?.cancel();
      _subscribeOnlineLyrics();
    }
  }

  void _subscribeOnlineLyrics() {
    final updates =
        widget.onlineLyricsUpdates ??
        OnlineLyricsSettingsUpdated.rustSignalStream.map(
          (event) => event.message.enabled,
        );
    _onlineLyricsSubscription = updates.listen((_) {
      if (!mounted) return;
      if (_offered is RequestCapabilityAvailable &&
          _cachedPlayingItem != null) {
        _startLyricLoad(_cachedPlayingItem);
      }
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();

    final tickerEnabled = TickerMode.valuesOf(context).enabled;
    final tickerEnabledChanged = tickerEnabled != _tickerEnabled;
    _tickerEnabled = tickerEnabled;

    final status = Provider.of<PlaybackStatusProvider>(context, listen: false);
    if (_listeningToStatus && !identical(status, playbackStatus)) {
      playbackStatus.removeListener(_handlePlaybackStatusUpdate);
      playbackStatus.progressNotifier.removeListener(_syncInterpolatedTime);
      _listeningToStatus = false;
    }
    playbackStatus = status;
    final capabilities = Provider.of<PlayingItemCapabilitiesProvider?>(
      context,
      listen: false,
    );
    if (!identical(capabilities, _capabilities)) {
      _capabilities?.removeListener(_handlePlaybackStatusUpdate);
      _capabilities = capabilities?..addListener(_handlePlaybackStatusUpdate);
    }

    if (!_listeningToStatus) {
      playbackStatus.addListener(_handlePlaybackStatusUpdate);
      playbackStatus.progressNotifier.addListener(_syncInterpolatedTime);
      _listeningToStatus = true;
    }
    _handlePlaybackStatusUpdate();
    if (tickerEnabledChanged) {
      if (tickerEnabled) {
        _anchorMicros = _clock.elapsedMicroseconds;
        _syncInterpolatedTime();
      }
      _updateTickerState();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _onlineLyricsSubscription?.cancel();
    playbackStatus.removeListener(_handlePlaybackStatusUpdate);
    playbackStatus.progressNotifier.removeListener(_syncInterpolatedTime);
    _capabilities?.removeListener(_handlePlaybackStatusUpdate);
    _ticker.dispose();
    _interpolatedTime.dispose();
    super.dispose();
  }

  void _onTick(Duration _) {
    final elapsedMs = (_clock.elapsedMicroseconds - _anchorMicros) / 1000.0;
    var time = _anchorMs + min(elapsedMs, _maxInterpolationLeadMs);
    if (_durationMs > 0) time = min(time, _durationMs);

    // Never go backwards between real updates.
    if (time > _interpolatedTime.value) {
      _interpolatedTime.value = time;
    }

    if (elapsedMs >= _maxInterpolationLeadMs ||
        (_durationMs > 0 && time >= _durationMs)) {
      _ticker.stop();
    }
  }

  void _syncInterpolatedTime() {
    final status = playbackStatus.playbackStatus;
    final position = status.progressSeconds * 1000;
    final playing = status.state == PlaybackState.playing;
    _durationMs = status.duration * 1000;

    if (position == _anchorMs && playing == _isPlaying) return;

    final nowMicros = _clock.elapsedMicroseconds;
    final elapsedMs = (nowMicros - _anchorMicros) / 1000.0;

    final isSeek = !playing ||
        !_isPlaying ||
        position < _anchorMs ||
        (position - (_anchorMs + elapsedMs)).abs() > _seekThresholdMs;

    if (isSeek || !_hasWordTimedLyrics) {
      _interpolatedTime.value = position;
    } else if (position > _interpolatedTime.value) {
      _interpolatedTime.value = position;
    }

    _anchorMs = position;
    _anchorMicros = nowMicros;
    _isPlaying = playing;

    _updateTickerState();
  }

  // Normalizing allocates every line, so it is redone only when the lyrics or
  // the track duration change. The sentinel end time is only replaced once the
  // duration is known.
  List<LyricContentLine> _getNormalizedLyrics(int trackDuration) {
    if (identical(_normalizedSource, _rawLyrics) &&
        _normalizedDuration == trackDuration) {
      return _normalizedLyrics;
    }

    int normalizeEnd(int endTime) =>
        endTime >= _sentinelEndTime && trackDuration > 0
            ? trackDuration
            : endTime;

    _normalizedSource = _rawLyrics;
    _normalizedDuration = trackDuration;
    _normalizedLyrics = _rawLyrics.map((line) {
      return LyricContentLine(
        startTime: line.startTime,
        endTime: normalizeEnd(line.endTime),
        sections: line.sections
            .map((section) => LyricContentLineSection(
                  startTime: section.startTime,
                  endTime: normalizeEnd(section.endTime),
                  content: section.content,
                ))
            .toList(),
      );
    }).toList();

    return _normalizedLyrics;
  }

  void _startLyricLoad(PlayingItem? item) {
    setState(() {
      _setRawLyrics(const []);
      _updateTickerState();
      final load = ++_lyricLoad;
      final future = (widget.loadLyrics ?? getLyricByTrackId)(item).then((
        lyrics,
      ) {
        if (mounted && load == _lyricLoad) {
          _setRawLyrics(lyrics);
          _updateTickerState();
        }
        return lyrics;
      });
      // Observe errors even if this load is superseded or cleared (for
      // example when item capabilities flip to hidden before the next build).
      future.ignore();
      _lyric = future;
    });
  }

  _handlePlaybackStatusUpdate() {
    _syncInterpolatedTime();

    final item = playbackStatus.playingItem;
    final offered =
        _capabilities?.capabilityFor(
          item,
          (capabilities) => capabilities.getLyricByTrackIdRequest,
        ) ??
        const RequestCapabilityAvailable();
    if (_cachedPlayingItem != item || _offered != offered) {
      _cachedPlayingItem = item;
      _offered = offered;
      if (offered is RequestCapabilityAvailable) {
        _startLyricLoad(item);
      } else {
        setState(() {
          _setRawLyrics(const []);
          _updateTickerState();
          ++_lyricLoad;
          // Only an item whose library answers about its lyrics is asked: the
          // page stays empty for the others.
          _lyric = null;
        });
      }
    }
  }

  List<int> _computeActiveLines(
    List<LyricContentLine> normalizedLyrics,
    int currentTimeMilliseconds,
  ) {
    final activeLines = <int>[];
    for (final (index, line) in normalizedLyrics.indexed) {
      final isActive =
          currentTimeMilliseconds >= line.startTime &&
          (currentTimeMilliseconds < line.endTime ||
              // A zero-length line is active at its exact start.
              (line.startTime == line.endTime &&
                  currentTimeMilliseconds == line.startTime));
      if (isActive) activeLines.add(index);
    }
    return activeLines;
  }

  int _computeNextUpcomingLine(
    List<LyricContentLine> normalizedLyrics,
    List<int> activeLines,
    int currentTimeMilliseconds,
  ) {
    if (activeLines.isNotEmpty) return -1;
    for (final (index, line) in normalizedLyrics.indexed) {
      if (line.startTime > currentTimeMilliseconds) return index;
    }
    return -1;
  }

  int _computeLineVisualState(
    LyricContentLine line,
    int currentTimeMilliseconds,
    bool isActive,
  ) {
    final startTime = line.sections.isEmpty ? 0 : line.sections.first.startTime;
    final endTime = line.sections.isEmpty
        ? startTime
        : line.sections.last.endTime;
    final isPassed = line.endTime <= currentTimeMilliseconds;
    final isStatic =
        line.endTime + 500 < currentTimeMilliseconds ||
        line.startTime - 500 > currentTimeMilliseconds;

    int blurBucket = 0;
    if (!isActive) {
      final timeDiff = isPassed
          ? currentTimeMilliseconds - endTime
          : startTime - currentTimeMilliseconds;
      const maxTimeDiff = 5000.0;
      if (timeDiff >= maxTimeDiff) {
        blurBucket = 12;
      } else if (timeDiff > 0) {
        blurBucket = ((timeDiff / maxTimeDiff) * 3.0 * 4).round();
      }
    }

    return blurBucket | (isPassed ? 16 : 0) | (isStatic ? 32 : 0);
  }

  Widget _buildCachedDisplay({
    required List<LyricContentLine> lyrics,
    required int currentTimeMilliseconds,
    required bool isBandOrDock,
  }) {
    final activeLines = _computeActiveLines(lyrics, currentTimeMilliseconds);
    final nextUpcoming = _computeNextUpcomingLine(
      lyrics,
      activeLines,
      currentTimeMilliseconds,
    );

    final cached = _cachedDisplay;
    var canReuse =
        cached != null &&
        _cachedDisplayItem == _cachedPlayingItem &&
        identical(_cachedDisplayLyrics, lyrics) &&
        _cachedDisplayIsBandOrDock == isBandOrDock &&
        _cachedDisplayNextUpcoming == nextUpcoming &&
        _cachedDisplayActiveLines.length == activeLines.length &&
        _cachedDisplayLineStates.length == lyrics.length;

    if (canReuse) {
      for (var i = 0; i < activeLines.length; i++) {
        if (_cachedDisplayActiveLines[i] != activeLines[i]) {
          canReuse = false;
          break;
        }
      }
    }

    if (canReuse) {
      var activeIdx = 0;
      for (var i = 0; i < lyrics.length; i++) {
        final isActive =
            activeIdx < activeLines.length && activeLines[activeIdx] == i;
        if (isActive) activeIdx++;
        if (_computeLineVisualState(
              lyrics[i],
              currentTimeMilliseconds,
              isActive,
            ) !=
            _cachedDisplayLineStates[i]) {
          canReuse = false;
          break;
        }
      }
    }

    if (canReuse) return cached!;

    final lineStates = List<int>.filled(lyrics.length, 0);
    var activeIdx = 0;
    for (var i = 0; i < lyrics.length; i++) {
      final isActive =
          activeIdx < activeLines.length && activeLines[activeIdx] == i;
      if (isActive) activeIdx++;
      lineStates[i] = _computeLineVisualState(
        lyrics[i],
        currentTimeMilliseconds,
        isActive,
      );
    }

    final display = LyricsLayoutDisplay(
      item: _cachedPlayingItem,
      lyrics: lyrics,
      currentTimeMilliseconds: currentTimeMilliseconds,
      activeLines: activeLines,
      interpolatedTime: _interpolatedTime,
      rotateForMini: isBandOrDock,
    );
    _cachedDisplay = display;
    _cachedDisplayItem = _cachedPlayingItem;
    _cachedDisplayLyrics = lyrics;
    _cachedDisplayIsBandOrDock = isBandOrDock;
    _cachedDisplayActiveLines = activeLines;
    _cachedDisplayNextUpcoming = nextUpcoming;
    _cachedDisplayLineStates = lineStates;
    return display;
  }

  @override
  Widget build(BuildContext context) {
    return FutureBuilder(
      future: _lyric,
      builder: (context, snapshot) {
        if (_lyric == null || snapshot.data == null) return Container();

        Widget buildDisplay(
          BuildContext context, {
          required bool isBandOrDock,
        }) {
          return Selector<
            PlaybackStatusProvider,
            ({int trackDuration, List<LyricContentLine> lyrics})
          >(
            selector: (_, status) {
              final trackDuration = (status.playbackStatus.duration * 1000)
                  .round();
              return (
                trackDuration: trackDuration,
                lyrics: _getNormalizedLyrics(trackDuration),
              );
            },
            builder: (context, trackMeta, child) {
              return ValueListenableBuilder<
                ({double progressSeconds, double progressPercentage})
              >(
                valueListenable: playbackStatus.progressNotifier,
                builder: (context, progress, _) {
                  final currentTimeMilliseconds =
                      (progress.progressSeconds * 1000).round();
                  return _buildCachedDisplay(
                    lyrics: trackMeta.lyrics,
                    currentTimeMilliseconds: currentTimeMilliseconds,
                    isBandOrDock: isBandOrDock,
                  );
                },
              );
            },
          );
        }

        return DeviceTypeBuilder(
          deviceType: const [
            DeviceType.band,
            DeviceType.dock,
            DeviceType.zune,
            DeviceType.tv,
          ],
          builder: (context, activeBreakpoint) {
            if (activeBreakpoint == DeviceType.dock ||
                activeBreakpoint == DeviceType.band) {
              return PageContentFrame(
                child: BandScreenLyricsView(
                  item: _cachedPlayingItem,
                  lyrics: _rawLyrics,
                  currentTimeMilliseconds: 0,
                  activeLines: const [],
                  interpolatedTime: _interpolatedTime,
                  displayBuilder: (context) =>
                      buildDisplay(context, isBandOrDock: true),
                ),
              );
            }

            return LyricsLayout(
              item: _cachedPlayingItem,
              lyrics: _rawLyrics,
              currentTimeMilliseconds: 0,
              activeLines: const [],
              interpolatedTime: _interpolatedTime,
              displayBuilder: (context) =>
                  buildDisplay(context, isBandOrDock: false),
            );
          },
        );
      },
    );
  }
}
