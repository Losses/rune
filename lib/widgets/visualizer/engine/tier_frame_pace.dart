import 'dart:async';
import 'dart:developer';

import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

/// The frames a tier's animations draw on: the visualizer's scene and, on T0
/// and T1, the player bar's spectrum. They ask the same [TierFramePace]
/// ([shared]) with the frame's vsync time, which every ticker of a frame
/// shares, so they draw on the same frames instead of each counting from when
/// it started.
///
/// A frame draws once 0.85 of a period of the rate has passed since the last
/// frame that drew; the margin lets a refresh that lands slightly early still
/// draw. Frames change only at a refresh, so on a 60 Hz screen 20 fps draws
/// every third refresh, 30 every second and 60 every one.
class TierFramePace {
  /// [clock] reads a monotonic clock that runs at the rate of the frame
  /// times: [Timeline.now] in an app, the test binding's clock in a test.
  TierFramePace({Duration Function()? clock}) : _clock = clock ?? _timelineNow;

  /// The pace the visualizer and the spectrum share.
  static final TierFramePace shared = TierFramePace();

  static Duration _timelineNow() => Duration(microseconds: Timeline.now);

  final Duration Function() _clock;
  Duration? _frame;
  bool _due = false;
  Duration? _lastDrawn;

  /// When, on [_clock], the callbacks of a frame begin when nothing holds
  /// them up, less the frame's time: the least seen at the first [due] of a
  /// frame. It may be before the frame's time; on the Radxa ZERO 3 the
  /// callbacks begin about a refresh before it. It rises by [_settle] a
  /// frame, so that a frame that began oddly early does not stay the
  /// measure.
  Duration? _begins;

  static const Duration _settle = Duration(microseconds: 100);

  /// Whether the frame at [frameTime] draws at [targetFps]. The first caller
  /// in a frame decides and every later caller in it gets the same answer.
  bool due(Duration frameTime, int targetFps) {
    if (frameTime == _frame) return _due;
    _frame = frameTime;
    final last = _lastDrawn;
    // A clock that went back (a test, a restarted binding) starts over.
    final restart = last != null && frameTime < last;
    final begins = _clock() - frameTime;
    final settled = _begins;
    _begins = restart || settled == null || begins < settled + _settle
        ? begins
        : settled + _settle;
    _due = last == null || restart || frameTime - last >= _period(targetFps);
    if (_due) _lastDrawn = frameTime;
    return _due;
  }

  /// How long from now a ticker can sleep and still ask in time for the next
  /// frame that draws at [targetFps] on a screen of [refreshRate]; null when
  /// it should not sleep. The pace keeps when it wakes ([untilTickersWake]).
  ///
  /// It wakes [_afterRefresh] after the refresh before the one that draws
  /// began, on the time the frames' callbacks begin ([_begins]): it asks for
  /// none of the refreshes in between, and its timer may fire up to a
  /// refresh late and still ask in time for the one that draws. Dart's
  /// timers on Windows fire up to 16 ms late (median 7 ms).
  Duration? sleep(int targetFps, double refreshRate) {
    final last = _lastDrawn;
    final begins = _begins;
    if (last == null || begins == null || refreshRate <= 0) return null;
    final refresh = Duration(microseconds: (1e6 / refreshRate).round());
    // How many refreshes after the last frame that drew the next one draws.
    final draws = (_period(targetFps).inMicroseconds / refresh.inMicroseconds)
        .ceil();
    if (draws <= 1) return null;
    final now = _clock();
    final wakes = last + refresh * (draws - 1) + begins + _afterRefresh;
    if (wakes <= now) return null;
    _wakes = wakes;
    return wakes - now;
  }

  /// When, on [_clock], the tickers sleeping on this pace wake.
  Duration? _wakes;

  /// How long from now until the tickers sleeping on this pace wake and ask
  /// for the next frame that draws; null when none sleeps. An update in no
  /// hurry asks for its frame then, to be drawn with the tier's frame
  /// instead of on a refresh in between.
  Duration? untilTickersWake() {
    final wakes = _wakes;
    if (wakes == null) return null;
    final wait = wakes - _clock();
    return wait > Duration.zero ? wait : null;
  }

  /// How long after a refresh began a ticker wakes, for a clock read that
  /// lands a little early.
  static const Duration _afterRefresh = Duration(microseconds: 500);

  static Duration _period(int targetFps) =>
      Duration(microseconds: (850000 / targetFps).round());
}

/// Puts a ticker to sleep between the frames a tier draws. A ticker asks for
/// every frame, and every frame goes through the raster thread and the GPU,
/// those that draw nothing new too: on a 60 Hz screen, half of all refreshes
/// at 30 fps (T0/T1) or two of every three at 20 fps, which on a Radxa ZERO 3
/// was enough to hold a 20 fps scene down to 17 to 19 fps.
class TierTickerSleep {
  /// [timer] makes the timer that wakes the ticker; a test makes late ones.
  TierTickerSleep({Timer Function(Duration wait, void Function() wake)? timer})
    : _makeTimer = timer ?? Timer.new;

  final Timer Function(Duration wait, void Function() wake) _makeTimer;
  Timer? _timer;

  /// Called after each tick of [ticker] on [pace]: stops it and starts it
  /// again in time for the next frame that draws at [targetFps] on a screen
  /// of [refreshRate] ([TierFramePace.sleep]).
  void untilDue(
    Ticker ticker,
    TierFramePace pace,
    int targetFps,
    double refreshRate,
  ) {
    final wait = pace.sleep(targetFps, refreshRate);
    if (wait == null) return;
    ticker.stop();
    _timer?.cancel();
    _timer = _makeTimer(wait, () {
      if (!ticker.isActive) ticker.start();
    });
  }

  /// Forgets a pending wake-up.
  void cancel() {
    _timer?.cancel();
    _timer = null;
  }
}

/// The refresh rate of the screen [context] is on, 60 where the platform does
/// not say.
double screenRefreshRate(BuildContext context) {
  final rate = View.maybeOf(context)?.display.refreshRate ?? 0;
  return rate > 0 ? rate : 60;
}
