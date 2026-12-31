import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/scheduler.dart';

class LerpController {
  late double _value;
  double Function() getter;
  void Function(double) setter;
  Ticker? _ticker;
  Completer<void>? _completer;
  Duration? _lastElapsed;
  double t;

  LerpController({
    required double initialValue,
    required this.getter,
    required this.setter,
    this.t = 0.1,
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

  void _onTick(Duration elapsed) {
    final double rawDt;
    if (_lastElapsed == null) {
      rawDt = 1.0 / 60.0;
    } else {
      rawDt = (elapsed - _lastElapsed!).inMicroseconds / 1e6;
      if (rawDt <= 0) return;
    }
    _lastElapsed = elapsed;
    final dt = rawDt.clamp(0.0, 0.1);

    final currentValue = getter();
    final delta = (currentValue - _value).abs();
    if (delta < 0.01) {
      stop();
      if (delta > 0) setter(_value);
    } else {
      final baseT = (delta < 0.1 ? t * 2 : t).clamp(0.0, 1.0);
      final alpha = 1.0 - math.pow(1.0 - baseT, dt * 60.0).toDouble();
      final actualValue = lerpDouble(currentValue, _value, alpha)!;
      setter(actualValue);
    }
  }

  double? lerpDouble(double a, double b, double t) {
    return a + (b - a) * t;
  }

  void syncValue(double value) {
    _value = value;
  }

  bool get isAnimating => _ticker?.isActive ?? false;

  double get value => _value;
}
