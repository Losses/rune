import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';

typedef _AllocBufNative = ffi.Int64 Function(ffi.Size size);
typedef _AllocBufDart = int Function(int size);
typedef _FreeBufNative = ffi.Void Function(ffi.Int64 ptr);
typedef _FreeBufDart = void Function(int ptr);
typedef _PushFftNative = ffi.Void Function(
  ffi.Pointer<ffi.Float> data,
  ffi.Int32 len,
  ffi.Int32 mild,
);
typedef _PushFftDart = void Function(
  ffi.Pointer<ffi.Float> data,
  int len,
  int mild,
);

/// Transform parameters applied to [FFTVisualize] inside `PlaybackController`
/// in normal (non-lab) mode.
const double kSpectrumScaleY = 0.9;
const double kSpectrumTranslateY = (1.0 - kSpectrumScaleY) * 100.0;
const double kSpectrumBlurSigma = 12.0;

/// Exact upward bleed in dp above the playback bar top edge for the 3-sigma
/// Gaussian glow tail at amplitude 1.0 after applying `PlaybackController`'s
/// `(scaleY, translateY)` transform.
double computeSpectrumTopBleedDp({
  double scaleY = kSpectrumScaleY,
  double translateY = kSpectrumTranslateY,
  double blurSigma = kSpectrumBlurSigma,
}) {
  final reach = 3.0 * blurSigma;
  final barYMin = scaleY * (-reach + translateY);
  return barYMin < 0.0 ? -barYMin : 0.0;
}

/// Computes the Android native `SurfaceView` pixel bounds including the upward
/// glow bleed strip above the playback bar.
///
/// Uses `floor()` for `topPx` so the underlay always meets or sits beneath the
/// bottom edge of `main.dart`'s opaque background cutout without a rounding gap,
/// and reports the exact pixel-aligned [bleedDp] so the shader keeps the bars
/// anchored at the exact same vertical position inside the playback bar.
({int topPx, int widthPx, int heightPx, double bleedDp})
computeNativeSpectrumUnderlayBounds({
  required double viewportWidth,
  required double viewportHeight,
  required double bottomPadding,
  required double barHeightDp,
  required double dpr,
  double? topBleedDp,
}) {
  final bleedDp = topBleedDp ?? computeSpectrumTopBleedDp();
  final widthPx = (viewportWidth * dpr).round();
  final barBottomPx = ((viewportHeight - bottomPadding) * dpr).round();
  final barTopPx =
      ((viewportHeight - bottomPadding - barHeightDp) * dpr).round();
  final rawTopPx =
      ((viewportHeight - bottomPadding - barHeightDp - bleedDp) * dpr).floor();
  final topPx = rawTopPx < 0 ? 0 : rawTopPx;
  final heightPx = barBottomPx - topPx;
  final actualBleedDp = dpr > 0 ? (barTopPx - topPx) / dpr : bleedDp;
  return (
    topPx: topPx,
    widthPx: widthPx,
    heightPx: heightPx > 0 ? heightPx : 0,
    bleedDp: actualBleedDp > 0 ? actualBleedDp : 0.0,
  );
}

/// Pure activation gating predicate for the Android native spectrum underlay.
bool shouldUseNativeSpectrumUnderlay({
  required bool isAndroid,
  required bool fftMounted,
  required bool mainContentBehindChrome,
  required bool labMode,
  required bool showDisk,
}) {
  return isAndroid &&
      fftMounted &&
      !mainContentBehindChrome &&
      !labMode &&
      !showDisk;
}

class RuneSpectrumUnderlayFfi {
  RuneSpectrumUnderlayFfi._(this._alloc, this._free, this._pushFft);

  final _AllocBufDart _alloc;
  final _FreeBufDart _free;
  final _PushFftDart _pushFft;

  static RuneSpectrumUnderlayFfi? _cached;
  static bool _attempted = false;

  static RuneSpectrumUnderlayFfi? tryOpen() {
    if (!Platform.isAndroid) return null;
    if (_attempted) return _cached;
    _attempted = true;
    try {
      final lib = ffi.DynamicLibrary.open('librune_gl_texture_android.so');
      final alloc = lib.lookupFunction<_AllocBufNative, _AllocBufDart>(
        'rune_gl_android_alloc_frame_buf',
      );
      final free = lib.lookupFunction<_FreeBufNative, _FreeBufDart>(
        'rune_gl_android_free_frame_buf',
      );
      final pushFft = lib.lookupFunction<_PushFftNative, _PushFftDart>(
        'rune_gl_android_spectrum_push_fft',
      );
      _cached = RuneSpectrumUnderlayFfi._(alloc, free, pushFft);
    } catch (_) {
      _cached = null;
    }
    return _cached;
  }

  ffi.Pointer<ffi.Float> allocFloats(int count) {
    if (count <= 0) return ffi.nullptr;
    final addr = _alloc(count * ffi.sizeOf<ffi.Float>());
    if (addr == 0) return ffi.nullptr;
    return ffi.Pointer<ffi.Float>.fromAddress(addr);
  }

  void freeFloats(ffi.Pointer<ffi.Float> ptr) {
    if (ptr != ffi.nullptr) {
      _free(ptr.address);
    }
  }

  void pushFft(ffi.Pointer<ffi.Float> ptr, int len, bool mild) {
    if (ptr == ffi.nullptr || len <= 0) return;
    _pushFft(ptr, len, mild ? 1 : 0);
  }
}

class _NativeSpectrumConfig {
  const _NativeSpectrumConfig({
    required this.leftPx,
    required this.topPx,
    required this.widthPx,
    required this.heightPx,
    required this.dpr,
    required this.bgArgb,
    required this.glowArgb,
    required this.targetFps,
    required this.active,
    required this.mild,
    required this.parentWidthDp,
    required this.parentHeightDp,
    required this.bleedDp,
  });

  final int leftPx;
  final int topPx;
  final int widthPx;
  final int heightPx;
  final double dpr;
  final int bgArgb;
  final int glowArgb;
  final int targetFps;
  final bool active;
  final bool mild;
  final double parentWidthDp;
  final double parentHeightDp;
  final double bleedDp;

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is _NativeSpectrumConfig &&
        other.leftPx == leftPx &&
        other.topPx == topPx &&
        other.widthPx == widthPx &&
        other.heightPx == heightPx &&
        other.dpr == dpr &&
        other.bgArgb == bgArgb &&
        other.glowArgb == glowArgb &&
        other.targetFps == targetFps &&
        other.active == active &&
        other.mild == mild &&
        other.parentWidthDp == parentWidthDp &&
        other.parentHeightDp == parentHeightDp &&
        other.bleedDp == bleedDp;
  }

  @override
  int get hashCode => Object.hash(
        leftPx,
        topPx,
        widthPx,
        heightPx,
        dpr,
        bgArgb,
        glowArgb,
        targetFps,
        active,
        mild,
        parentWidthDp,
        parentHeightDp,
        bleedDp,
      );
}

class NativeSpectrumUnderlayController {
  NativeSpectrumUnderlayController._();

  static final NativeSpectrumUnderlayController instance =
      NativeSpectrumUnderlayController._();

  static const MethodChannel _channel = MethodChannel(
    'ci.not.rune/spectrum_underlay',
  );

  final ValueNotifier<bool> active = ValueNotifier<bool>(false);

  bool _fftMounted = false;
  bool _mainContentBehindChrome = false;
  bool _labMode = false;
  bool _showDisk = false;
  bool _pendingActiveSync = false;
  _NativeSpectrumConfig? _lastConfig;

  @visibleForTesting
  bool? debugIsAndroidOverride;

  bool get _isAndroid => debugIsAndroidOverride ?? Platform.isAndroid;

  bool get isSupported =>
      _isAndroid && (debugIsAndroidOverride != null || RuneSpectrumUnderlayFfi.tryOpen() != null);

  void setFftMounted(bool mounted) {
    if (_fftMounted == mounted) return;
    _fftMounted = mounted;
    _recomputeActive();
  }

  void updateChromeState({
    required bool mainContentBehindChrome,
    required bool labMode,
    required bool showDisk,
  }) {
    if (_mainContentBehindChrome == mainContentBehindChrome &&
        _labMode == labMode &&
        _showDisk == showDisk) {
      return;
    }
    _mainContentBehindChrome = mainContentBehindChrome;
    _labMode = labMode;
    _showDisk = showDisk;
    _recomputeActive();
  }

  void _recomputeActive() {
    final next = isSupported &&
        shouldUseNativeSpectrumUnderlay(
          isAndroid: _isAndroid,
          fftMounted: _fftMounted,
          mainContentBehindChrome: _mainContentBehindChrome,
          labMode: _labMode,
          showDisk: _showDisk,
        );
    if (active.value == next) return;

    final phase = SchedulerBinding.instance.schedulerPhase;
    if (phase == SchedulerPhase.persistentCallbacks ||
        phase == SchedulerPhase.midFrameMicrotasks) {
      if (!_pendingActiveSync) {
        _pendingActiveSync = true;
        SchedulerBinding.instance.addPostFrameCallback((_) {
          _pendingActiveSync = false;
          final resolved = isSupported &&
              shouldUseNativeSpectrumUnderlay(
                isAndroid: _isAndroid,
                fftMounted: _fftMounted,
                mainContentBehindChrome: _mainContentBehindChrome,
                labMode: _labMode,
                showDisk: _showDisk,
              );
          if (active.value != resolved) {
            active.value = resolved;
            if (!resolved) {
              _sendInactive();
            }
          }
        });
      }
      return;
    }

    active.value = next;
    if (!next) {
      _sendInactive();
    }
  }

  void _sendInactive() {
    final prev = _lastConfig;
    if (prev != null && !prev.active) return;
    final config = _NativeSpectrumConfig(
      leftPx: prev?.leftPx ?? 0,
      topPx: prev?.topPx ?? 0,
      widthPx: prev?.widthPx ?? 0,
      heightPx: prev?.heightPx ?? 0,
      dpr: prev?.dpr ?? 1.0,
      bgArgb: prev?.bgArgb ?? 0xFF000000,
      glowArgb: prev?.glowArgb ?? 0xFFFFFFFF,
      targetFps: prev?.targetFps ?? 60,
      active: false,
      mild: prev?.mild ?? false,
      parentWidthDp: prev?.parentWidthDp ?? 0.0,
      parentHeightDp: prev?.parentHeightDp ?? 80.0,
      bleedDp: prev?.bleedDp ?? 0.0,
    );
    _lastConfig = config;
    if (!_isAndroid) return;
    _channel.invokeMethod<bool>('configure', {
      'leftPx': config.leftPx,
      'topPx': config.topPx,
      'widthPx': config.widthPx,
      'heightPx': config.heightPx,
      'dpr': config.dpr,
      'bgArgb': config.bgArgb,
      'glowArgb': config.glowArgb,
      'targetFps': config.targetFps,
      'active': false,
      'mild': config.mild,
      'parentWidthDp': config.parentWidthDp,
      'parentHeightDp': config.parentHeightDp,
      'bleedDp': config.bleedDp,
    }).catchError((_) => false);
  }

  void configure({
    required int leftPx,
    required int topPx,
    required int widthPx,
    required int heightPx,
    required double dpr,
    required int bgArgb,
    required int glowArgb,
    required int targetFps,
    required bool active,
    required bool mild,
    required double parentWidthDp,
    required double parentHeightDp,
    double bleedDp = 0.0,
  }) {
    if (!_isAndroid) return;
    final config = _NativeSpectrumConfig(
      leftPx: leftPx,
      topPx: topPx,
      widthPx: widthPx,
      heightPx: heightPx,
      dpr: dpr,
      bgArgb: bgArgb,
      glowArgb: glowArgb,
      targetFps: targetFps,
      active: active,
      mild: mild,
      parentWidthDp: parentWidthDp,
      parentHeightDp: parentHeightDp,
      bleedDp: bleedDp,
    );
    if (_lastConfig == config) return;
    _lastConfig = config;
    _channel.invokeMethod<bool>('configure', {
      'leftPx': config.leftPx,
      'topPx': config.topPx,
      'widthPx': config.widthPx,
      'heightPx': config.heightPx,
      'dpr': config.dpr,
      'bgArgb': config.bgArgb,
      'glowArgb': config.glowArgb,
      'targetFps': config.targetFps,
      'active': config.active,
      'mild': config.mild,
      'parentWidthDp': config.parentWidthDp,
      'parentHeightDp': config.parentHeightDp,
      'bleedDp': config.bleedDp,
    }).catchError((_) => false);
  }

  @visibleForTesting
  void resetForTesting() {
    debugIsAndroidOverride = null;
    _fftMounted = false;
    _mainContentBehindChrome = false;
    _labMode = false;
    _showDisk = false;
    _pendingActiveSync = false;
    _lastConfig = null;
    active.value = false;
  }
}
