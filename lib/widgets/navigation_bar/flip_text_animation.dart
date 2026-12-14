import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';

import './utils/text_style_sheet.dart';

class FlipTextAnimation extends StatefulWidget {
  static const Duration defaultMaxFrameDelta = Duration(milliseconds: 33);

  final FlipTextPositions fromPositions;
  final FlipTextPositions toPositions;
  final FlipTextStyles fromStyles;
  final FlipTextStyles toStyles;
  final String text;
  final VoidCallback onAnimationComplete;
  final Duration? maxFrameDelta;

  const FlipTextAnimation({
    super.key,
    required this.fromPositions,
    required this.toPositions,
    required this.fromStyles,
    required this.toStyles,
    required this.text,
    required this.onAnimationComplete,
    this.maxFrameDelta,
  });

  @override
  FlipTextAnimationState createState() => FlipTextAnimationState();
}

class FlipTextAnimationState extends State<FlipTextAnimation>
    with SingleTickerProviderStateMixin {
  static const Duration _flightDuration = Duration(milliseconds: 300);
  // Microsoft Fluent Point-to-Point motion curve.
  static const Curve _flightCurve = Cubic(0.55, 0.55, 0.0, 1.0);

  final ValueNotifier<double> _progress = ValueNotifier<double>(0.0);
  late final Ticker _ticker;
  Duration _lastElapsed = Duration.zero;
  Duration _accumulated = Duration.zero;
  bool _started = false;
  bool _completed = false;

  Duration? get _effectiveMaxFrameDelta {
    if (widget.maxFrameDelta != null) return widget.maxFrameDelta;
    return WidgetsBinding.instance is WidgetsFlutterBinding
        ? FlipTextAnimation.defaultMaxFrameDelta
        : null;
  }

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_onTick);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;

    final disableAnimations =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    if (disableAnimations) {
      _progress.value = 1.0;
      _ticker.stop();
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        _notifyCompleted();
      });
    } else {
      _ticker.start();
    }
  }

  void _onTick(Duration elapsed) {
    if (_completed) {
      _ticker.stop();
      return;
    }

    var dt = elapsed - _lastElapsed;
    _lastElapsed = elapsed;
    if (dt <= Duration.zero) return;

    final effectiveMaxDelta = _effectiveMaxFrameDelta;
    if (effectiveMaxDelta != null && dt > effectiveMaxDelta) {
      dt = effectiveMaxDelta;
    }

    _accumulated += dt;
    final nextProgress =
        (_accumulated.inMicroseconds / _flightDuration.inMicroseconds).clamp(
          0.0,
          1.0,
        );
    _progress.value = nextProgress;

    if (nextProgress >= 1.0) {
      _ticker.stop();
      _notifyCompleted();
    }
  }

  void _notifyCompleted() {
    if (_completed) return;
    _completed = true;
    widget.onAnimationComplete();
  }

  @override
  void dispose() {
    _ticker.dispose();
    _progress.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final fromPosition = widget.fromPositions.position;
    final toPosition = widget.toPositions.position;
    final fromScale = widget.fromStyles.scale;
    final toScale = widget.toStyles.scale;
    final fromWeight =
        widget.fromStyles.fontWeight ?? FontWeight.normal.value.toDouble();
    final toWeight =
        widget.toStyles.fontWeight ?? FontWeight.normal.value.toDouble();
    final fromTextStyle = widget.fromStyles.textStyle;
    final toTextStyle = widget.toStyles.textStyle;
    final fromShadows = widget.fromStyles.shadows;
    final toShadows = widget.toStyles.shadows;

    return AnimatedBuilder(
      animation: _progress,
      builder: (context, child) {
        final t = _flightCurve.transform(_progress.value);
        final position = Offset.lerp(fromPosition, toPosition, t)!;
        final double scale = fromScale > 0 && toScale > 0
            ? fromScale * math.pow(toScale / fromScale, t).toDouble()
            : lerpDouble(fromScale, toScale, t)!;
        final fontWeight = lerpDouble(fromWeight, toWeight, t)!;
        final shadows = Shadow.lerpList(fromShadows, toShadows, t);
        final style = TextStyle.lerp(fromTextStyle, toTextStyle, t)?.copyWith(
          fontVariations: <FontVariation>[
            FontVariation('wght', fontWeight),
          ],
          shadows: shadows ?? const <Shadow>[],
        );

        return Positioned(
          left: position.dx,
          top: position.dy,
          child: Transform.scale(
            scale: scale,
            alignment: Alignment.topLeft,
            child: Text(
              widget.text,
              style: style,
            ),
          ),
        );
      },
    );
  }
}
