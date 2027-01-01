import 'dart:async';
import 'dart:math';

import 'package:provider/provider.dart';
import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/rune_log.dart';
import '../../utils/playing_item.dart';
import '../../utils/api/get_lyric_by_track_id.dart';
import '../../utils/api/online_lyrics.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_lyrics.dart';
import '../../bindings/bindings.dart' hide listEquals;
import '../../providers/status.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/playing_item_capabilities.dart';

import 'band_screen_lyrics.dart';
import 'widgets/lyrics_backdrop.dart';
import 'widgets/lyrics_layout.dart';

class LyricsPage extends StatefulWidget {
  const LyricsPage({
    super.key,
    this.loadLyrics,
    this.onlineLyricsUpdates,
    this.onlineLyricsStatusUpdates,
    this.buildSceneSurface = LyricsBackdrop.visualizer,
    this.loadScene = LyricsBackdrop.loadInVisualizer,
    this.sendSceneLyrics = VisualizerLyrics.sendToRust,
  });

  /// Reads the lyrics of an item; the hub's by default.
  final Future<List<LyricContentLine>> Function(PlayingItem? item)? loadLyrics;

  /// Notifies when device-wide online lyrics are toggled; the hub's broadcast
  /// by default.
  final Stream<bool>? onlineLyricsUpdates;

  /// Notifies when online lyrics settings or cache generation change; the hub's
  /// broadcast by default.
  final Stream<OnlineLyricsStatus>? onlineLyricsStatusUpdates;

  /// Builds what draws the scene behind the lyrics; the visualizer by default.
  final Widget Function(VisualizerController controller) buildSceneSurface;

  /// Changes to the scene at a path; asks the visualizer by default.
  final void Function(String path) loadScene;

  /// Takes the lyrics for a scene that draws them; the hub by default.
  final void Function(SetVisualizerLyricsRequest request) sendSceneLyrics;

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
  bool _loadingLyrics = false;

  // What the playing item's library declares about its lyrics.
  RequestCapability _offered = const RequestCapabilityAvailable();
  // Counts the loads of lyrics. Only the latest load's answer is kept, as an
  // earlier one for the same song may answer after it.
  int _lyricLoad = 0;
  PlayingItemCapabilitiesProvider? _capabilities;
  StreamSubscription<bool>? _onlineLyricsSubscription;
  StreamSubscription<({bool enabled, int cacheGeneration})>?
  _onlineLyricsEventSubscription;
  bool? _lastOnlineLyricsEnabled;
  int? _lastOnlineLyricsCacheGeneration;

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
  bool? _cachedDisplayIsPlaying;
  bool? _cachedDisplayHasWordTimed;
  int _cachedDisplayValidFromMs = 0;
  int _cachedDisplayValidUntilMs = 0;
  List<int> _cachedDisplayActiveLines = const [];
  int _cachedDisplayNextUpcoming = -1;
  List<int> _cachedDisplayLineStates = const [];

  static const int _minValidTimeMs = -0x3fffffff;
  static const int _maxValidTimeMs = 0x3fffffff;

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
    if (widget.onlineLyricsUpdates != oldWidget.onlineLyricsUpdates ||
        widget.onlineLyricsStatusUpdates !=
            oldWidget.onlineLyricsStatusUpdates) {
      _onlineLyricsSubscription?.cancel();
      _onlineLyricsSubscription = null;
      _onlineLyricsEventSubscription?.cancel();
      _onlineLyricsEventSubscription = null;
      _subscribeOnlineLyrics();
    }
  }

  void _subscribeOnlineLyrics() {
    if (widget.onlineLyricsStatusUpdates != null) {
      _onlineLyricsEventSubscription = widget.onlineLyricsStatusUpdates!
          .map(
            (status) => (
              enabled: status.enabled,
              cacheGeneration: status.cacheGeneration,
            ),
          )
          .listen((event) {
            if (!mounted) return;
            _handleOnlineLyricsUpdate(
              enabled: event.enabled,
              cacheGeneration: event.cacheGeneration,
            );
          });
      return;
    }
    if (widget.onlineLyricsUpdates != null) {
      _onlineLyricsSubscription = widget.onlineLyricsUpdates!.listen((enabled) {
        if (!mounted) return;
        _handleOnlineLyricsUpdate(enabled: enabled);
      });
      return;
    }
    _onlineLyricsEventSubscription = OnlineLyricsSettingsUpdated
        .rustSignalStream
        .map(
          (event) => (
            enabled: event.message.enabled,
            cacheGeneration: event.message.cacheGeneration.toInt(),
          ),
        )
        .listen((event) {
          if (!mounted) return;
          _handleOnlineLyricsUpdate(
            enabled: event.enabled,
            cacheGeneration: event.cacheGeneration,
          );
        });
  }

  void _handleOnlineLyricsUpdate({
    required bool enabled,
    int? cacheGeneration,
  }) {
    final toggled =
        _lastOnlineLyricsEnabled == null || _lastOnlineLyricsEnabled != enabled;
    final cleared =
        cacheGeneration != null &&
        (_lastOnlineLyricsCacheGeneration == null ||
            _lastOnlineLyricsCacheGeneration != cacheGeneration);
    _lastOnlineLyricsEnabled = enabled;
    if (cacheGeneration != null) {
      _lastOnlineLyricsCacheGeneration = cacheGeneration;
    }
    if (!toggled && !cleared && cacheGeneration != null) return;
    _cachedDisplay = null;
    if (_offered is RequestCapabilityAvailable && _cachedPlayingItem != null) {
      _startLyricLoad(_cachedPlayingItem);
    }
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
    _onlineLyricsEventSubscription?.cancel();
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
    final playing = status.state == PlaybackState.playing && !status.buffering;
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
      _cachedDisplay = null;
      _setRawLyrics(const []);
      _updateTickerState();
      _loadingLyrics = true;
      final load = ++_lyricLoad;
      void finish(List<LyricContentLine> lyrics) {
        if (!mounted || load != _lyricLoad) return;
        setState(() {
          _loadingLyrics = false;
          _setRawLyrics(lyrics);
          _updateTickerState();
        });
      }

      final future = (widget.loadLyrics ?? getLyricByTrackId)(item).then(
        (lyrics) {
          finish(lyrics);
          return lyrics;
        },
        onError: (Object error) {
          warn$('Could not read the lyrics: $error');
          finish(const []);
          return const <LyricContentLine>[];
        },
      );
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
          _loadingLyrics = false;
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

  static int _computeBlurBucket(int timeDiff) {
    if (timeDiff >= 5000) return 12;
    if (timeDiff <= 0) return 0;
    return ((timeDiff / 5000.0) * 3.0 * 4).round();
  }

  /// Computes the maximal half-open interval `[validFromMs, validUntilMs)`
  /// around [t] during which `activeLines`, `nextUpcoming`, `isPassed`,
  /// `isStatic`, and every line's quantized blur bucket remain identical.
  static ({int fromMs, int untilMs}) _computeValidInterval(
    List<LyricContentLine> lyrics,
    int t,
  ) {
    var fromMs = _minValidTimeMs;
    var untilMs = _maxValidTimeMs;

    void clampLower(int bound) {
      if (bound > fromMs) fromMs = bound;
    }

    void clampUpper(int bound) {
      if (bound < untilMs) untilMs = bound;
    }

    for (final line in lyrics) {
      final lineStart = line.startTime;
      final lineEnd = line.endTime;

      // Active / passed transitions.
      final bool isActive;
      if (lineStart == lineEnd) {
        if (t < lineStart) {
          clampUpper(lineStart);
          isActive = false;
        } else if (t == lineStart) {
          clampLower(lineStart);
          clampUpper(lineStart + 1);
          isActive = true;
        } else {
          clampLower(lineStart + 1);
          isActive = false;
        }
      } else {
        if (t < lineStart) {
          clampUpper(lineStart);
          isActive = false;
        } else if (t < lineEnd) {
          clampLower(lineStart);
          clampUpper(lineEnd);
          isActive = true;
        } else {
          clampLower(lineEnd);
          isActive = false;
        }
      }

      // isStatic = lineEnd + 500 < t || lineStart - 500 > t.
      final staticBefore = lineStart - 500;
      if (t < staticBefore) {
        clampUpper(staticBefore);
      } else {
        clampLower(staticBefore);
      }
      final staticAfter = lineEnd + 501;
      if (t < staticAfter) {
        clampUpper(staticAfter);
      } else {
        clampLower(staticAfter);
      }

      if (!isActive) {
        final secStart = line.sections.isEmpty
            ? 0
            : line.sections.first.startTime;
        final secEnd = line.sections.isEmpty
            ? secStart
            : line.sections.last.endTime;
        final isPassed = lineEnd <= t;
        final timeDiff = isPassed ? t - secEnd : secStart - t;
        final b = _computeBlurBucket(timeDiff);

        var minDiff = b == 0
            ? _minValidTimeMs
            : ((b - 0.5) * (5000.0 / 12.0)).floor();
        if (b > 0) {
          while (minDiff < timeDiff && _computeBlurBucket(minDiff) < b) {
            minDiff++;
          }
          while (minDiff > 0 && _computeBlurBucket(minDiff - 1) == b) {
            minDiff--;
          }
        }
        var maxDiff = b == 12
            ? _maxValidTimeMs
            : ((b + 0.5) * (5000.0 / 12.0)).ceil();
        if (b < 12) {
          while (maxDiff > timeDiff && _computeBlurBucket(maxDiff - 1) > b) {
            maxDiff--;
          }
          while (maxDiff <= 5000 && _computeBlurBucket(maxDiff) == b) {
            maxDiff++;
          }
        }

        if (isPassed) {
          if (b > 0) clampLower(secEnd + minDiff);
          if (b < 12) clampUpper(secEnd + maxDiff);
        } else {
          if (b > 0) clampUpper(secStart - minDiff + 1);
          if (b < 12) clampLower(secStart - maxDiff + 1);
        }
      }
    }

    return (fromMs: fromMs, untilMs: untilMs);
  }

  Widget _buildCachedDisplay({
    required List<LyricContentLine> lyrics,
    required int currentTimeMilliseconds,
    required bool isBandOrDock,
  }) {
    final cached = _cachedDisplay;
    if (cached != null &&
        _cachedDisplayItem == _cachedPlayingItem &&
        identical(_cachedDisplayLyrics, lyrics) &&
        _cachedDisplayIsBandOrDock == isBandOrDock &&
        _cachedDisplayIsPlaying == _isPlaying &&
        _cachedDisplayHasWordTimed == _hasWordTimedLyrics &&
        currentTimeMilliseconds >= _cachedDisplayValidFromMs &&
        currentTimeMilliseconds < _cachedDisplayValidUntilMs) {
      return cached;
    }

    final activeLines = _computeActiveLines(lyrics, currentTimeMilliseconds);
    final nextUpcoming = _computeNextUpcomingLine(
      lyrics,
      activeLines,
      currentTimeMilliseconds,
    );

    var canReuse =
        cached != null &&
        _cachedDisplayItem == _cachedPlayingItem &&
        identical(_cachedDisplayLyrics, lyrics) &&
        _cachedDisplayIsBandOrDock == isBandOrDock &&
        _cachedDisplayIsPlaying == _isPlaying &&
        _cachedDisplayHasWordTimed == _hasWordTimedLyrics &&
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

    final interval = _computeValidInterval(lyrics, currentTimeMilliseconds);
    _cachedDisplayValidFromMs = interval.fromMs;
    _cachedDisplayValidUntilMs = interval.untilMs;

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
    _cachedDisplayIsPlaying = _isPlaying;
    _cachedDisplayHasWordTimed = _hasWordTimedLyrics;
    _cachedDisplayActiveLines = activeLines;
    _cachedDisplayNextUpcoming = nextUpcoming;
    _cachedDisplayLineStates = lineStates;
    return display;
  }

  @override
  Widget build(BuildContext context) {
    return LyricsBackdrop(
      lyrics: _loadingLyrics ? null : _rawLyrics,
      buildSurface: widget.buildSceneSurface,
      loadScene: widget.loadScene,
      sendLyrics: widget.sendSceneLyrics,
      child: _buildPage(),
    );
  }

  Widget _buildPage() {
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
              return _ScopedLyricsProgressBuilder(
                progressNotifier: playbackStatus.progressNotifier,
                lyrics: trackMeta.lyrics,
                item: _cachedPlayingItem,
                isBandOrDock: isBandOrDock,
                isPlaying: _isPlaying,
                hasWordTimedLyrics: _hasWordTimedLyrics,
                validIntervalProvider: () => (
                  fromMs: _cachedDisplayValidFromMs,
                  untilMs: _cachedDisplayValidUntilMs,
                ),
                builder: (currentTimeMilliseconds) => _buildCachedDisplay(
                  lyrics: trackMeta.lyrics,
                  currentTimeMilliseconds: currentTimeMilliseconds,
                  isBandOrDock: isBandOrDock,
                ),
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

/// Listens to [progressNotifier] and only triggers a rebuild when playback
/// exits the cached display's `[fromMs, untilMs)` validity interval or when
/// track/layout inputs change.
class _ScopedLyricsProgressBuilder extends StatefulWidget {
  final ValueNotifier<({double progressSeconds, double progressPercentage})>
      progressNotifier;
  final List<LyricContentLine> lyrics;
  final PlayingItem? item;
  final bool isBandOrDock;
  final bool isPlaying;
  final bool hasWordTimedLyrics;
  final ({int fromMs, int untilMs}) Function() validIntervalProvider;
  final Widget Function(int currentTimeMilliseconds) builder;

  const _ScopedLyricsProgressBuilder({
    required this.progressNotifier,
    required this.lyrics,
    required this.item,
    required this.isBandOrDock,
    required this.isPlaying,
    required this.hasWordTimedLyrics,
    required this.validIntervalProvider,
    required this.builder,
  });

  @override
  State<_ScopedLyricsProgressBuilder> createState() =>
      _ScopedLyricsProgressBuilderState();
}

class _ScopedLyricsProgressBuilderState
    extends State<_ScopedLyricsProgressBuilder> {
  late int _currentTimeMs =
      (widget.progressNotifier.value.progressSeconds * 1000).round();

  @override
  void initState() {
    super.initState();
    widget.progressNotifier.addListener(_onProgressChanged);
  }

  @override
  void didUpdateWidget(covariant _ScopedLyricsProgressBuilder oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.progressNotifier, widget.progressNotifier)) {
      oldWidget.progressNotifier.removeListener(_onProgressChanged);
      widget.progressNotifier.addListener(_onProgressChanged);
    }
    _currentTimeMs =
        (widget.progressNotifier.value.progressSeconds * 1000).round();
  }

  @override
  void dispose() {
    widget.progressNotifier.removeListener(_onProgressChanged);
    super.dispose();
  }

  void _onProgressChanged() {
    final nextMs =
        (widget.progressNotifier.value.progressSeconds * 1000).round();
    final interval = widget.validIntervalProvider();
    if (nextMs >= interval.fromMs && nextMs < interval.untilMs) {
      return;
    }
    if (nextMs == _currentTimeMs) return;
    setState(() {
      _currentTimeMs = nextMs;
    });
  }

  @override
  Widget build(BuildContext context) {
    return widget.builder(_currentTimeMs);
  }
}
