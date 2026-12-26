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
        other.parentHeightDp == parentHeightDp;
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
