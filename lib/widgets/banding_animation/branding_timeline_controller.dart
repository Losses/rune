import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';

/// Sample-accurate audio-master timeline controller for the startup branding
/// animation.
///
/// Driven by a single [Ticker], it extrapolates animation time smoothly at
/// vsync rate and continuously synchronizes against Rust [SfxPlaybackClock]
/// events when audio is enabled:
/// - `|err| < 16 ms`: deadband (keeps 1.0x rate to ignore audio callback jitter)
/// - `16 ms <= |err| <= 80 ms`: smooth rate slew (`1.0 +/- 0.08`)
/// - `|err| > 80 ms`: hard snap to recover immediately from system stalls
///
/// When audio is muted, unavailable, or times out waiting for the first sample,
/// it seamlessly runs on the local vsync clock.
class BrandingTimelineController extends ChangeNotifier
    implements ValueListenable<double> {
  BrandingTimelineController({
    required TickerProvider vsync,
    this.onMainMount,
    this.onMainReveal,
    this.onCompleted,
    this.startupTimeout = defaultStartupTimeout,
  }) : _vsync = vsync;

  /// Active visual duration in milliseconds (trims the invisible 4000-4500ms tail).
  static const int totalDurationMs = 4000;

  /// Time at which the hidden main app tree should mount before the reveal handoff.
  static const int mainMountMs = 3200;

  /// Time at which the main app ScaleFadeContainer reveal begins.
  static const int mainRevealMs = 3850;

  /// Clock error below which no rate adjustment is applied.
  static const double deadbandMs = 16.0;

  /// Clock error above which the timeline snaps directly to the audio clock.
  static const double snapThresholdMs = 80.0;

  /// Maximum proportional playback rate slew applied in the 16-80ms band.
  static const double maxSlewAdjustment = 0.08;

  /// Bounded wait for the audio device callback to pull the first sample.
  static const Duration defaultStartupTimeout = Duration(milliseconds: 400);

  static int _nextSeqId = 1;

  /// Allocates a monotonically increasing sequence ID for an SFX request.
  static int allocateSeqId() => _nextSeqId++;

  final TickerProvider _vsync;
  final VoidCallback? onMainMount;
  final VoidCallback? onMainReveal;
  final VoidCallback? onCompleted;
  final Duration startupTimeout;

  Ticker? _ticker;
  StreamSubscription<RustSignalPack<SfxPlaybackClock>>? _clockSub;

  double _positionMs = 0.0;
  double _playbackRate = 1.0;
  bool _started = false;
  bool _waitingForAudioStart = false;
  bool _usingLocalClock = false;
  bool _completed = false;
  bool _mainMountNotified = false;
  bool _mainRevealNotified = false;
  bool _disposed = false;

  Duration? _lastTickElapsed;
  Duration _waitElapsed = Duration.zero;
  int? _activeSeqId;

  /// Current timeline position in milliseconds, clamped to `[0, totalDurationMs]`.
  double get positionMs => _positionMs;

  /// Normalized timeline progress in `[0.0, 1.0]`.
  double get progress => (_positionMs / totalDurationMs).clamp(0.0, 1.0);

  @override
  double get value => progress;

  bool get isStarted => _started;
  bool get isWaitingForAudioStart => _waitingForAudioStart;
  bool get isUsingLocalClock => _usingLocalClock;
  bool get isCompleted => _completed;
  double get playbackRate => _playbackRate;

  /// Starts the timeline once. Subsequent calls are ignored.
  ///
  /// When [withAudio] is true and [seqId] is omitted, the ticker starts
  /// immediately in the waiting-for-audio state so the first frame anchors
  /// cleanly while the SFX path is resolved asynchronously; call [attachAudio]
  /// or [fallbackToLocalClock] once the SFX configuration is known.
  void start({
    required bool withAudio,
    int? seqId,
    Stream<RustSignalPack<SfxPlaybackClock>>? clockStream,
  }) {
    if (_started || _disposed) {
      return;
    }
    _started = true;
    _activeSeqId = withAudio ? seqId : null;
    _waitingForAudioStart = withAudio;
    _usingLocalClock = !withAudio;
    _playbackRate = 1.0;
    _lastTickElapsed = null;
    _waitElapsed = Duration.zero;

    if (withAudio && seqId != null && clockStream != null) {
      attachAudio(seqId: seqId, clockStream: clockStream);
    }

    _ticker = _vsync.createTicker(onTick)..start();
  }

  /// Attaches an active Rust SFX sequence ID and clock stream after [start].
  void attachAudio({
    required int seqId,
    required Stream<RustSignalPack<SfxPlaybackClock>> clockStream,
  }) {
    if (_disposed || _completed) {
      return;
    }
    _activeSeqId = seqId;
    _clockSub?.cancel();
    _clockSub = clockStream.listen((pack) {
      handleAudioClockEvent(
        seqId: pack.message.seqId.toInt(),
        state: pack.message.state,
        positionMs: pack.message.positionMs.toInt(),
      );
    });
  }

  /// Switches to local clock immediately if audio setup fails before Rust emits.
  void fallbackToLocalClock() {
    if (_disposed || _completed) {
      return;
    }
    _waitingForAudioStart = false;
    _usingLocalClock = true;
    _playbackRate = 1.0;
    _clockSub?.cancel();
    _clockSub = null;
  }

  /// Processes a clock signal from the Rust SFX player.
  void handleAudioClockEvent({
    required int seqId,
    required SfxClockState state,
    required int positionMs,
  }) {
    if (_disposed || _completed || _activeSeqId == null || seqId != _activeSeqId) {
      return;
    }

    switch (state) {
      case SfxClockState.error:
        fallbackToLocalClock();
        return;

      case SfxClockState.started:
        _waitingForAudioStart = false;
        _usingLocalClock = false;
        _playbackRate = 1.0;
        _positionMs = positionMs.toDouble().clamp(
          0.0,
          totalDurationMs.toDouble(),
        );
        _checkMilestonesAndNotify();
        return;

      case SfxClockState.tick:
        final targetMs = positionMs.toDouble().clamp(
          0.0,
          totalDurationMs.toDouble(),
        );
        if (_waitingForAudioStart) {
          _waitingForAudioStart = false;
          _usingLocalClock = false;
          _playbackRate = 1.0;
          _positionMs = targetMs;
          _checkMilestonesAndNotify();
          return;
        }
        final err = targetMs - _positionMs;
        final absErr = err.abs();
        if (absErr < deadbandMs) {
          _playbackRate = 1.0;
        } else if (absErr <= snapThresholdMs) {
          final factor = (err / snapThresholdMs).clamp(-1.0, 1.0);
          _playbackRate = 1.0 + factor * maxSlewAdjustment;
        } else {
          _positionMs = targetMs;
          _playbackRate = 1.0;
          _checkMilestonesAndNotify();
        }
        return;

      case SfxClockState.completed:
        // Audio ended; let the local clock smoothly finish any remaining fade.
        _waitingForAudioStart = false;
        _usingLocalClock = true;
        _playbackRate = 1.0;
        _clockSub?.cancel();
        _clockSub = null;
        return;
    }
  }

  /// Advances the timeline from the vsync [Ticker]. Exposed for deterministic
  /// unit testing.
  @visibleForTesting
  void onTick(Duration elapsed) {
    if (_disposed || _completed) {
      return;
    }

    final double dtMs;
    if (_lastTickElapsed == null) {
      _lastTickElapsed = elapsed;
      dtMs = elapsed.inMicroseconds / 1000.0;
    } else {
      dtMs = (elapsed - _lastTickElapsed!).inMicroseconds / 1000.0;
      _lastTickElapsed = elapsed;
    }

    if (dtMs <= 0.0) {
      return;
    }

    if (_waitingForAudioStart) {
      final stepDuration = Duration(microseconds: (dtMs * 1000).round());
      _waitElapsed += stepDuration;
      if (_waitElapsed < startupTimeout) {
        return;
      }
      final overshootMs =
          (_waitElapsed - startupTimeout).inMicroseconds / 1000.0;
      fallbackToLocalClock();
      _positionMs = (_positionMs + overshootMs).clamp(
        0.0,
        totalDurationMs.toDouble(),
      );
      _checkMilestonesAndNotify();
      return;
    }

    _positionMs = (_positionMs + dtMs * _playbackRate).clamp(
      0.0,
      totalDurationMs.toDouble(),
    );
    _checkMilestonesAndNotify();
  }

  void _checkMilestonesAndNotify() {
    if (_disposed) {
      return;
    }
    if (!_mainMountNotified && _positionMs >= mainMountMs) {
      _mainMountNotified = true;
      onMainMount?.call();
    }
    if (!_mainRevealNotified && _positionMs >= mainRevealMs) {
      _mainRevealNotified = true;
      onMainReveal?.call();
    }
    if (!_completed && _positionMs >= totalDurationMs) {
      _completed = true;
      _ticker?.stop();
      _clockSub?.cancel();
      _clockSub = null;
      notifyListeners();
      onCompleted?.call();
      return;
    }
    notifyListeners();
  }

  @override
  void dispose() {
    if (_disposed) {
      return;
    }
    _disposed = true;
    _clockSub?.cancel();
    _clockSub = null;
    _ticker?.dispose();
    _ticker = null;
    super.dispose();
  }
}
