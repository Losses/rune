import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show PlatformDispatcher;

import 'package:flutter/scheduler.dart';

class LerpController {
  /// Caps a single tick step so a frame hitch does not cause a jarring leap.
  static const double _maxDeltaSeconds = 1.0 / 30.0;

  late double _value;
  double Function() getter;
  void Function(double) setter;
  Ticker? _ticker;
  Completer<void>? _completer;
  Duration? _lastElapsed;
  final Duration timeConstant;

  LerpController({
    required double initialValue,
    required this.getter,
    required this.setter,
    this.timeConstant = const Duration(milliseconds: 60),
    required TickerProvider vsync,
  }) {
    _ticker = vsync.createTicker(_onTick);
    _value = initialValue;
  }

  void dispose() {
    stop();
    _ticker?.dispose();
  }

  /// Let a new interaction take over without applying the remaining distance.
  void stop() {
    _ticker?.stop();
    _lastElapsed = null;
    _completer?.complete();
    _completer = null;
  }

  Future<void> lerp(double value) {
    if (_completer != null && !_completer!.isCompleted) {
      _completer!.complete();
    }

    _value = value;
    _completer = Completer<void>();

    if (!isAnimating) {
      _ticker?.start();
    }

    return _completer!.future;
  }

  double _initialFrameDeltaSeconds() {
    final refreshRate =
        PlatformDispatcher.instance.views.firstOrNull?.display.refreshRate;
    if (refreshRate != null && refreshRate.isFinite && refreshRate > 0) {
      return 1.0 / refreshRate.clamp(30.0, 240.0);
    }
    return 1.0 / 60.0;
  }

  void _onTick(Duration elapsed) {
    final double dt;
    if (_lastElapsed == null) {
      dt = _initialFrameDeltaSeconds();
    } else {
      final rawDt =
          (elapsed - _lastElapsed!).inMicroseconds /
          Duration.microsecondsPerSecond;
      if (rawDt <= 0) {
        _lastElapsed = elapsed;
        return;
      }
      dt = rawDt.clamp(0.0, _maxDeltaSeconds);
    }
    _lastElapsed = elapsed;

    final currentValue = getter();
    final delta = (currentValue - _value).abs();
    if (delta < 0.01) {
      stop();
      if (delta > 0) setter(_value);
      return;
    }

    final tau = timeConstant.inMicroseconds / Duration.microsecondsPerSecond;
    final effectiveTau = delta < 0.1 ? tau * 0.5 : tau;
    final alpha = effectiveTau <= 0 ? 1.0 : 1.0 - math.exp(-dt / effectiveTau);
    setter(currentValue + (_value - currentValue) * alpha);
  }

  void syncValue(double value) {
    _value = value;
  }

  bool get isAnimating => _ticker?.isActive ?? false;

  double get value => _value;
}
