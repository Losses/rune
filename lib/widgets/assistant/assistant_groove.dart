import 'dart:async';

import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import '../playback_controller/fft_visualize.dart';
import '../visualizer/visualizer_surface.dart';

/// The energy above which the assistant bounces, nods or steps, over the span the
/// Bellamy scene spreads its usual energy across (`scene.toml`'s Dance group).
const double kGrooveBusyAt = 0.65;
const double kGrooveGrooveAt = 0.3;
const double kGrooveKickAt = 0.5;
const double _energyLow = 0.2;
const double _energyHigh = 0.85;

/// Picks the assistant's next dance move from the music, the way the Bellamy scene
/// picks its poses: above [kGrooveBusyAt] it bounces with a rare flourish, above
/// [kGrooveGrooveAt] it nods and sways in cycles, and in a quiet passage it
/// steps from side to side on a strong kick. A move starts only on a hit.
///
/// The scene reads its own clock's bits for the rare moves and the cycles; the
/// picker counts hits instead, so the same music picks the same moves.
class GroovePicker {
  int _hits = 0;
  bool _steppedRight = false;

  /// The animation to queue on this frame, or null when the music asks for
  /// nothing (no hit, or a quiet passage without a kick: the runtime's own idle
  /// life and its long quiet's sleep carry those).
  String? pick({
    required double energy,
    required double bass,
    required bool hit,
  }) {
    if (!hit) return null;
    final norm = ((energy - _energyLow) / (_energyHigh - _energyLow)).clamp(
      0.0,
      1.0,
    );
    final n = _hits++;
    if (norm > kGrooveBusyAt) {
      if (n > 0 && n % 64 == 63) return 'HeadCircle';
      return switch (n % 16) {
        1 => 'Wink',
        2 => 'EarTwist',
        3 => 'BigHop',
        _ => 'Bounce',
      };
    }
    if (norm > kGrooveGrooveAt) {
      return switch ((n ~/ 8) % 3) {
        0 => 'Nod',
        1 => const ['SwayLeft', 'Nod', 'SwayRight', 'Nod'][n % 4],
        _ => const ['SwayLeft', 'SwayRight', 'SwayRight'][(n % 8) % 3],
      };
    }
    if (bass > kGrooveKickAt) {
      _steppedRight = !_steppedRight;
      return _steppedRight ? 'SideStepRight' : 'SideStepLeft';
    }
    return null;
  }
}

/// Drives the assistant's dance from the visualizer's music signals.
///
/// The character runtime runs its pose machine without music; the groove lives
/// here, queueing one catalog move per hit on the character's serial request
/// queue and waiting for each to complete before the next. The visualizer
/// engine has one PCM tap and one owner: while a [VisualizerSurface] is mounted
/// it starts and stops the engine, and the groove starts it at the character
/// clock's own 20 ticks a second only when no surface is around, stopping it
/// again on dispose only if it still owns it.
class AssistantGroove with WidgetsBindingObserver {
  final Character _character;
  final Future<VisualizerStatusResponse> Function() _readStatus;
  final void Function(int fps) _startEngine;
  final void Function() _stopEngine;
  final int Function() _activeSurfaces;
  final void Function(bool visible) _onVisibilityChanged;
  final Duration _pollEvery;
  final Duration _maxPollEvery;

  final GroovePicker _picker = GroovePicker();
  StreamSubscription<dynamic>? _frames;
  StreamSubscription<CharacterEvent>? _events;
  StreamSubscription<CharacterFrameSignal>? _characterFrames;
  Timer? _statusTimer;
  int? _pending;
  int _pendingAge = 0;
  bool _queuing = false;
  bool _startedEngine = false;
  bool _visible = false;
  bool _appPaused = false;
  bool _observerRegistered = false;
  bool _disposed = false;
  bool? _lastEngineRunning;
  int _unchangedPolls = 0;
  late Duration _currentPollInterval;

  /// Start watching the music for [character]. The injected readers and
  /// streams stand in for rinf's in tests. A character that picks its own moves
  /// gives [onMusic]: it gets the [music] of every frame and no move is queued.
  AssistantGroove({
    required Character character,
    Stream<VisualizerFrameSignal>? frames,
    Stream<VisualizerMusicSignal>? music,
    Stream<CharacterEvent>? events,
    Stream<CharacterFrameSignal>? characterFrames,
    Future<VisualizerStatusResponse> Function()? readStatus,
    void Function(int fps)? startEngine,
    void Function()? stopEngine,
    int Function()? activeSurfaces,
    void Function(bool visible)? onVisibilityChanged,
    void Function(List<double> signal)? onMusic,
    Duration pollEvery = const Duration(milliseconds: 500),
    Duration maxPollEvery = const Duration(seconds: 2),
  }) : _character = character,
       _readStatus = readStatus ?? _fetchStatus,
       _startEngine =
           startEngine ??
           ((fps) => StartVisualizerRequest(fps: fps).sendSignalToRust()),
       _stopEngine =
           stopEngine ?? (() => StopVisualizerRequest().sendSignalToRust()),
       _activeSurfaces = activeSurfaces ?? (() => VisualizerSurface.active),
       _onVisibilityChanged =
           onVisibilityChanged ??
           ((visible) =>
               _defaultVisibilityChanged(visible, hears: onMusic != null)),
       _pollEvery = pollEvery,
       _maxPollEvery = maxPollEvery >= pollEvery ? maxPollEvery : pollEvery {
    _currentPollInterval = _pollEvery;
    try {
      WidgetsBinding.instance.addObserver(this);
      _observerRegistered = true;
    } on Object {
      // Pure unit tests may run without a Flutter binding initialized.
    }
    _setVisible(true);
    if (onMusic != null) {
      _frames = (music ?? VisualizerMusicSignal.rustSignalStream.map(
        (signal) => signal.message,
      )).listen((signal) => onMusic(signal.music));
    } else {
      _frames = (frames ?? VisualizerFrameSignal.rustSignalStream.map(
        (signal) => signal.message,
      )).listen(_onFrame);
    }
    _events = (events ?? character.events).listen(_onEvent);
    _characterFrames = (characterFrames ?? character.frames).listen(
      _onCharacterFrame,
    );
  }

  /// Stop watching and give the engine back. Safe to call more than once.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    if (_observerRegistered) {
      _observerRegistered = false;
      WidgetsBinding.instance.removeObserver(this);
    }
    _frames?.cancel();
    _events?.cancel();
    _characterFrames?.cancel();
    _statusTimer?.cancel();
    _statusTimer = null;
    _setVisible(false);
    if (_startedEngine && _activeSurfaces() == 0) {
      _stopEngine();
    }
    _startedEngine = false;
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (_disposed) return;
    switch (state) {
      case AppLifecycleState.resumed:
        if (!_appPaused) return;
        _appPaused = false;
        _resetPollBackoff();
        _syncStatusTimer();
      case AppLifecycleState.paused:
      case AppLifecycleState.hidden:
      case AppLifecycleState.detached:
        _appPaused = true;
        _syncStatusTimer();
      case AppLifecycleState.inactive:
        break;
    }
  }

  void _resetPollBackoff() {
    _unchangedPolls = 0;
    _currentPollInterval = _pollEvery;
  }

  void _scheduleNextPoll() {
    _statusTimer?.cancel();
    _statusTimer = null;
    if (_disposed || !_visible || _appPaused) return;
    _statusTimer = Timer(_currentPollInterval, () {
      _statusTimer = null;
      unawaited(_pollStatus());
    });
  }

  void _syncStatusTimer() {
    if (_disposed || !_visible || _appPaused) {
      _statusTimer?.cancel();
      _statusTimer = null;
      return;
    }
    _statusTimer ??= Timer(_currentPollInterval, () {
      _statusTimer = null;
      unawaited(_pollStatus());
    });
  }

  void _setVisible(bool visible) {
    if (_visible == visible) return;
    _visible = visible;
    if (visible) {
      _resetPollBackoff();
    }
    _syncStatusTimer();
    _onVisibilityChanged(visible);
  }

  void _onCharacterFrame(CharacterFrameSignal frame) {
    if (_disposed) return;
    _setVisible(frame.visible);
  }

  static void _defaultVisibilityChanged(bool visible, {required bool hears}) {
    FFTVisualizerRegistry().setAssistantVisibility(visible);
    VisualizerVisibilityCoordinator().setAssistantVisibility(
      visible,
      hears: hears,
    );
  }

  void _onFrame(VisualizerFrameSignal frame) {
    if (_disposed || frame.isCoverWall) return;
    if (_pending != null) {
      _pendingAge += 1;
      // A move that never reports back (a hidden character, a stopped clock)
      // must not wedge the dance; four seconds of frames let it go.
      if (_pendingAge > 240) _pending = null;
      return;
    }
    final hit = frame.beat > 0.5 || frame.onset > 0.5;
    final move = _picker.pick(energy: frame.energy, bass: frame.bass, hit: hit);
    if (move == null || _queuing) return;
    _queuing = true;
    unawaited(_queue(move));
  }

  Future<void> _queue(String move) async {
    try {
      final request = await _character.play(move);
      if (_disposed) return;
      _pending = request.id;
      _pendingAge = 0;
    } on Object catch (error) {
      warn$('Could not queue the assistant dance move $move: $error');
    } finally {
      _queuing = false;
    }
  }

  void _onEvent(CharacterEvent event) {
    if (_disposed) return;
    if (event is CharacterEventShow) {
      _setVisible(true);
    } else if (event is CharacterEventHide) {
      _setVisible(false);
    } else if (event is CharacterEventRequestComplete &&
        event.id.toInt() == _pending) {
      _pending = null;
    }
  }

  Future<void> _pollStatus() async {
    if (_disposed || !_visible || _appPaused) return;
    try {
      if (_activeSurfaces() > 0) {
        // A surface owns the engine now; its own start takes over and its dispose
        // stops it, and the next poll starts it again if the music still needs it.
        if (_startedEngine) {
          _startedEngine = false;
          _resetPollBackoff();
        } else {
          _unchangedPolls += 1;
          if (_unchangedPolls >= 2) {
            _currentPollInterval = _maxPollEvery;
          }
        }
        return;
      }
      final status = await _readStatus();
      if (_disposed || _appPaused || _activeSurfaces() > 0) return;
      final running = status.runtime is VisualizerRuntimeStatusRunning;
      if (_lastEngineRunning != null && _lastEngineRunning == running) {
        _unchangedPolls += 1;
        if (_unchangedPolls >= 2) {
          _currentPollInterval = _maxPollEvery;
        }
      } else {
        _resetPollBackoff();
      }
      // A surface that came and went between two polls has stopped the engine.
      if (_lastEngineRunning == true && !running) _startedEngine = false;
      _lastEngineRunning = running;
      if (!running && !_startedEngine) {
        _startEngine(20);
        _startedEngine = true;
        _resetPollBackoff();
      }
    } on TimeoutException {
      // The next poll asks again.
    } on RequestFailure catch (failure) {
      warn$('Could not read visualizer status for the assistant: ${failure.detail}');
    } finally {
      _scheduleNextPoll();
    }
  }

  static Future<VisualizerStatusResponse> _fetchStatus() async {
    final signal = await awaitResponse(
      'VisualizerStatusRequest',
      VisualizerStatusResponse.rustSignalStream,
      timeout: const Duration(seconds: 1),
      responseCallId: (response) => response.message.callId?.toInt(),
      send: (callId) =>
          VisualizerStatusRequest(callId: callId).sendSignalToRust(),
    );
    return signal.message;
  }
}