import 'dart:async';
import 'dart:developer';

import 'package:flutter/scheduler.dart';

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
  /// frame. It may be before the frame's time; on flutter-pi a frame's time
  /// is the refresh that shows it, a refresh after its callbacks run. It
  /// rises by [_settle] a frame, so that a frame that began oddly early does
  /// not stay the measure.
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
  /// frame that draws at [targetFps]; null when it should not sleep. The
  /// pace keeps when it wakes ([untilTickersWake]).
  ///
  /// It wakes [_early] before 0.85 of a period after the last frame drew, on
  /// the time the frames' callbacks begin ([_begins]). The refreshes in
  /// between have begun by then (at 20 fps on a 60 Hz screen the second one
  /// began 6 ms earlier), so it asks for none of them, and the one that
  /// draws begins 10 ms later.
  Duration? sleep(int targetFps) {
    final last = _lastDrawn;
    final begins = _begins;
    if (last == null || begins == null) return null;
    final now = _clock();
    final wakes = last + _period(targetFps) + begins - _early;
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

  /// A margin for the timer, which fires late while the UI thread is busy.
  static const Duration _early = Duration(milliseconds: 3);

  static Duration _period(int targetFps) =>
      Duration(microseconds: (850000 / targetFps).round());
}

/// Puts a ticker to sleep between the frames a tier draws. A ticker asks for
/// every frame, and every frame goes through the raster thread and the GPU,
/// those that draw nothing new too: on T0 two of every three, between the
/// scene's frames, on a Radxa ZERO 3 enough to hold the scene at 17 to 19
/// fps of its 20.
class TierTickerSleep {
  Timer? _timer;

  /// Called after each tick of [ticker] on [pace]: stops it and starts it
  /// again in time for the next frame that draws at [targetFps]
  /// ([TierFramePace.sleep]).
  void untilDue(Ticker ticker, TierFramePace pace, int targetFps) {
    final wait = pace.sleep(targetFps);
    if (wait == null) return;
    ticker.stop();
    _timer?.cancel();
    _timer = Timer(wait, () {
      if (!ticker.isActive) ticker.start();
    });
  }

  /// Forgets a pending wake-up.
  void cancel() {
    _timer?.cancel();
    _timer = null;
  }
}
