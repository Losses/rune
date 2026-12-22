import 'dart:async';
import 'dart:math';
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';

import 'gradient_noise.dart';
import 'shader_sampler.dart';

// The final hue shift of the gradient, in degrees.
const double _hue = 180.0;

// The shader's 2 pi, for the sway of the hue.
const double _shaderTau = 6.28318530718;

// YIQ color-space conversion constants matching the original hueShift GLSL.
const List<double> _rgbToYPrime = [0.299, 0.587, 0.114];
const List<double> _rgbToI = [0.596, -0.275, -0.321];
const List<double> _rgbToQ = [0.212, -0.523, 0.311];

const List<List<double>> _yiqToRgb = [
  [1.0, 0.956, 0.621],
  [1.0, -0.272, -0.647],
  [1.0, -1.107, 1.704],
];

/// Writes the column-major 3x3 hue-shift matrix
/// `M_YIQToRGB * R(cos, sin) * M_RGBToYIQ` into [shader] starting at
/// [baseIndex].
void _writeHueShiftMatrix(
  ui.FragmentShader shader,
  int baseIndex,
  double c,
  double s,
) {
  final a10 = c * _rgbToI[0] - s * _rgbToQ[0];
  final a11 = c * _rgbToI[1] - s * _rgbToQ[1];
  final a12 = c * _rgbToI[2] - s * _rgbToQ[2];
  final a20 = s * _rgbToI[0] + c * _rgbToQ[0];
  final a21 = s * _rgbToI[1] + c * _rgbToQ[1];
  final a22 = s * _rgbToI[2] + c * _rgbToQ[2];

  // Column 0 (input R), Column 1 (input G), Column 2 (input B)
  for (var col = 0; col < 3; col++) {
    final y0 = _rgbToYPrime[col];
    final i0 = col == 0 ? a10 : (col == 1 ? a11 : a12);
    final q0 = col == 0 ? a20 : (col == 1 ? a21 : a22);
    final offset = baseIndex + col * 3;
    for (var row = 0; row < 3; row++) {
      final m = _yiqToRgb[row];
      shader.setFloat(offset + row, m[0] * y0 + m[1] * i0 + m[2] * q0);
    }
  }
}

/// Computes the column-major 3x3 hue-shift matrix for a fixed angle in radians.
List<double> _buildHueShiftMatrix(double radians) {
  final c = cos(radians);
  final s = sin(radians);
  final out = List<double>.filled(9, 0.0);
  final a1 = [
    c * _rgbToI[0] - s * _rgbToQ[0],
    c * _rgbToI[1] - s * _rgbToQ[1],
    c * _rgbToI[2] - s * _rgbToQ[2],
  ];
  final a2 = [
    s * _rgbToI[0] + c * _rgbToQ[0],
    s * _rgbToI[1] + c * _rgbToQ[1],
    s * _rgbToI[2] + c * _rgbToQ[2],
  ];
  for (var col = 0; col < 3; col++) {
    final y0 = _rgbToYPrime[col];
    final i0 = a1[col];
    final q0 = a2[col];
    for (var row = 0; row < 3; row++) {
      final m = _yiqToRgb[row];
      out[col * 3 + row] = m[0] * y0 + m[1] * i0 + m[2] * q0;
    }
  }
  return out;
}

final List<double> _hueTurnMatrix = _buildHueShiftMatrix(_hue * pi / 180);

/// Sets the uniforms of lib/shaders/gradient.frag for one drawing
/// [size] large, at [time], with the pointer at [mouse] in the drawing's
/// coordinates. [lattice] keeps the noise gradients between drawings.
void setGradientUniforms(
  ui.FragmentShader shader, {
  required Size size,
  required double time,
  required Offset mouse,
  required GradientParams gradientParams,
  required EffectParams effectParams,
  required Color color,
  required Color color2,
  required bool isDark,
  required NoiseLattice lattice,
}) {
  final invWidth = 1.0 / size.width;
  final invHeight = 1.0 / size.height;
  final mouseScaledX = ((mouse.dx * invWidth) - 0.5) * effectParams.scale;
  final mouseScaledY = ((mouse.dy * invHeight) - 0.5) * effectParams.scale;

  shader
    // u_inv_resolution
    ..setFloat(0, invWidth)
    ..setFloat(1, invHeight)
    // u_time
    ..setFloat(2, time)
    // u_mouse_scaled
    ..setFloat(3, mouseScaledX)
    ..setFloat(4, mouseScaledY)
    // u_params
    ..setFloat(5, gradientParams.multX)
    ..setFloat(6, gradientParams.multY)
    ..setFloat(7, _hue)
    ..setFloat(
      8,
      isDark ? gradientParams.brightness : gradientParams.brightness * 2,
    )
    // u_params2
    ..setFloat(
      9,
      isDark ? effectParams.mouseInfluence : effectParams.mouseInfluence * -1,
    )
    ..setFloat(10, effectParams.scale)
    ..setFloat(11, effectParams.noise)
    ..setFloat(12, effectParams.bw)
    // u_color
    ..setFloat(13, color.r)
    ..setFloat(14, color.g)
    ..setFloat(15, color.b)
    // u_color2
    ..setFloat(16, color2.r)
    ..setFloat(17, color2.g)
    ..setFloat(18, color2.b)
    // u_is_dark
    ..setFloat(19, isDark ? 1 : 0);

  // What the shader no longer computes for each pixel: the 3x3 YIQ hue-shift
  // matrices and the gradients of the noise.
  final shaderTime = asFloat32(time);
  final sway = sin(shaderTime) * _shaderTau / 30;
  // u_hue_sway (mat3, floats 20..28)
  _writeHueShiftMatrix(shader, 20, cos(sway), sin(sway));
  // u_hue_turn (mat3, floats 29..37)
  for (var i = 0; i < 9; i++) {
    shader.setFloat(29 + i, _hueTurnMatrix[i]);
  }
  // u_lattice0_mm to u_lattice1_pp (floats 38..91)
  final gradients = lattice.at(shaderTime);
  for (var i = 0; i < gradients.length; i++) {
    shader.setFloat(38 + i, gradients[i]);
  }
}

/// Draws the cover wall: the covers in grey, tinted by a field of slowly
/// moving colour.
///
/// The colour field and cover compositing run in a single direct-to-canvas pass
/// in lib/shaders/gradient.frag without an intermediate offscreen image.
class CoverWallGradient {
  CoverWallGradient(this._composite);

  static Future<CoverWallGradient> load() async {
    final composite = await ui.FragmentProgram.fromAsset(
      'lib/shaders/gradient.frag',
    );
    return CoverWallGradient(composite.fragmentShader());
  }

  final ui.FragmentShader _composite;
  late final Paint _compositePaint = Paint()..shader = _composite;

  double? _lastInvWidth;
  double? _lastInvHeight;
  double? _lastTime;
  double? _lastMouseScaledX;
  double? _lastMouseScaledY;
  double? _lastMultX;
  double? _lastMultY;
  double? _lastBrightness;
  double? _lastMouseInfluence;
  double? _lastScale;
  double? _lastNoise;
  double? _lastBw;
  Color? _lastColor;
  Color? _lastColor2;
  bool? _lastIsDark;
  bool _hueTurnUploaded = false;
  int? _lastLatticeZCell;
  ui.Image? _lastCovers;

  void _updateUniforms({
    required Size size,
    required double time,
    required Offset mouse,
    required GradientParams gradientParams,
    required EffectParams effectParams,
    required Color color,
    required Color color2,
    required bool isDark,
    required NoiseLattice lattice,
  }) {
    final invWidth = 1.0 / size.width;
    final invHeight = 1.0 / size.height;
    if (invWidth != _lastInvWidth || invHeight != _lastInvHeight) {
      _composite
        ..setFloat(0, invWidth)
        ..setFloat(1, invHeight);
      _lastInvWidth = invWidth;
      _lastInvHeight = invHeight;
    }

    final mouseScaledX = ((mouse.dx * invWidth) - 0.5) * effectParams.scale;
    final mouseScaledY = ((mouse.dy * invHeight) - 0.5) * effectParams.scale;
    if (mouseScaledX != _lastMouseScaledX ||
        mouseScaledY != _lastMouseScaledY) {
      _composite
        ..setFloat(3, mouseScaledX)
        ..setFloat(4, mouseScaledY);
      _lastMouseScaledX = mouseScaledX;
      _lastMouseScaledY = mouseScaledY;
    }

    final brightness =
        isDark ? gradientParams.brightness : gradientParams.brightness * 2;
    if (gradientParams.multX != _lastMultX ||
        gradientParams.multY != _lastMultY ||
        brightness != _lastBrightness) {
      _composite
        ..setFloat(5, gradientParams.multX)
        ..setFloat(6, gradientParams.multY)
        ..setFloat(7, _hue)
        ..setFloat(8, brightness);
      _lastMultX = gradientParams.multX;
      _lastMultY = gradientParams.multY;
      _lastBrightness = brightness;
    }

    final mouseInfluence =
        isDark ? effectParams.mouseInfluence : effectParams.mouseInfluence * -1;
    if (mouseInfluence != _lastMouseInfluence ||
        effectParams.scale != _lastScale ||
        effectParams.noise != _lastNoise ||
        effectParams.bw != _lastBw) {
      _composite
        ..setFloat(9, mouseInfluence)
        ..setFloat(10, effectParams.scale)
        ..setFloat(11, effectParams.noise)
        ..setFloat(12, effectParams.bw);
      _lastMouseInfluence = mouseInfluence;
      _lastScale = effectParams.scale;
      _lastNoise = effectParams.noise;
      _lastBw = effectParams.bw;
    }

    if (_lastColor != color) {
      _composite
        ..setFloat(13, color.r)
        ..setFloat(14, color.g)
        ..setFloat(15, color.b);
      _lastColor = color;
    }

    if (_lastColor2 != color2) {
      _composite
        ..setFloat(16, color2.r)
        ..setFloat(17, color2.g)
        ..setFloat(18, color2.b);
      _lastColor2 = color2;
    }

    if (_lastIsDark != isDark) {
      _composite.setFloat(19, isDark ? 1 : 0);
      _lastIsDark = isDark;
    }

    if (!_hueTurnUploaded) {
      for (var i = 0; i < 9; i++) {
        _composite.setFloat(29 + i, _hueTurnMatrix[i]);
      }
      _hueTurnUploaded = true;
    }

    if (_lastTime != time) {
      _composite.setFloat(2, time);
      final shaderTime = asFloat32(time);
      final sway = sin(shaderTime) * _shaderTau / 30;
      _writeHueShiftMatrix(_composite, 20, cos(sway), sin(sway));
      final zCell = shaderTime.floor();
      if (_lastLatticeZCell != zCell) {
        final gradients = lattice.at(shaderTime);
        for (var i = 0; i < gradients.length; i++) {
          _composite.setFloat(38 + i, gradients[i]);
        }
        _lastLatticeZCell = zCell;
      }
      _lastTime = time;
    }
  }

  /// Draws [covers] over [size] at [time], with the pointer at [mouse].
  void paint(
    Canvas canvas,
    Size size,
    ui.Image covers, {
    required double time,
    required Offset mouse,
    required GradientParams gradientParams,
    required EffectParams effectParams,
    required Color color,
    required Color color2,
    required bool isDark,
    required NoiseLattice lattice,
  }) {
    _updateUniforms(
      size: size,
      time: time,
      mouse: mouse,
      gradientParams: gradientParams,
      effectParams: effectParams,
      color: color,
      color2: color2,
      isDark: isDark,
      lattice: lattice,
    );

    if (!identical(_lastCovers, covers)) {
      _composite.setImageSampler(0, covers);
      _lastCovers = covers;
    }
    canvas.drawRect(Offset.zero & size, _compositePaint);
  }

  void dispose() {
    _lastCovers = null;
    _composite.dispose();
  }
}

class GradientParams {
  final double multX;
  final double multY;
  final double brightness;

  const GradientParams({
    this.multX = 2.0,
    this.multY = 2.0,
    this.brightness = 0.8,
  });
}

class EffectParams {
  final double mouseInfluence;
  final double scale;
  final double noise;
  final double bw;

  const EffectParams({
    this.mouseInfluence = -1.0,
    this.scale = 1.0,
    this.noise = 1.5,
    this.bw = 0.0,
  });
}

class GradientContainer extends StatefulWidget {
  final Widget child;
  final GradientParams gradientParams;
  final EffectParams effectParams;
  final Color color;
  final Color color2;

  const GradientContainer({
    required this.child,
    required this.gradientParams,
    required this.effectParams,
    required this.color,
    required this.color2,
    super.key,
  });

  @override
  GradientContainerState createState() => GradientContainerState();
}

class GradientContainerState extends State<GradientContainer>
    with SingleTickerProviderStateMixin, WidgetsBindingObserver {
  late final Future<CoverWallGradient> _gradient;

  // The gradient moves every frame, and the pointer moves it too. Both reach
  // the shader through these notifiers, which draw the shader layer again
  // without a rebuild (see ShaderSampler). The ticker follows the frame clock
  // and stops while the page is hidden, for example under another page or when
  // the app is backgrounded.
  late final Ticker _ticker = createTicker(_onTick);
  final ValueNotifier<double> _time = ValueNotifier(0.0);
  final ValueNotifier<Offset?> _globalMousePosition = ValueNotifier(null);
  late final Listenable _shaderInputs = Listenable.merge([
    _time,
    _globalMousePosition,
  ]);

  final _lattice = NoiseLattice();

  final GlobalKey _containerKey = GlobalKey();

  static const Duration _minFrameInterval = Duration(milliseconds: 33);
  Duration? _lastFrameTimeStamp;
  Timer? _sleepTimer;
  double _currentTime = 0.0;
  bool _appPaused = false;
  bool _tickerEnabled = true;
  bool _gradientLoaded = false;

  /// Exposed for tests verifying that `_time` keeps advancing at the same rate.
  @visibleForTesting
  double get currentTime => _currentTime;

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  bool get _shouldAnimate => _gradientLoaded && !_appPaused && _tickerEnabled;

  void _cancelSleep() {
    _sleepTimer?.cancel();
    _sleepTimer = null;
  }

  void _sleepUntilNextFrame(Duration wait) {
    _ticker.stop();
    _cancelSleep();
    _sleepTimer = Timer(wait, () {
      _sleepTimer = null;
      if (mounted && _shouldAnimate && !_ticker.isActive) {
        _ticker.start();
      }
    });
  }

  void _syncTicker() {
    if (_shouldAnimate) {
      if (!_ticker.isActive && _sleepTimer == null) {
        _lastFrameTimeStamp = null;
        _ticker.start();
      }
    } else {
      _cancelSleep();
      if (_ticker.isActive) {
        _ticker.stop();
      }
      _lastFrameTimeStamp = null;
    }
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appPaused = _isBackgroundState(WidgetsBinding.instance.lifecycleState);
    _gradient = CoverWallGradient.load();
    _gradient.then((gradient) {
      if (mounted) {
        _gradientLoaded = true;
        _syncTicker();
      } else {
        gradient.dispose();
      }
    }, onError: (_) {});

    // Listen to mouse position updates
    WidgetsBinding.instance.pointerRouter.addGlobalRoute(_updateMousePosition);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _tickerEnabled = TickerMode.valuesOf(context).enabled;
    _syncTicker();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final paused = _isBackgroundState(state);
    if (paused == _appPaused) return;
    _appPaused = paused;
    _syncTicker();
  }

  void _onTick(Duration elapsed) {
    final frameTime = SchedulerBinding.instance.currentFrameTimeStamp;
    final lastFrameTime = _lastFrameTimeStamp;
    if (lastFrameTime == null) {
      _lastFrameTimeStamp = frameTime;
      _sleepUntilNextFrame(_minFrameInterval);
      return;
    }

    final delta = frameTime - lastFrameTime;
    if (delta < Duration.zero) {
      _lastFrameTimeStamp = frameTime;
      _sleepUntilNextFrame(_minFrameInterval);
      return;
    }

    if (delta < _minFrameInterval) {
      _sleepUntilNextFrame(_minFrameInterval - delta);
      return;
    }

    _lastFrameTimeStamp = frameTime;
    // A tenth of a unit each second.
    _currentTime += delta.inMicroseconds / Duration.microsecondsPerSecond / 10;
    _time.value = _currentTime;
    _sleepUntilNextFrame(_minFrameInterval);
  }

  void _updateMousePosition(PointerEvent event) {
    if (!_shouldAnimate) return;
    if (event.kind == ui.PointerDeviceKind.touch) return;
    if (widget.effectParams.mouseInfluence == 0) return;
    if (_globalMousePosition.value == event.position) return;
    _globalMousePosition.value = event.position;
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _cancelSleep();
    _ticker.dispose();
    WidgetsBinding.instance.pointerRouter.removeGlobalRoute(
      _updateMousePosition,
    );
    _time.dispose();
    _globalMousePosition.dispose();
    _gradient.then((gradient) => gradient.dispose(), onError: (_) {});
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return FutureBuilder<CoverWallGradient>(
      future: _gradient,
      builder: (context, snapshot) {
        if (!snapshot.hasData) {
          return widget.child;
        }

        final isDark = FluentTheme.of(context).brightness.isDark;
        // The noise lattice the app computes covers a scale below 2 (see
        // NoiseLattice).
        assert(widget.effectParams.scale < 2);

        final gradient = snapshot.data!;

        return ShaderSampler(
          (ui.Image image, Size size, Canvas canvas) {
            final globalMousePosition = _globalMousePosition.value;
            final renderBox = globalMousePosition != null
                ? _containerKey.currentContext?.findRenderObject() as RenderBox?
                : null;
            final mousePosition =
                globalMousePosition != null && renderBox != null
                ? renderBox.globalToLocal(globalMousePosition)
                : Offset.zero;
            gradient.paint(
              canvas,
              size,
              image,
              time: _time.value,
              mouse: mousePosition,
              gradientParams: widget.gradientParams,
              effectParams: widget.effectParams,
              color: widget.color,
              color2: widget.color2,
              isDark: isDark,
              lattice: _lattice,
            );
          },
          repaint: _shaderInputs,
          key: _containerKey,
          child: widget.child,
        );
      },
    );
  }
}
