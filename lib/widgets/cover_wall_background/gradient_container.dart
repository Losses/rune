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

/// Sets the uniforms of lib/shaders/gradient_field.frag for one drawing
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
/// The colour field (lib/shaders/gradient_field.frag) is laid out in the
/// wall's own coordinates and changes over a large part of it, whatever its
/// size. So it is worked out on a grid at most [fieldSize] pixels along the
/// wall's longer side, into an image that lib/shaders/gradient.frag scales
/// back up and lays over the covers, which keep their full resolution. On a
/// grid of 320 no pixel moves by more than a level of 255, from 21:9 to a phone
/// held upright (lib/test/widgets/gradient_shader_test.dart), so every platform
/// draws it so: the GPU works the field out for at most 321 by 321 pixels
/// instead of every pixel of the wall.
class CoverWallGradient {
  CoverWallGradient(this._field, this._composite, {this.fieldSize = 320});

  static const int defaultFieldSize = 320;

  static Future<CoverWallGradient> load() async {
    final (field, composite) = await (
      ui.FragmentProgram.fromAsset('lib/shaders/gradient_field.frag'),
      ui.FragmentProgram.fromAsset('lib/shaders/gradient.frag'),
    ).wait;
    return CoverWallGradient(
      field.fragmentShader(),
      composite.fragmentShader(),
      fieldSize: defaultFieldSize,
    );
  }

  final ui.FragmentShader _field;
  final ui.FragmentShader _composite;
  final int fieldSize;
  late final Paint _fieldPaint = Paint()..shader = _field;
  late final Paint _compositePaint = Paint()..shader = _composite;

  /// The field the last frame drew, kept until the next one replaces it.
  ui.Image? _lastField;
  Size? _lastSize;
  double? _lastTime;
  Offset? _lastMouse;
  Color? _lastColor;
  Color? _lastColor2;
  bool? _lastIsDark;
  GradientParams? _lastGradientParams;
  EffectParams? _lastEffectParams;
  int? _lastWidth;
  int? _lastHeight;

  Size? _lastCompositeSize;
  int? _lastCompositeWidth;
  int? _lastCompositeHeight;
  double? _lastCompositeCell;
  bool? _lastCompositeIsDark;
  ui.Image? _lastCompositeField;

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
    final cell = max(1.0, max(size.width, size.height) / fieldSize);
    final width = (size.width / cell).ceil() + 1;
    final height = (size.height / cell).ceil() + 1;

    final fieldMatches =
        _lastField != null &&
        _lastSize == size &&
        _lastTime == time &&
        _lastMouse == mouse &&
        _lastColor == color &&
        _lastColor2 == color2 &&
        _lastIsDark == isDark &&
        _lastWidth == width &&
        _lastHeight == height &&
        _lastGradientParams != null &&
        _lastGradientParams!.multX == gradientParams.multX &&
        _lastGradientParams!.multY == gradientParams.multY &&
        _lastGradientParams!.brightness == gradientParams.brightness &&
        _lastEffectParams != null &&
        _lastEffectParams!.mouseInfluence == effectParams.mouseInfluence &&
        _lastEffectParams!.scale == effectParams.scale &&
        _lastEffectParams!.noise == effectParams.noise &&
        _lastEffectParams!.bw == effectParams.bw;

    final ui.Image field;
    if (fieldMatches) {
      field = _lastField!;
    } else {
      setGradientUniforms(
        _field,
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
      // The field shader reads the coordinates before the scaling and moving, so
      // pixel i of the small image is the field at i grid cells. The first and
      // the last pixels sit on the edges of the drawing and beyond, so that
      // every point of the drawing lies between pixels and is interpolated, and
      // the field covers the whole image, so no pixel is partly transparent.
      final recorder = ui.PictureRecorder();
      Canvas(recorder)
        ..scale(1 / cell)
        ..translate(cell / 2, cell / 2)
        ..drawRect(
          Rect.fromLTWH(-cell / 2, -cell / 2, width * cell, height * cell),
          _fieldPaint,
        );
      final picture = recorder.endRecording();
      field = picture.toImageSync(width, height);
      picture.dispose();

      _lastField?.dispose();
      _lastField = field;
      _lastSize = size;
      _lastTime = time;
      _lastMouse = mouse;
      _lastColor = color;
      _lastColor2 = color2;
      _lastIsDark = isDark;
      _lastGradientParams = gradientParams;
      _lastEffectParams = effectParams;
      _lastWidth = width;
      _lastHeight = height;
    }

    if (_lastCompositeSize != size ||
        _lastCompositeWidth != width ||
        _lastCompositeHeight != height ||
        _lastCompositeCell != cell) {
      _composite
        // resolution
        ..setFloat(0, size.width)
        ..setFloat(1, size.height)
        // u_field_scale
        ..setFloat(2, size.width / (width * cell))
        ..setFloat(3, size.height / (height * cell))
        // u_field_offset
        ..setFloat(4, 0.5 / width)
        ..setFloat(5, 0.5 / height);
      _lastCompositeSize = size;
      _lastCompositeWidth = width;
      _lastCompositeHeight = height;
      _lastCompositeCell = cell;
    }
    if (_lastCompositeIsDark != isDark) {
      // u_is_dark
      _composite.setFloat(6, isDark ? 1 : 0);
      _lastCompositeIsDark = isDark;
    }
    _composite.setImageSampler(0, covers);
    if (!identical(_lastCompositeField, field)) {
      _composite.setImageSampler(1, field, filterQuality: FilterQuality.low);
      _lastCompositeField = field;
    }
    canvas.drawRect(Offset.zero & size, _compositePaint);
  }

  void dispose() {
    _lastCompositeField = null;
    _lastField?.dispose();
    _field.dispose();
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
  Duration? _lastElapsed;
  Duration? _lastTickElapsed;
  double _currentTime = 0.0;
  bool _appPaused = false;
  bool _tickerEnabled = true;
  bool _gradientLoaded = false;

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  bool get _shouldAnimate => _gradientLoaded && !_appPaused && _tickerEnabled;

  void _syncTicker() {
    if (_shouldAnimate) {
      if (!_ticker.isActive) {
        _lastElapsed = null;
        _lastTickElapsed = null;
        _ticker.start();
      }
    } else if (_ticker.isActive) {
      _ticker.stop();
      _lastElapsed = null;
      _lastTickElapsed = null;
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
    if (_lastElapsed == null || _lastTickElapsed == null) {
      _lastElapsed = elapsed;
      _lastTickElapsed = elapsed;
      return;
    }

    if (elapsed - _lastTickElapsed! < _minFrameInterval) {
      return;
    }

    final delta = elapsed - _lastElapsed!;
    _lastElapsed = elapsed;
    _lastTickElapsed = elapsed;
    // A tenth of a unit each second.
    _currentTime += delta.inMicroseconds / Duration.microsecondsPerSecond / 10;
    _time.value = _currentTime;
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
            final renderBox =
                _containerKey.currentContext?.findRenderObject() as RenderBox?;
            final globalMousePosition = _globalMousePosition.value;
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
