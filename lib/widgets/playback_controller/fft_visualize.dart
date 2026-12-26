import 'dart:ffi' as ffi;
import 'dart:math';
import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../utils/settings_manager.dart';
import '../../bindings/bindings.dart';
import '../../constants/configurations.dart';
import '../../providers/visualizer_tier.dart';
import '../visualizer/engine/tier_frame_pace.dart';
import 'constants/playback_controller_height.dart';
import 'native_spectrum_underlay.dart';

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
  if (angle == 0.0) {
    return 0.0;
  }

  if (angle > 20.0) {
    return 1.0;
  }

  if (angle < -20.0) {
    return -1.0;
  }

  final e2x = exp(2.0 * angle);
  return (e2x - 1.0) / (e2x + 1.0);
}

/// The bars the spectrum shows, changed every frame while music plays.
///
/// They reach [FFTPainter] through this notifier, which repaints the bars
/// alone. A rebuild for each change would rebuild inside the layout builders
/// above the spectrum, and such a rebuild lays out every box up to the nearest
/// relayout boundary; layout marks each of them for paint, so the page around
/// the spectrum would repaint every frame too.
class FFTBars extends ChangeNotifier {
  List<double> values = Float32List(0);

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

double? _lastNormalFramesAt60Hz;
double _lastNormalSpectrumStep = 0.0;
double? _lastMildFramesAt60Hz;
double _lastMildSpectrumStep = 0.0;

double _cachedSpectrumStep(bool mild, double framesAt60Hz) {
  if (mild) {
    if (framesAt60Hz == 1.0) return kMildSpectrumLerp;
    if (_lastMildFramesAt60Hz != framesAt60Hz) {
      _lastMildFramesAt60Hz = framesAt60Hz;
      _lastMildSpectrumStep = spectrumStep(kMildSpectrumLerp, framesAt60Hz);
    }
    return _lastMildSpectrumStep;
  }
  if (framesAt60Hz == 1.0) return kSpectrumLerp;
  if (_lastNormalFramesAt60Hz != framesAt60Hz) {
    _lastNormalFramesAt60Hz = framesAt60Hz;
    _lastNormalSpectrumStep = spectrumStep(kSpectrumLerp, framesAt60Hz);
  }
  return _lastNormalSpectrumStep;
}

/// Advances [current] toward [target] in place using frame-rate-independent
/// exponential smoothing over [framesAt60Hz] 60 Hz frame periods.
///
/// Returns `true` if any element in [current] changed.
bool smoothSpectrumBars(
  List<double> current,
  List<double> target,
  double framesAt60Hz, {
  bool mild = false,
}) {
  final t = _cachedSpectrumStep(mild, framesAt60Hz);
  final count = current.length < target.length ? current.length : target.length;
  var changed = false;
  if (current is Float32List &&
      target is Float32List &&
      (current.offsetInBytes & 15) == 0 &&
      (target.offsetInBytes & 15) == 0) {
    final simdLen = count >> 2;
    if (simdLen > 0) {
      final cur4 = current.buffer.asFloat32x4List(
        current.offsetInBytes,
        simdLen,
      );
      final tgt4 = target.buffer.asFloat32x4List(
        target.offsetInBytes,
        simdLen,
      );
      final t4 = Float32x4.splat(t);
      for (int i = 0; i < simdLen; i++) {
        final prev = cur4[i];
        final next = prev + (tgt4[i] - prev) * t4;
        if (next.notEqual(prev).signMask != 0) {
          cur4[i] = next;
          changed = true;
        }
      }
    }
    for (int i = simdLen << 2; i < count; i++) {
      final prev = current[i];
      final next = prev + (target[i] - prev) * t;
      if (next != prev) {
        current[i] = next;
        changed = true;
      }
    }
    return changed;
  }
  if (current is Float64List && target is Float32List) {
    for (int i = 0; i < count; i++) {
      final prev = current[i];
      final next = prev + (target[i] - prev) * t;
      if (next != prev) {
        current[i] = next;
        changed = true;
      }
    }
    return changed;
  }
  if (current is Float64List && target is Float64List) {
    for (int i = 0; i < count; i++) {
      final prev = current[i];
      final next = prev + (target[i] - prev) * t;
      if (next != prev) {
        current[i] = next;
        changed = true;
      }
    }
    return changed;
  }
  for (int i = 0; i < count; i++) {
    final prev = current[i];
    final next = prev + (target[i] - prev) * t;
    if (next != prev) {
      current[i] = next;
      changed = true;
    }
  }
  return changed;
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
    _lastDeltaFrames = rawFrames < 0.0
        ? 0.0
        : (rawFrames > _maxDeltaFrames ? _maxDeltaFrames : rawFrames);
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
  static const Duration _idleTimeout = Duration(milliseconds: 168);

  final _bars = FFTBars();
  final _pace = SpectrumPace();
  final _sleep = TierTickerSleep();
  SpectrumGlow? _glow;
  List<double> _targetFftValues = const [];
  Float32List _zeroBuffer = Float32List(0);
  Float32List _mildBuffer = Float32List(0);
  late final Ticker _ticker = createTicker(_onTick);
  bool _hasData = false;
  bool _dataArrived = false;
  Duration? _lastUpdateFrameTime;
  final _registry = FFTVisualizerRegistry();
  bool _mildSpectrum = false;
  StreamSubscription? _mildSpectrumSubscription;
  StreamSubscription? _fftSubscription;
  VisualizerTierProvider? _tierProvider;
  int? _cachedTargetFps;
  double _cachedRefreshRate = 60;
  RuneSpectrumUnderlayFfi? _underlayFfi;
  ffi.Pointer<ffi.Float> _fftNativeBuf = ffi.nullptr;
  int _fftNativeBufLen = 0;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _cachedRefreshRate = screenRefreshRate(context);
    VisualizerTierProvider? nextTierProvider;
    try {
      nextTierProvider = Provider.of<VisualizerTierProvider>(
        context,
        listen: false,
      );
    } on ProviderNotFoundException {
      nextTierProvider = null;
    }
    if (!identical(_tierProvider, nextTierProvider)) {
      _tierProvider?.removeListener(_handleTierChanged);
      _tierProvider = nextTierProvider;
      _tierProvider?.addListener(_handleTierChanged);
    }
    _handleTierChanged();
  }

  void _handleTierChanged() {
    final provider = _tierProvider;
    if (provider == null) {
      _cachedTargetFps = null;
      return;
    }
    final tier = provider.effectiveTier;
    _cachedTargetFps = tier.number <= 1
        ? TierProfile.forTier(tier).targetFps
        : null;
  }

  void _handleUnderlayActiveChanged() {
    if (!mounted) return;
    if (NativeSpectrumUnderlayController.instance.active.value) {
      _sleep.cancel();
      _ticker.stop();
      _hasData = false;
    }
  }

  void _pushRawFftToNative(List<double> raw) {
    final ffiBridge = _underlayFfi;
    if (ffiBridge == null || raw.isEmpty) return;
    final len = raw.length <= SpectrumGlow.maxBars
        ? raw.length
        : SpectrumGlow.maxBars;
    if (_fftNativeBufLen < len) {
      ffiBridge.freeFloats(_fftNativeBuf);
      _fftNativeBuf = ffiBridge.allocFloats(len);
      _fftNativeBufLen = _fftNativeBuf == ffi.nullptr ? 0 : len;
    }
    if (_fftNativeBuf == ffi.nullptr) return;
    final dst = _fftNativeBuf.asTypedList(len);
    for (int i = 0; i < len; i++) {
      dst[i] = raw[i];
    }
    ffiBridge.pushFft(_fftNativeBuf, len, _mildSpectrum);
  }

  @override
  void initState() {
    super.initState();

    _registry.register(this);
    _underlayFfi = RuneSpectrumUnderlayFfi.tryOpen();
    final underlay = NativeSpectrumUnderlayController.instance;
    underlay.active.addListener(_handleUnderlayActiveChanged);
    underlay.setFftMounted(true);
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
      if (NativeSpectrumUnderlayController.instance.active.value &&
          _underlayFfi != null) {
        _pushRawFftToNative(raw);
        return;
      }
      if (_mildSpectrum) {
        if (_mildBuffer.length != raw.length) {
          _mildBuffer = Float32List(raw.length);
        }
        for (int i = 0; i < raw.length; i++) {
          _mildBuffer[i] = tanh(raw[i]);
        }
        _targetFftValues = _mildBuffer;
      } else {
        _targetFftValues = raw;
      }
      _dataArrived = true;
      if (!_hasData) {
        _hasData = true;
        if (!_ticker.isTicking) {
          _pace.reset();
          _ticker.start();
        }
      }
    });
  }

  void _onTick(Duration elapsed) {
    final frameTime = SchedulerBinding.instance.currentFrameTimeStamp;
    if (_dataArrived) {
      _dataArrived = false;
      _lastUpdateFrameTime = frameTime;
    }
    final targetFps = _cachedTargetFps;
    final refreshRate = _cachedRefreshRate;
    final ticks = _pace.tick(frameTime, targetFps, refreshRate);
    if (targetFps != null) {
      _sleep.untilDue(_ticker, TierFramePace.shared, targetFps, refreshRate);
    }
    if (ticks == null) return;
    if (_lastUpdateFrameTime != null &&
        frameTime - _lastUpdateFrameTime! > _idleTimeout) {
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
        _zeroBuffer = Float32List(current.length);
      }
      _targetFftValues = _zeroBuffer;
      _hasData = false;
    }

    if (_lerpedFftValues(_pace.lastDeltaFrames)) {
      _bars.changed();
    }
  }

  Future<void> _loadGlow() async {
    final glow = await ui.FragmentProgram.fromAsset(
      'lib/shaders/spectrum_glow.frag',
    );
    if (!mounted) return;
    setState(() => _glow = SpectrumGlow(glow.fragmentShader()));
  }

  @override
  dispose() {
    final underlay = NativeSpectrumUnderlayController.instance;
    underlay.active.removeListener(_handleUnderlayActiveChanged);
    underlay.setFftMounted(false);
    _underlayFfi?.freeFloats(_fftNativeBuf);
    _fftNativeBuf = ffi.nullptr;
    _fftNativeBufLen = 0;
    _tierProvider?.removeListener(_handleTierChanged);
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
    final theme = FluentTheme.of(context);
    final color = theme.accentColor;
    final bgColor = theme.micaBackgroundColor;
    final mediaQuery = MediaQuery.of(context);
    final viewportWidth = mediaQuery.size.width;
    final viewportHeight = mediaQuery.size.height;
    final dpr = mediaQuery.devicePixelRatio;
    final bottomPadding = mediaQuery.viewPadding.bottom;

    return ValueListenableBuilder<bool>(
      valueListenable: NativeSpectrumUnderlayController.instance.active,
      builder: (context, nativeActive, _) {
        return ExcludeSemantics(
          child: LayoutBuilder(
            builder: (context, constraints) {
              final parentHeight = constraints.maxHeight;
              final parentWidth = constraints.maxWidth;
              if (nativeActive) {
                final barHeightDp =
                    parentHeight.isFinite && parentHeight > 0
                        ? parentHeight
                        : playbackControllerHeight;
                final bounds = computeNativeSpectrumUnderlayBounds(
                  viewportWidth: viewportWidth,
                  viewportHeight: viewportHeight,
                  bottomPadding: bottomPadding,
                  barHeightDp: barHeightDp,
                  dpr: dpr,
                );
                final targetFps = _cachedTargetFps ?? 60;
                SchedulerBinding.instance.addPostFrameCallback((_) {
                  if (!mounted) return;
                  NativeSpectrumUnderlayController.instance.configure(
                    leftPx: 0,
                    topPx: bounds.topPx,
                    widthPx: bounds.widthPx,
                    heightPx: bounds.heightPx,
                    dpr: dpr,
                    bgArgb: bgColor.toARGB32(),
                    glowArgb: color.toARGB32(),
                    targetFps: targetFps,
                    active: NativeSpectrumUnderlayController
                        .instance
                        .active
                        .value,
                    mild: _mildSpectrum,
                    parentWidthDp: parentWidth.isFinite && parentWidth > 0
                        ? parentWidth
                        : viewportWidth,
                    parentHeightDp: barHeightDp,
                    bleedDp: bounds.bleedDp,
                  );
                });
                return const SizedBox.shrink();
              }

              final visibleBounds = computeFFTVisibleBounds(
                parentWidth: parentWidth,
                parentHeight: parentHeight,
                viewportWidth: viewportWidth,
                alignment: widget.alignment,
              );

              return OverflowBox(
                maxHeight: parentHeight * 2,
                alignment: widget.alignment,
                child: SizedBox(
                  height: parentHeight * 2,
                  child: RepaintBoundary(
                    child: CustomPaint(
                      painter: FFTPainter(
                        _bars,
                        color,
                        _glow,
                        visibleBounds: visibleBounds,
                      ),
                    ),
                  ),
                ),
              );
            },
          ),
        );
      },
    );
  }

  /// Moves the bars toward the target spectrum using frame-rate-independent
  /// asymmetric attack/release smoothing over [framesAt60Hz] 60 Hz frames.
  ///
  /// Returns `true` if any bar value or length changed.
  bool _lerpedFftValues(double framesAt60Hz) {
    if (_targetFftValues.isEmpty) return false;

    var current = _bars.values;
    var resized = false;
    if (current.length != _targetFftValues.length) {
      current = _bars.values = Float32List(_targetFftValues.length);
      resized = true;
    }

    final changed = smoothSpectrumBars(
      current,
      _targetFftValues,
      framesAt60Hz,
      mild: _mildSpectrum,
    );
    return resized || changed;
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

/// Computes the local visible rectangle inside the double-height [FFTVisualize]
/// canvas, clipping out horizontal overflow beyond [viewportWidth] when
/// centered and the offscreen vertical half (below the parent bar when
/// [alignment] is upward, or above in lab mode). When [alignment] is upward
/// (`alignment.y < 0`), the top bound expands by `3 * blurSigma` so the full
/// Gaussian glow tail bleeds smoothly above the playback bar without clipping.
Rect computeFFTVisibleBounds({
  required double parentWidth,
  required double parentHeight,
  required double viewportWidth,
  required Alignment alignment,
}) {
  final hasFiniteWidth = parentWidth.isFinite && parentWidth > 0;
  final overflowX =
      hasFiniteWidth && viewportWidth.isFinite && parentWidth > viewportWidth
      ? (parentWidth - viewportWidth) / 2
      : 0.0;
  final visibleLeft = overflowX;
  final visibleRight = hasFiniteWidth
      ? parentWidth - overflowX
      : double.infinity;

  final hasFiniteHeight = parentHeight.isFinite && parentHeight > 0;
  final baseTop = hasFiniteHeight
      ? parentHeight * (alignment.y + 1.0) * 0.5
      : 0.0;
  final visibleTop = hasFiniteHeight && alignment.y < 0
      ? baseTop - 3.0 * SpectrumGlow.blurSigma
      : baseTop;
  final visibleBottom = hasFiniteHeight
      ? baseTop + parentHeight
      : double.infinity;

  return Rect.fromLTRB(visibleLeft, visibleTop, visibleRight, visibleBottom);
}

/// The spectrum's glow: the bars, Gaussian blurred by [blurSigma] and faded
/// to [glowOpacity], evaluated analytically in a single fragment shader pass
/// (`lib/shaders/spectrum_glow.frag`) directly onto the target canvas with
/// zero offscreen [ui.PictureRecorder] or `toImageSync()` texture allocations.
class SpectrumGlow {
  SpectrumGlow(
    this._glowShader, {
    @visibleForTesting void Function(int index, double value)? debugOnSetFloat,
  }) : _debugOnSetFloat = debugOnSetFloat {
    for (int i = 0; i < maxBars; i++) {
      _setFloat(i, 0.0);
    }
    _setFloat(_paramsSlot + 3, 1.0 / blurSigma);
  }

  static const double blurSigma = 12.0;

  /// The glow's opacity, matching the pre-shader [Opacity] layer (0.87)
  /// without reproducing Skia's narrow-line seam darkening on 1x screens.
  static const double glowOpacity = 0.87;

  /// The maximum number of bars `lib/shaders/spectrum_glow.frag` accepts.
  ///
  /// The local player sends 512 Nuttall-weighted `flame_visualization` bins
  /// (`playback/src/realtime_fft.rs`). This 512-bar cap is the playback bar
  /// shader's limit (distinct from the remote visualizer feed limit of 4096
  /// values in `visualizer/src/lib.rs`); a longer spectrum fails an assertion
  /// here, as missing bands would leave the glow without them.
  static const int maxBars = 512;

  static const int _colorSlot = maxBars;
  static const int _paramsSlot = maxBars + 4;
  static const int _barWindowSlot = maxBars + 8;

  final ui.FragmentShader _glowShader;
  final void Function(int index, double value)? _debugOnSetFloat;
  late final Paint _glowPaint = Paint()..shader = _glowShader;

  void _setFloat(int index, double value) {
    _glowShader.setFloat(index, value);
    _debugOnSetFloat?.call(index, value);
  }

  Color? _lastColor;
  double? _lastBarWidth;
  int? _lastCount;
  double? _lastMiddle;
  int? _lastFirstVisible;
  int? _lastLastVisible;
  Rect? _lastActiveRect;
  Rect? _cachedActiveRect;
  final Float32List _lastHalfHeights = Float32List(maxBars);

  /// The clipped local rectangle drawn by the last [paint] call, or null if
  /// nothing was drawn.
  @visibleForTesting
  Rect? get lastActiveRect => _lastActiveRect;

  /// Draws the glow of [values] over [size] in a single analytical shader pass.
  void paint(
    Canvas canvas,
    Size size,
    List<double> values,
    Color color, {
    Rect? visibleBounds,
  }) {
    _lastActiveRect = null;
    if (values.isEmpty || size.isEmpty) return;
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

    var left = -barWidth / 2 - reach;
    var right = (count - 0.5) * barWidth + reach;
    final clip = canvas.getLocalClipBounds();
    final hasClip = clip.isFinite && !clip.isEmpty;
    if (hasClip) {
      if (clip.left > left) left = clip.left;
      if (clip.right < right) right = clip.right;
    }
    if (visibleBounds != null) {
      if (visibleBounds.left > left) left = visibleBounds.left;
      if (visibleBounds.right < right) right = visibleBounds.right;
    }
    if (left >= right) return;

    var firstVisible = ((left - reach) / barWidth - 0.5).floor();
    var lastVisible = ((right + reach) / barWidth + 0.5).ceil();
    if (firstVisible < 0) firstVisible = 0;
    if (lastVisible > count - 1) lastVisible = count - 1;
    if (firstVisible > lastVisible) return;

    // Scan the tallest visible bar and the active horizontal span, and upload
    // only changed half-heights in one pass over the visible window.
    var tallest = 0.0;
    var minActive = -1;
    var maxActive = -1;
    for (int i = firstVisible; i <= lastVisible; i++) {
      final halfHeight = (values[i] * halfSizeHeight).abs();
      if (halfHeight > 0) {
        if (halfHeight > tallest) tallest = halfHeight;
        if (minActive < 0) minActive = i;
        maxActive = i;
      }
      final prevHalfHeight = _lastHalfHeights[i];
      if (halfHeight != prevHalfHeight) {
        _lastHalfHeights[i] = halfHeight;
        final storedHalfHeight = _lastHalfHeights[i];
        if (storedHalfHeight != prevHalfHeight) {
          _setFloat(i, storedHalfHeight);
        }
      }
    }
    if (tallest == 0) return;

    // Tighten horizontally to the active bars plus reach (3 * blurSigma = 36 px,
    // matching spectrum_glow.frag where fragments beyond reach have alpha 0).
    final activeLeft = (minActive - 0.5) * barWidth - reach;
    final activeRight = (maxActive + 0.5) * barWidth + reach;
    if (activeLeft > left) left = activeLeft;
    if (activeRight < right) right = activeRight;
    if (left >= right) return;

    var top = middle - (tallest + reach);
    var bottom = middle + (tallest + reach);
    if (hasClip) {
      if (clip.top > top) top = clip.top;
      if (clip.bottom < bottom) bottom = clip.bottom;
    }
    if (visibleBounds != null) {
      if (visibleBounds.top > top) top = visibleBounds.top;
      if (visibleBounds.bottom < bottom) bottom = visibleBounds.bottom;
    }
    if (top >= bottom) return;

    if (_lastColor != color) {
      _lastColor = color;
      _setFloat(_colorSlot, color.r);
      _setFloat(_colorSlot + 1, color.g);
      _setFloat(_colorSlot + 2, color.b);
      _setFloat(_colorSlot + 3, color.a * glowOpacity);
    }

    if (_lastBarWidth != barWidth) {
      _lastBarWidth = barWidth;
      _setFloat(_paramsSlot, barWidth);
    }
    if (_lastCount != count) {
      _lastCount = count;
      _setFloat(_paramsSlot + 1, count.toDouble());
    }
    if (_lastMiddle != middle) {
      _lastMiddle = middle;
      _setFloat(_paramsSlot + 2, middle);
    }

    final windowFirst = minActive;
    final windowLast = maxActive;
    if (_lastFirstVisible != windowFirst || _lastLastVisible != windowLast) {
      _lastFirstVisible = windowFirst;
      _lastLastVisible = windowLast;
      _setFloat(_barWindowSlot, windowFirst.toDouble());
      _setFloat(_barWindowSlot + 1, windowLast.toDouble());
    }

    final cached = _cachedActiveRect;
    final activeRect =
        (cached != null &&
            cached.left == left &&
            cached.top == top &&
            cached.right == right &&
            cached.bottom == bottom)
        ? cached
        : (_cachedActiveRect = Rect.fromLTRB(left, top, right, bottom));
    _lastActiveRect = activeRect;
    canvas.drawRect(activeRect, _glowPaint);
  }

  void dispose() {
    _glowShader.dispose();
  }
}

class FFTPainter extends CustomPainter {
  FFTPainter(this.bars, this.color, this.glow, {this.visibleBounds})
    : super(repaint: bars);

  final FFTBars bars;
  final Color color;

  /// The glow, or null while its shaders load.
  final SpectrumGlow? glow;

  /// Local visible rectangle clipped to the viewport and active vertical half.
  final Rect? visibleBounds;

  @override
  void paint(Canvas canvas, Size size) =>
      glow?.paint(canvas, size, bars.values, color, visibleBounds: visibleBounds);

  @override
  bool shouldRepaint(FFTPainter oldDelegate) =>
      oldDelegate.bars != bars ||
      oldDelegate.color != color ||
      oldDelegate.glow != glow ||
      oldDelegate.visibleBounds != visibleBounds;

  @override
  bool shouldRebuildSemantics(covariant FFTPainter oldDelegate) => false;
}
