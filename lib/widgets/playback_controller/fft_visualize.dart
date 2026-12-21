import 'dart:math';
import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../utils/settings_manager.dart';
import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../providers/visualizer_tier.dart';
import '../visualizer/engine/tier_frame_pace.dart';

class FFTVisualizerRegistry {
  static final FFTVisualizerRegistry _instance =
      FFTVisualizerRegistry._internal();
  factory FFTVisualizerRegistry() => _instance;

  late final _WindowVisibilityObserver _windowObserver =
      _WindowVisibilityObserver(this);
  final void Function(bool enabled) _sendEnabled;
  final bool _observesLifecycle;

  FFTVisualizerRegistry._internal()
    : _sendEnabled = _sendRealtimeFftEnabled,
      _observesLifecycle = true {
    final state = WidgetsBinding.instance.lifecycleState;
    _isWindowVisible = state == null || state == AppLifecycleState.resumed;
    WidgetsBinding.instance.addObserver(_windowObserver);
  }

  @visibleForTesting
  FFTVisualizerRegistry.forTesting({
    required void Function(bool enabled) onEnabledChanged,
    bool initialWindowVisible = true,
  }) : _sendEnabled = onEnabledChanged,
       _observesLifecycle = false,
       _isWindowVisible = initialWindowVisible;

  final Set<Object> _visualizers = {};
  bool _isWindowVisible = true;
  bool _isAssistantVisible = false;
  bool? _lastSentEnabled;

  /// Whether realtime FFT should be computed and broadcast: whenever either
  /// a main-window spectrum widget is mounted while the main window is visible,
  /// or the desktop assistant is open and visible.
  bool get shouldCalculateFFT =>
      (_visualizers.isNotEmpty && _isWindowVisible) || _isAssistantVisible;

  void register(Object visualizer) {
    _visualizers.add(visualizer);
    _updateFFTCalculation();
  }

  void unregister(Object visualizer) {
    _visualizers.remove(visualizer);
    _updateFFTCalculation();
  }

  void setWindowVisibility(bool isVisible) {
    if (_isWindowVisible == isVisible) return;
    _isWindowVisible = isVisible;
    _updateFFTCalculation();
  }

  void setAssistantVisibility(bool isVisible) {
    if (_isAssistantVisible == isVisible) return;
    _isAssistantVisible = isVisible;
    _updateFFTCalculation();
  }

  void _updateFFTCalculation() {
    final enabled = shouldCalculateFFT;
    if (_lastSentEnabled == enabled) return;
    _lastSentEnabled = enabled;
    _sendEnabled(enabled);
  }

  void dispose() {
    if (_observesLifecycle) {
      WidgetsBinding.instance.removeObserver(_windowObserver);
    }
  }

  static void _sendRealtimeFftEnabled(bool enabled) {
    SetRealtimeFFTEnabledRequest(enabled: enabled).sendSignalToRust();
  }
}

class FFTVisualize extends StatefulWidget {
  const FFTVisualize({super.key, this.alignment = Alignment.topCenter});

  /// Where the bars, drawn twice as tall as the parent, sit against it. At the
  /// top their middle line is the parent's bottom edge, so that only their
  /// upper half rises over it; at the bottom the middle line is the parent's
  /// top edge, and only the lower half hangs under it.
  final Alignment alignment;

  @override
  FFTVisualizeState createState() => FFTVisualizeState();
}

double tanh(double angle) {
  if (angle > 19.1) {
    return 1.0;
  }

  if (angle < -19.1) {
    return -1.0;
  }

  var e1 = exp(angle);
  var e2 = exp(-angle);
  return (e1 - e2) / (e1 + e2);
}

/// The bars the spectrum shows, changed every frame while music plays.
///
/// They reach [FFTPainter] through this notifier, which repaints the bars
/// alone. A rebuild for each change would rebuild inside the layout builders
/// above the spectrum, and such a rebuild lays out every box up to the nearest
/// relayout boundary; layout marks each of them for paint, so the page around
/// the spectrum would repaint every frame too.
class FFTBars extends ChangeNotifier {
  List<double> values = [];

  void changed() => notifyListeners();
}

/// Per-60-Hz-frame exponential smoothing factors matching Rune 1.0's
/// `flame_visualization` interpolation speed.
const double kSpectrumLerp = 0.2;
const double kMildSpectrumLerp = 0.08;

/// How far the bars move towards the spectrum in [ticks] ticks, moving
/// [step] of the way on each: one repaint after [ticks] ticks leaves them
/// where [ticks] repaints would.
double spectrumStep(double step, num ticks) =>
    ticks == 1 ? step : 1 - pow(1 - step, ticks).toDouble();

/// Advances [current] toward [target] in place using frame-rate-independent
/// exponential smoothing over [framesAt60Hz] 60 Hz frame periods.
void smoothSpectrumBars(
  List<double> current,
  List<double> target,
  double framesAt60Hz, {
  bool mild = false,
}) {
  final t = spectrumStep(
    mild ? kMildSpectrumLerp : kSpectrumLerp,
    framesAt60Hz,
  );
  final count = current.length < target.length ? current.length : target.length;
  for (int i = 0; i < count; i++) {
    current[i] = current[i] + (target[i] - current[i]) * t;
  }
}

/// When the spectrum repaints. On T0 and T1 it repaints on the frames the
/// visualizer draws on ([TierFramePace]): on a 60 Hz screen every second
/// refresh on both T0 and T1 (30 fps), on the same frames as the scene. On
/// T2 and T3 every tick repaints.
class SpectrumPace {
  SpectrumPace([TierFramePace? frames])
    : _frames = frames ?? TierFramePace.shared;

  static const double _referenceFrameUs = 1e6 / 60.0;
  static const double _maxDeltaFrames = 6.0;

  final TierFramePace _frames;

  /// The frame time of the last repaint, or a refresh before the first tick
  /// after a start.
  Duration? _since;

  /// Elapsed wall-clock time since the previous repaint, normalized to 60 Hz
  /// frame periods (`dt / (1/60s)`), updated on every repainting [tick].
  double _lastDeltaFrames = 1.0;

  double get lastDeltaFrames => _lastDeltaFrames;

  /// The tick of the frame at [frameTime] (its vsync time): if the spectrum
  /// repaints on it, returns the refreshes of a [refreshRate] screen since
  /// the last repaint, this one included, which the bars move by; returns
  /// null for a tick it skips. [targetFps] is null where every tick repaints.
  /// Between repaints the ticker may sleep (TierTickerSleep), so the
  /// refreshes come from the frame times.
  int? tick(Duration frameTime, int? targetFps, [double refreshRate = 60]) {
    final period = Duration(microseconds: (1e6 / refreshRate).round());
    final since = _since ??= frameTime - period;
    if (targetFps != null && !_frames.due(frameTime, targetFps)) return null;
    _since = frameTime;
    final elapsedUs = (frameTime - since).inMicroseconds;
    final rawFrames = elapsedUs > 0
        ? elapsedUs / _referenceFrameUs
        : 60.0 / refreshRate;
    _lastDeltaFrames = rawFrames.clamp(0.0, _maxDeltaFrames);
    if (targetFps == null) return 1;
    return max(
      1,
      (elapsedUs / period.inMicroseconds).round(),
    );
  }

  /// Forgets the last repaint, for a ticker that starts again: its first
  /// repaint moves the bars by the refreshes since it started.
  void reset() {
    _since = null;
    _lastDeltaFrames = 1.0;
  }
}

class FFTVisualizeState extends State<FFTVisualize>
    with SingleTickerProviderStateMixin {
  final _bars = FFTBars();
  final _pace = SpectrumPace();
  final _sleep = TierTickerSleep();
  SpectrumGlow? _glow;
  List<double> _targetFftValues = [];
  List<double> _zeroBuffer = const [];
  List<double> _mildBuffer = [];
  late final Ticker _ticker = createTicker(_onTick);
  bool _hasData = false;
  int _lastUpdateTime = 0;
  final _registry = FFTVisualizerRegistry();
  bool _mildSpectrum = false;
  StreamSubscription? _mildSpectrumSubscription;
  StreamSubscription? _fftSubscription;

  @override
  void initState() {
    super.initState();

    _registry.register(this);
    _loadGlow();

    SettingsManager().getValue<String>(kMildSpectrumKey).then((x) {
      if (x == 'true') {
        _mildSpectrum = true;
      }
    });

    _mildSpectrumSubscription = SettingsManager().listenValue<String>(
      kMildSpectrumKey,
      (x) {
        _mildSpectrum = x == 'true' ? true : false;
      },
    );

    _fftSubscription = RealtimeFFT.rustSignalStream.listen((rustSignal) {
      if (!mounted) return;

      final raw = rustSignal.message.value;
      if (_mildSpectrum) {
        if (_mildBuffer.length != raw.length) {
          _mildBuffer = List<double>.filled(raw.length, 0.0);
        }
        for (int i = 0; i < raw.length; i++) {
          _mildBuffer[i] = tanh(raw[i]);
        }
        _targetFftValues = _mildBuffer;
      } else {
        _targetFftValues = raw;
      }
      _lastUpdateTime = DateTime.now().millisecondsSinceEpoch;
      if (!_hasData) {
        _hasData = true;
        if (!_ticker.isTicking) {
          _pace.reset();
          _ticker.start();
        }
      }
    });
  }

  /// The frame rate the spectrum keeps to, or null to repaint every tick.
  int? _targetFps() {
    try {
      final tier = context.read<VisualizerTierProvider>().effectiveTier;
      return tier.number <= 1 ? TierProfile.forTier(tier).targetFps : null;
    } on ProviderNotFoundException {
      return null;
    }
  }

  void _onTick(Duration elapsed) {
    final frameTime = SchedulerBinding.instance.currentFrameTimeStamp;
    final targetFps = _targetFps();
    final refreshRate = screenRefreshRate(context);
    final ticks = _pace.tick(frameTime, targetFps, refreshRate);
    if (targetFps != null) {
      _sleep.untilDue(_ticker, TierFramePace.shared, targetFps, refreshRate);
    }
    if (ticks == null) return;
    final now = DateTime.now().millisecondsSinceEpoch;
    if (now - _lastUpdateTime > 168) {
      final current = _bars.values;
      var hasEnergy = false;
      for (int i = 0; i < current.length; i++) {
        if (current[i].abs() >= 1e-2) {
          hasEnergy = true;
          break;
        }
      }
      if (!_hasData && !hasEnergy) {
        // The bars have fallen: draw them flat once and stop until the next
        // spectrum arrives.
        current.fillRange(0, current.length, 0.0);
        _bars.changed();
        _sleep.cancel();
        _ticker.stop();
        return;
      }

      if (_zeroBuffer.length != current.length) {
        _zeroBuffer = List<double>.filled(current.length, 0.0);
      }
      _targetFftValues = _zeroBuffer;
      _hasData = false;
    }

    _lerpedFftValues(_pace.lastDeltaFrames);
    _bars.changed();
  }

  Future<void> _loadGlow() async {
    final [bars, glow] = await Future.wait([
      ui.FragmentProgram.fromAsset('lib/shaders/spectrum_bars.frag'),
      ui.FragmentProgram.fromAsset('lib/shaders/spectrum_glow.frag'),
    ]);
    if (!mounted) return;
    setState(
      () => _glow = SpectrumGlow(bars.fragmentShader(), glow.fragmentShader()),
    );
  }

  @override
  dispose() {
    _glow?.dispose();
    _fftSubscription?.cancel();
    _mildSpectrumSubscription?.cancel();
    _sleep.cancel();
    _ticker.dispose();
    _bars.dispose();
    _registry.unregister(this);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final color = FluentTheme.of(context).accentColor;

    return LayoutBuilder(
      builder: (context, constraints) {
        double parentHeight = constraints.maxHeight;

        return OverflowBox(
          maxHeight: parentHeight * 2,
          alignment: widget.alignment,
          child: SizedBox(
            height: parentHeight * 2,
            child: RepaintBoundary(
              child: CustomPaint(painter: FFTPainter(_bars, color, _glow)),
            ),
          ),
        );
      },
    );
  }

  /// Moves the bars toward the target spectrum using frame-rate-independent
  /// asymmetric attack/release smoothing over [framesAt60Hz] 60 Hz frames.
  void _lerpedFftValues(double framesAt60Hz) {
    if (_targetFftValues.isEmpty) return;

    var current = _bars.values;
    if (current.length != _targetFftValues.length) {
      current = _bars.values = List.filled(_targetFftValues.length, 0.0);
    }

    smoothSpectrumBars(
      current,
      _targetFftValues,
      framesAt60Hz,
      mild: _mildSpectrum,
    );
  }
}

class _WindowVisibilityObserver extends WidgetsBindingObserver {
  final FFTVisualizerRegistry _registry;

  _WindowVisibilityObserver(this._registry);

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _registry.setWindowVisibility(state == AppLifecycleState.resumed);
  }
}

/// The spectrum's glow: the bars, Gaussian blurred by [blurSigma] and faded
/// to [glowOpacity], which two shaders work out in two passes.
///
/// The glow used to be the bars drawn into a layer that a blur filter and an
/// opacity layer went over every frame. The shaders give the same pixels,
/// drawn only over the bars' bounds grown by three deviations, the area the
/// blur filter drew into: a frame repaints no more of the screen than the glow
/// reaches, so a quiet spectrum repaints a low strip.
///
/// lib/shaders/spectrum_bars.frag blurs the bars up and down, exactly, at the
/// middle of each column of an image, sharing each bar between the columns
/// nearest it. lib/shaders/spectrum_glow.frag then blurs those columns across.
/// Worked out in one pass, each pixel summed every bar within three
/// deviations: 59 of 512 bars on a screen 640 pixels wide. In
/// two, a pixel takes the few bars of its column, and then 25 columns. With
/// nothing else on the screen of a Radxa ZERO 3, its GPU at 400 MHz, the glow
/// in two passes loads the GPU 20%, in one 69%, and as the old blur filter
/// drew it 32%.
///
/// The image covers the area's upper half. It is drawn scaled up over that
/// half, and flipped over the lower half, which mirrors it. A blur of 12
/// leaves no detail finer than a few pixels, so the image has [resolution]
/// pixels for each logical pixel, 4 for each deviation: a third, on every
/// screen. The two passes stay within 1.5 levels of 255 of the blur worked
/// out exactly, at the full resolution and at a third
/// (lib/test/widgets/spectrum_glow_test.dart).
class _GlowKernel {
  const _GlowKernel({
    required this.columnReach,
    required this.pairs,
    required this.offsets,
    required this.weights,
  });

  final int columnReach;
  final int pairs;
  final List<double> offsets;
  final List<double> weights;
}

class SpectrumGlow {
  SpectrumGlow(
    this._barsShader,
    this._glowShader, {
    this.resolution = 4 / blurSigma,
  }) : _kernel = _kernelFor(resolution) {
    _barsShader
      ..setFloat(maxBars + 3, blurSigma)
      ..setFloat(maxBars + 4, 1 / resolution);
    for (int i = 0; i < maxBars; i++) {
      _barsShader.setFloat(i, 0.0);
    }
    for (int i = 0; i < _glowReads; i++) {
      _glowShader
        ..setFloat(i, _kernel.offsets[i])
        ..setFloat(_glowReads + i, _kernel.weights[i]);
    }
    _glowShader.setFloat(2 * _glowReads + 6, _kernel.pairs.toDouble());
  }

  static const double blurSigma = 12.0;

  /// The glow's opacity, matching the pre-shader [Opacity] layer (0.87)
  /// without reproducing Skia's narrow-line seam darkening on 1x screens.
  static const double glowOpacity = 0.87;

  /// The maximum number of bars `lib/shaders/spectrum_bars.frag` accepts.
  ///
  /// The local player sends 512 Nuttall-weighted `flame_visualization` bins
  /// (`playback/src/realtime_fft.rs`). This 512-bar cap is the playback bar
  /// shader's limit (distinct from the remote visualizer feed limit of 4096
  /// values in `visualizer/src/lib.rs`); a longer spectrum fails an assertion
  /// here, as missing bands would leave the glow without them.
  static const int maxBars = 512;

  /// The columns on each side that lib/shaders/spectrum_glow.frag can take
  /// in.
  static const int maxReach = 72;

  /// The reads lib/shaders/spectrum_glow.frag holds room for, four to an
  /// entry of its arrays: the middle column, then [maxReach] columns on each
  /// side two to a read, rounded up to whole entries.
  static const int _glowReads = 40;

  static final Map<double, _GlowKernel> _kernelCache = {};

  static _GlowKernel _kernelFor(double resolution) {
    final cached = _kernelCache[resolution];
    if (cached != null) return cached;

    // The first pass's tent spreads each bar as a Gaussian of 1 / sqrt(6)
    // columns does; the blur across leaves that out, so that the two spread
    // it by the glow's deviation.
    final columnSigma = sqrt(pow(blurSigma * resolution, 2) - 1 / 6);
    final columnReach = (3 * columnSigma).ceil();
    assert(
      columnReach <= maxReach,
      'The glow blurs $maxReach columns across at most, but a resolution of '
      '$resolution needs $columnReach.',
    );

    // The weights of the columns 0..columnReach from the middle, and the
    // reads that take them: the middle column alone, then each pair of
    // neighbours (2k - 1, 2k) on either side in one bilinear read at the point
    // where their weights balance (a last column without a neighbour is read
    // alone, at its own middle).
    final rawWeights = [
      for (int offset = 0; offset <= columnReach; offset++)
        exp(-0.5 * pow(offset / columnSigma, 2)),
    ];
    final total =
        rawWeights[0] +
        2 * rawWeights.skip(1).fold<double>(0.0, (a, b) => a + b);
    final pairs = (columnReach + 1) ~/ 2;
    final offsets = List<double>.filled(_glowReads, 0.0);
    final weights = List<double>.filled(_glowReads, 0.0);
    weights[0] = rawWeights[0] / total;
    for (int i = 1; i < _glowReads; i++) {
      final near = 2 * i - 1;
      final far = 2 * i;
      final wNear = near <= columnReach ? rawWeights[near] : 0.0;
      final wFar = far <= columnReach ? rawWeights[far] : 0.0;
      final w = wNear + wFar;
      offsets[i] = w > 0 ? (near * wNear + far * wFar) / w : 0.0;
      weights[i] = w / total;
    }

    final kernel = _GlowKernel(
      columnReach: columnReach,
      pairs: pairs,
      offsets: offsets,
      weights: weights,
    );
    _kernelCache[resolution] = kernel;
    return kernel;
  }

  /// lib/shaders/spectrum_bars.frag, the first pass.
  final ui.FragmentShader _barsShader;

  /// lib/shaders/spectrum_glow.frag, the second pass.
  final ui.FragmentShader _glowShader;

  /// The pixels of the glow's image for each logical pixel.
  final double resolution;

  final _GlowKernel _kernel;

  late final Paint _barsPaint = Paint()..shader = _barsShader;
  late final Paint _glowPaint = Paint()..shader = _glowShader;

  /// Antialiased, the two halves would each cover part of a row of pixels
  /// that the middle line crosses, and blending one over the other would
  /// leave that row darker. Without, each pixel is in one half. The image's
  /// other edges are 3 deviations from the bars, where the glow is under
  /// half a level.
  final Paint _blitPaint = Paint()
    ..filterQuality = FilterQuality.low
    ..isAntiAlias = false;

  /// The glow image the last frame drew, kept until the next one replaces it.
  ui.Image? _lastImage;
  Size? _lastSize;
  Color? _lastColor;
  int _lastCount = 0;
  int _lastLeft = 0;
  int _lastRight = 0;
  Rect? _lastUpper;
  Rect? _lastSource;
  double _lastMiddle = 0.0;
  final List<double> _lastHalfHeights = List<double>.filled(maxBars, 0.0);

  /// The size in pixels of the image the last frame drew.
  @visibleForTesting
  Size? get lastImageSize => _lastImage == null
      ? null
      : Size(_lastImage!.width.toDouble(), _lastImage!.height.toDouble());

  void _drawCachedImage(
    Canvas canvas,
    ui.Image image,
    Rect source,
    Rect upper,
    double middle,
  ) {
    canvas
      ..drawImageRect(image, source, upper, _blitPaint)
      ..save()
      ..translate(0, 2 * middle)
      ..scale(1, -1)
      ..drawImageRect(image, source, upper, _blitPaint)
      ..restore();
  }

  /// Draws the glow of [values] over [size].
  void paint(Canvas canvas, Size size, List<double> values, Color color) {
    if (values.isEmpty) return;
    assert(
      values.length <= maxBars,
      'The glow draws $maxBars bands at most, but the spectrum has '
      '${values.length}.',
    );

    final count = min(values.length, maxBars);
    final halfSizeHeight = size.height / 2;
    final barWidth = size.width / values.length;
    final middle = halfSizeHeight;
    final reach = 3 * blurSigma;

    var left = ((-barWidth / 2 - reach) * resolution).floor();
    var right = (((count - 0.5) * barWidth + reach) * resolution).ceil();
    final clip = canvas.getLocalClipBounds();
    if (clip.isFinite && !clip.isEmpty) {
      final paddedClipLeft = ((clip.left - reach) * resolution).floor();
      final paddedClipRight = ((clip.right + reach) * resolution).ceil();
      if (paddedClipLeft > left) left = paddedClipLeft;
      if (paddedClipRight < right) right = paddedClipRight;
    }
    if (left >= right) return;

    var tallest = 0.0;
    var unchanged = _lastImage != null &&
        _lastSize == size &&
        _lastColor == color &&
        _lastCount == count &&
        _lastLeft == left &&
        _lastRight == right;
    for (int i = 0; i < count; i++) {
      final halfHeight = (values[i] * halfSizeHeight).abs();
      if (halfHeight > tallest) tallest = halfHeight;
      if (unchanged && halfHeight != _lastHalfHeights[i]) {
        unchanged = false;
      }
    }
    if (tallest == 0) return;
    if (unchanged) {
      _drawCachedImage(
        canvas,
        _lastImage!,
        _lastSource!,
        _lastUpper!,
        _lastMiddle,
      );
      return;
    }

    final alpha = color.a * glowOpacity;
    for (int i = 0; i < count; i++) {
      final halfHeight = (values[i] * halfSizeHeight).abs();
      _lastHalfHeights[i] = halfHeight;
      _barsShader.setFloat(i, halfHeight);
    }
    for (int i = count; i < _lastCount; i++) {
      _lastHalfHeights[i] = 0.0;
      _barsShader.setFloat(i, 0.0);
    }
    _barsShader
      ..setFloat(maxBars, barWidth)
      ..setFloat(maxBars + 1, middle)
      ..setFloat(maxBars + 2, count.toDouble());

    // The glow below the middle line is the glow above it upside down. The
    // image covers the upper half of the area the blur filter drew into, and
    // is drawn a second time flipped over the lower half, so the shaders work
    // out half the pixels. The half is grown to whole pixels of the image,
    // counted up from the middle line, where the two halves meet.
    final width = right - left;
    final height = ((tallest + reach) * resolution).ceil();
    final upper = Rect.fromLTRB(
      left / resolution,
      middle - height / resolution,
      right / resolution,
      middle,
    );
    final source = Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble());

    // The first pass reads the coordinates before the scaling, so each pixel
    // of its image is the bars at the middle of the block it stands for.
    final barsRecorder = ui.PictureRecorder();
    Canvas(barsRecorder)
      ..scale(resolution)
      ..translate(-upper.left, -upper.top)
      ..drawRect(upper, _barsPaint);
    final barsPicture = barsRecorder.endRecording();
    final columns = barsPicture.toImageSync(width, height);
    barsPicture.dispose();

    _glowShader
      ..setFloat(2 * _glowReads, color.r * alpha)
      ..setFloat(2 * _glowReads + 1, color.g * alpha)
      ..setFloat(2 * _glowReads + 2, color.b * alpha)
      ..setFloat(2 * _glowReads + 3, alpha)
      ..setFloat(2 * _glowReads + 4, width.toDouble())
      ..setFloat(2 * _glowReads + 5, height.toDouble());
    _glowShader.setImageSampler(0, columns, filterQuality: FilterQuality.low);
    final glowRecorder = ui.PictureRecorder();
    Canvas(glowRecorder).drawRect(source, _glowPaint);
    final glowPicture = glowRecorder.endRecording();
    final image = glowPicture.toImageSync(width, height);
    glowPicture.dispose();
    columns.dispose();

    _drawCachedImage(canvas, image, source, upper, middle);
    _lastImage?.dispose();
    _lastImage = image;
    _lastSize = size;
    _lastColor = color;
    _lastCount = count;
    _lastLeft = left;
    _lastRight = right;
    _lastUpper = upper;
    _lastSource = source;
    _lastMiddle = middle;
  }

  void dispose() {
    _lastImage?.dispose();
    _lastImage = null;
    _barsShader.dispose();
    _glowShader.dispose();
  }
}

class FFTPainter extends CustomPainter {
  FFTPainter(this.bars, this.color, this.glow) : super(repaint: bars);

  final FFTBars bars;
  final Color color;

  /// The glow, or null while its shaders load.
  final SpectrumGlow? glow;

  @override
  void paint(Canvas canvas, Size size) =>
      glow?.paint(canvas, size, bars.values, color);

  @override
  bool shouldRepaint(FFTPainter oldDelegate) =>
      oldDelegate.bars != bars ||
      oldDelegate.color != color ||
      oldDelegate.glow != glow;
}
