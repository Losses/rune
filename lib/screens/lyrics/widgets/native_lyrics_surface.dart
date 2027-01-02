import 'dart:async';
import 'dart:ffi' as ffi;
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:clipboard/clipboard.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart'
    show
        TargetPlatform,
        ValueListenable,
        defaultTargetPlatform,
        kIsWeb,
        visibleForTesting;
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';
import 'package:scrollable_positioned_list/scrollable_positioned_list.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/status.dart';
import '../../../utils/api/seek_absolute.dart';
import '../../../utils/l10n.dart';
import '../../../utils/platform.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/capability_gate.dart';
import '../../../widgets/context_menu_wrapper.dart';
import 'lyric_line.dart';
import 'lyric_section.dart' as lyric_section;
import '../../../widgets/playback_controller/static_menu_flyout.dart';

/// Binary frame protocol constants matching `visualizer-gl/src/lyrics.rs`.
const int kLyricGlFrameVersion = 1;
const int kLyricGlHeaderBytes = 20;
const int kLyricGlLineBytes = 52;
const int kLyricGlWordBytes = 20;
const int kLyricGlMaxCachedLines = 24;
const int kLyricGlMaxWordsPerLine = 32;
const int kLyricGlFlagWholeLine = 1 << 0;
const double kLyricGlDefaultFadeFraction = 0.30;

/// Whether the surface lights [line] word by word. It can hold
/// [kLyricGlMaxWordsPerLine] of them, and lights a line with more as a whole.
@visibleForTesting
bool isWordTimedLyricGlLine(LyricContentLine line) =>
    line.sections.length > 1 && line.sections.length <= kLyricGlMaxWordsPerLine;

/// Prefetch buffer (in lines above and below the visible range).
const int _kPrefetchBufferLines = 3;

/// Vertical & horizontal padding matching `LyricLine`'s container.
const double _kLinePaddingVertical = 10.0;
const double _kLinePaddingHorizontal = 16.0;

/// Scalar transition duration matching `LyricLine`.
const int _kAnimDurationMicros = 500000;

/// Per-line layout and visual payload for [encodeLyricGlFrame].
@immutable
class LyricGlLinePayload {
  final int lineId;
  final double x;
  final double y;
  final double width;
  final double height;
  final double blurSigma;
  final double glowStrength;
  final double opacity;
  final double baseAlpha;
  final double highlightAlpha;
  final int flags;
  final int wordOffset;
  final int wordCount;

  const LyricGlLinePayload({
    required this.lineId,
    required this.x,
    required this.y,
    required this.width,
    required this.height,
    required this.blurSigma,
    required this.glowStrength,
    required this.opacity,
    required this.baseAlpha,
    required this.highlightAlpha,
    required this.flags,
    required this.wordOffset,
    required this.wordCount,
  });
}

/// Line-local physical pixel rectangle and sweep progress for one word.
@immutable
class LyricGlWordPayload {
  final double x;
  final double y;
  final double w;
  final double h;
  final double progress;

  const LyricGlWordPayload({
    required this.x,
    required this.y,
    required this.w,
    required this.h,
    required this.progress,
  });
}

/// Encodes a compact little-endian binary lyric frame packet matching
/// `visualizer-gl/src/lyrics.rs` byte-for-byte.
@visibleForTesting
Uint8List encodeLyricGlFrame({
  required double dpr,
  double fadeFraction = kLyricGlDefaultFadeFraction,
  required List<LyricGlLinePayload> lines,
  required List<LyricGlWordPayload> words,
}) {
  final totalBytes =
      kLyricGlHeaderBytes +
      lines.length * kLyricGlLineBytes +
      words.length * kLyricGlWordBytes;
  final bytes = Uint8List(totalBytes);
  final data = ByteData.sublistView(bytes);

  data.setUint32(0, kLyricGlFrameVersion, Endian.little);
  data.setFloat32(4, dpr, Endian.little);
  data.setFloat32(8, fadeFraction, Endian.little);
  data.setUint32(12, lines.length, Endian.little);
  data.setUint32(16, words.length, Endian.little);

  var off = kLyricGlHeaderBytes;
  for (final l in lines) {
    data.setUint32(off, l.lineId, Endian.little);
    data.setFloat32(off + 4, l.x, Endian.little);
    data.setFloat32(off + 8, l.y, Endian.little);
    data.setFloat32(off + 12, l.width, Endian.little);
    data.setFloat32(off + 16, l.height, Endian.little);
    data.setFloat32(off + 20, l.blurSigma, Endian.little);
    data.setFloat32(off + 24, l.glowStrength, Endian.little);
    data.setFloat32(off + 28, l.opacity, Endian.little);
    data.setFloat32(off + 32, l.baseAlpha, Endian.little);
    data.setFloat32(off + 36, l.highlightAlpha, Endian.little);
    data.setUint32(off + 40, l.flags, Endian.little);
    data.setUint32(off + 44, l.wordOffset, Endian.little);
    data.setUint32(off + 48, l.wordCount, Endian.little);
    off += kLyricGlLineBytes;
  }

  for (final w in words) {
    data.setFloat32(off, w.x, Endian.little);
    data.setFloat32(off + 4, w.y, Endian.little);
    data.setFloat32(off + 8, w.w, Endian.little);
    data.setFloat32(off + 12, w.h, Endian.little);
    data.setFloat32(off + 16, w.progress, Endian.little);
    off += kLyricGlWordBytes;
  }

  return bytes;
}

/// Computes the tight physical pixel width for a left-aligned lyric line
/// texture given its widest wrapped text run [maxRunWidth] in logical pixels.
@visibleForTesting
int computeTightLyricLinePhysWidth({
  required double maxRunWidth,
  required double maxWidth,
  required double dpr,
}) {
  final logicalWidth = (maxRunWidth + _kLinePaddingHorizontal * 2).clamp(
    2.0,
    maxWidth < 2.0 ? 2.0 : maxWidth,
  );
  return (logicalWidth * dpr).round().clamp(2, 8192);
}

/// Returns whether native OpenGL lyrics rendering is enabled by default on
/// the current platform.
bool get isNativeLyricsSupportedByPlatform =>
    defaultTargetPlatform == TargetPlatform.android && !kIsWeb;

class _ScalarAnim {
  double current;
  double start;
  double target;
  int startMicros;
  final bool eased;

  _ScalarAnim({
    required double initial,
    required this.eased,
  }) : current = initial,
       start = initial,
       target = initial,
       startMicros = 0;

  bool get isRunning => (current - target).abs() > 1e-4;

  void setTarget(double nextTarget, int nowMicros) {
    if ((nextTarget - target).abs() < 1e-4) return;
    start = current;
    target = nextTarget;
    startMicros = nowMicros;
  }

  void snapTo(double value) {
    current = value;
    start = value;
    target = value;
    startMicros = 0;
  }

  bool advance(int nowMicros) {
    if (!isRunning) return false;
    final rawT = ((nowMicros - startMicros) / _kAnimDurationMicros).clamp(
      0.0,
      1.0,
    );
    final t = eased ? Curves.easeInOut.transform(rawT) : rawT;
    current = start + (target - start) * t;
    if (rawT >= 1.0) {
      current = target;
      return false;
    }
    return true;
  }
}

class _LineAnimState {
  final _ScalarAnim blur;
  final _ScalarAnim glow;
  final _ScalarAnim opacity;

  _LineAnimState({
    required double initialBlur,
    required double initialGlow,
    required double initialOpacity,
  }) : blur = _ScalarAnim(initial: initialBlur, eased: true),
       glow = _ScalarAnim(initial: initialGlow, eased: false),
       opacity = _ScalarAnim(initial: initialOpacity, eased: true);

  bool get isAnimating =>
      blur.isRunning || glow.isRunning || opacity.isRunning;

  bool advance(int nowMicros) {
    final b = blur.advance(nowMicros);
    final g = glow.advance(nowMicros);
    final o = opacity.advance(nowMicros);
    return b || g || o;
  }
}

class _WordLayoutBox {
  final double x;
  final double y;
  final double w;
  final double h;

  const _WordLayoutBox(this.x, this.y, this.w, this.h);
}

class _LineLayoutMetrics {
  final String key;
  final double logicalHeight;
  final int physW;
  final int physH;
  final List<_WordLayoutBox> wordBoxesPhys;
  final List<TextPainter> painters;
  final List<Offset> painterOffsets;

  _LineLayoutMetrics({
    required this.key,
    required this.logicalHeight,
    required this.physW,
    required this.physH,
    required this.wordBoxesPhys,
    required this.painters,
    required this.painterOffsets,
  });

  void disposePainters() {
    for (final p in painters) {
      p.dispose();
    }
  }
}

class _UploadedLineEntry {
  final String key;
  final int physW;
  final int physH;
  final double logicalHeight;
  final List<_WordLayoutBox> wordBoxesPhys;

  const _UploadedLineEntry({
    required this.key,
    required this.physW,
    required this.physH,
    required this.logicalHeight,
    required this.wordBoxesPhys,
  });
}

/// Renders lyrics using the native OpenGL ES 3.0 texture renderer with a
/// transparent Flutter overlay that preserves scroll physics, hit-testing,
/// right-click copy menu, hover states, and accessibility semantics.
class NativeLyricsSurface extends StatefulWidget {
  final RuneGlTextureController controller;
  final int textureId;
  final List<LyricContentLine> lyrics;
  final int currentTimeMilliseconds;
  final Set<int> activeLinesSet;
  final ValueListenable<double> interpolatedTime;
  final double sectionFontSize;
  final RequestCapability seekCapability;
  final ItemScrollController itemScrollController;
  final ScrollOffsetController scrollOffsetController;
  final ItemPositionsListener itemPositionsListener;
  final bool plain;
  final double paddingSize;
  final int initialScrollIndex;
  final double initialAlignment;
  final double viewportWidth;
  final double viewportHeight;

  /// When `true`, [controller] and [textureId] are owned by an ancestor
  /// unified GL surface (e.g. `UnifiedCoverWallGlSurface`). In this mode,
  /// [NativeLyricsSurface] skips resizing the texture, omits its own
  /// [Texture] widget, and offsets lyric coordinates into [externalBackdropKey]'s
  /// coordinate space.
  final bool usesExternalController;

  /// Optional key attached to the ancestor unified GL surface's [Texture]
  /// used to offset lyric line coordinates into full-viewport space.
  final GlobalKey? externalBackdropKey;

  const NativeLyricsSurface({
    super.key,
    required this.controller,
    required this.textureId,
    required this.lyrics,
    required this.currentTimeMilliseconds,
    required this.activeLinesSet,
    required this.interpolatedTime,
    required this.sectionFontSize,
    required this.seekCapability,
    required this.itemScrollController,
    required this.scrollOffsetController,
    required this.itemPositionsListener,
    required this.plain,
    required this.paddingSize,
    required this.initialScrollIndex,
    required this.initialAlignment,
    required this.viewportWidth,
    required this.viewportHeight,
    this.usesExternalController = false,
    this.externalBackdropKey,
  });

  @override
  State<NativeLyricsSurface> createState() => _NativeLyricsSurfaceState();
}

class _NativeLyricsSurfaceState extends State<NativeLyricsSurface>
    with SingleTickerProviderStateMixin, WidgetsBindingObserver {
  late final Ticker _ticker = createTicker(_onTick);
  final Stopwatch _clock = Stopwatch()..start();

  /// Insertion-ordered map acting as an LRU cache (max [kLyricGlMaxCachedLines]).
  final Map<int, _UploadedLineEntry> _uploadedLines = {};
  final Set<int> _rasterizingLines = {};
  final Map<int, double> _measuredHeights = {};
  final Map<int, _LineAnimState> _lineAnims = {};
  final Map<int, String> _cachedLineKeys = {};
  final Map<int, String> _cachedFullText = {};
  final List<int> _visibleLineIndices = [];
  final List<double> _visibleLeadingEdges = [];

  int _rasterEpoch = 0;
  double _lastDpr = 0.0;
  double _lastMaxWidth = 0.0;
  double _lastFontSize = 0.0;
  int _lastPhysW = 0;
  int _lastPhysH = 0;
  int? _hoveredLineIndex;
  int? _contextMenuLineIndex;
  Uint8List? _lastSentPacket;
  int _lastSentLen = 0;
  Uint8List _encodeBuffer = Uint8List(0);
  ByteData _encodeByteData = ByteData(0);
  RuneGlAndroidLyricsFfi? _ffi;
  int? _ffiHandle;
  int _ffiBufAddr = 0;
  int _ffiBufCap = 0;
  Uint8List? _ffiBufView;
  ByteData? _ffiByteData;
  Offset? _cachedExternalOffset;
  int _externalOffsetLookups = 0;
  bool _hasActiveWordTimed = false;
  bool _dirty = true;
  bool _disposed = false;
  bool _frameInFlight = false;

  @visibleForTesting
  int get debugExternalOffsetLookups => _externalOffsetLookups;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    widget.itemPositionsListener.itemPositions.addListener(_onPositionsChanged);
    widget.interpolatedTime.addListener(_onInterpolatedTimeChanged);
    _recomputeHasActiveWordTimed();
    _updateLineAnimTargets(snap: true);
    _initDirectFfi();
    _scheduleFrame();
  }

  @override
  void didChangeMetrics() {
    _cachedExternalOffset = null;
    _dirty = true;
    _scheduleFrame();
  }

  void _recomputeHasActiveWordTimed() {
    var hasWordTimed = false;
    for (final lineIndex in widget.activeLinesSet) {
      if (lineIndex >= 0 &&
          lineIndex < widget.lyrics.length &&
          isWordTimedLyricGlLine(widget.lyrics[lineIndex])) {
        hasWordTimed = true;
        break;
      }
    }
    _hasActiveWordTimed = hasWordTimed;
  }

  void _initDirectFfi() {
    final ffiBridge = RuneGlAndroidLyricsFfi.tryOpen();
    if (ffiBridge == null) return;
    _ffi = ffiBridge;
    unawaited(
      widget.controller.getNativeHandle().then((handle) {
        if (_disposed || handle == null || handle == 0) return;
        _ffiHandle = handle;
      }),
    );
  }

  void _releaseFfiBuffer() {
    final ffiBridge = _ffi;
    if (ffiBridge != null && _ffiBufAddr != 0) {
      ffiBridge.freeBuffer(_ffiBufAddr);
    }
    _ffiBufAddr = 0;
    _ffiBufCap = 0;
    _ffiBufView = null;
    _ffiByteData = null;
  }

  Uint8List? _ensureFfiBuffer(int requiredBytes) {
    final ffiBridge = _ffi;
    if (ffiBridge == null) return null;
    if (_ffiBufAddr != 0 && _ffiBufCap >= requiredBytes && _ffiBufView != null) {
      return _ffiBufView;
    }
    _releaseFfiBuffer();
    final nextCap = requiredBytes < 4096 ? 4096 : requiredBytes * 2;
    final addr = ffiBridge.allocBuffer(nextCap);
    if (addr == 0) return null;
    _ffiBufAddr = addr;
    _ffiBufCap = nextCap;
    final view = ffi.Pointer<ffi.Uint8>.fromAddress(addr).asTypedList(nextCap);
    _ffiBufView = view;
    _ffiByteData = ByteData.sublistView(view);
    return view;
  }

  Uint8List _ensureEncodeBuffer(int requiredBytes) {
    if (_encodeBuffer.length >= requiredBytes) {
      return _encodeBuffer;
    }
    final nextCap = requiredBytes < 4096 ? 4096 : requiredBytes * 2;
    _encodeBuffer = Uint8List(nextCap);
    _encodeByteData = ByteData.sublistView(_encodeBuffer);
    return _encodeBuffer;
  }

  bool _packetMatchesLast(Uint8List buf, int len) {
    final last = _lastSentPacket;
    if (last == null || _lastSentLen != len) return false;
    for (var i = 0; i < len; i++) {
      if (last[i] != buf[i]) return false;
    }
    return true;
  }

  void _storeLastPacket(Uint8List buf, int len) {
    var last = _lastSentPacket;
    if (last == null || last.length < len) {
      last = Uint8List(len < 4096 ? 4096 : len * 2);
      _lastSentPacket = last;
    }
    last.setRange(0, len, buf, 0);
    _lastSentLen = len;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final changed =
        (_lastDpr != 0.0 && _lastDpr != dpr) ||
        (_lastMaxWidth != 0.0 && _lastMaxWidth != widget.viewportWidth) ||
        (_lastFontSize != 0.0 && _lastFontSize != widget.sectionFontSize);
    _lastDpr = dpr;
    _lastMaxWidth = widget.viewportWidth;
    _lastFontSize = widget.sectionFontSize;
    _cachedExternalOffset = null;
    _syncTextureSize(dpr);
    if (changed) {
      _resetRasterCache();
    }
    _scheduleVisibleRasterization();
    _scheduleFrame();
  }

  @override
  void didUpdateWidget(covariant NativeLyricsSurface oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (!identical(oldWidget.itemPositionsListener, widget.itemPositionsListener)) {
      oldWidget.itemPositionsListener.itemPositions.removeListener(
        _onPositionsChanged,
      );
      widget.itemPositionsListener.itemPositions.addListener(
        _onPositionsChanged,
      );
    }

    if (!identical(oldWidget.interpolatedTime, widget.interpolatedTime)) {
      oldWidget.interpolatedTime.removeListener(_onInterpolatedTimeChanged);
      widget.interpolatedTime.addListener(_onInterpolatedTimeChanged);
    }

    final lyricsChanged = !identical(oldWidget.lyrics, widget.lyrics);
    final layoutChanged =
        oldWidget.viewportWidth != widget.viewportWidth ||
        oldWidget.sectionFontSize != widget.sectionFontSize;
    final offsetChanged =
        oldWidget.usesExternalController != widget.usesExternalController ||
        oldWidget.externalBackdropKey != widget.externalBackdropKey ||
        oldWidget.viewportWidth != widget.viewportWidth ||
        oldWidget.viewportHeight != widget.viewportHeight;
    final dpr = MediaQuery.devicePixelRatioOf(context);

    if (offsetChanged) {
      _cachedExternalOffset = null;
    }

    _lastMaxWidth = widget.viewportWidth;
    _lastFontSize = widget.sectionFontSize;
    _lastDpr = dpr;
    _syncTextureSize(dpr);

    if (lyricsChanged || oldWidget.activeLinesSet != widget.activeLinesSet) {
      _recomputeHasActiveWordTimed();
    }

    if (lyricsChanged || layoutChanged) {
      _resetRasterCache();
      if (lyricsChanged) {
        _lineAnims.clear();
        _cachedFullText.clear();
        _hoveredLineIndex = null;
        _contextMenuLineIndex = null;
      }
      _updateLineAnimTargets(snap: lyricsChanged);
    } else if (oldWidget.currentTimeMilliseconds !=
            widget.currentTimeMilliseconds ||
        oldWidget.activeLinesSet != widget.activeLinesSet) {
      _updateLineAnimTargets(snap: false);
    }

    _scheduleVisibleRasterization();
    _scheduleFrame();
  }

  @override
  void dispose() {
    _disposed = true;
    _rasterEpoch++;
    WidgetsBinding.instance.removeObserver(this);
    widget.itemPositionsListener.itemPositions.removeListener(
      _onPositionsChanged,
    );
    widget.interpolatedTime.removeListener(_onInterpolatedTimeChanged);
    _ticker.stop();
    _ticker.dispose();
    _clock.stop();
    _uploadedLines.clear();
    _rasterizingLines.clear();
    _measuredHeights.clear();
    _lineAnims.clear();
    _cachedLineKeys.clear();
    _cachedFullText.clear();
    _visibleLineIndices.clear();
    _visibleLeadingEdges.clear();
    _lastSentPacket = null;
    _lastSentLen = 0;
    _releaseFfiBuffer();
    super.dispose();
  }

  void _syncTextureSize(double dpr) {
    if (widget.usesExternalController) {
      return;
    }
    final physW = clampRuneGlDimension((widget.viewportWidth * dpr).round());
    final physH = clampRuneGlDimension((widget.viewportHeight * dpr).round());
    if (physW != _lastPhysW || physH != _lastPhysH) {
      _lastPhysW = physW;
      _lastPhysH = physH;
      unawaited(widget.controller.resize(physW, physH));
      _dirty = true;
    }
  }

  /// Resolves the logical offset of this surface's top-left corner inside
  /// [externalBackdropKey]'s coordinate space so lyrics align 1:1 with the
  /// transparent Flutter overlay inside a shared full-screen GL surface.
  Offset _computeExternalOffset() {
    final cached = _cachedExternalOffset;
    if (cached != null) return cached;
    final backdropKey = widget.externalBackdropKey;
    if (backdropKey == null || !mounted) return Offset.zero;
    final selfObject = context.findRenderObject();
    final backdropObject = backdropKey.currentContext?.findRenderObject();
    if (selfObject is! RenderBox ||
        backdropObject is! RenderBox ||
        !selfObject.attached ||
        !backdropObject.attached ||
        !selfObject.hasSize ||
        !backdropObject.hasSize) {
      return Offset.zero;
    }
    _externalOffsetLookups++;
    final offset = selfObject.localToGlobal(
      Offset.zero,
      ancestor: backdropObject,
    );
    _cachedExternalOffset = offset;
    return offset;
  }

  void _resetRasterCache() {
    _rasterEpoch++;
    _uploadedLines.clear();
    _rasterizingLines.clear();
    _measuredHeights.clear();
    _cachedLineKeys.clear();
    _lastSentPacket = null;
    _lastSentLen = 0;
    _dirty = true;
    unawaited(widget.controller.clearLyricLines());
  }

  void _onPositionsChanged() {
    if (_disposed) return;
    _scheduleVisibleRasterization();
    _dirty = true;
    _scheduleFrame();
  }

  void _onInterpolatedTimeChanged() {
    if (_disposed || !_hasActiveWordTimed) return;
    _dirty = true;
    _scheduleFrame();
  }

  void _scheduleFrame() {
    if (_disposed || !_dirty) return;
    if (!_ticker.isActive) {
      unawaited(_ticker.start());
    }
  }

  void _setHoveredLine(int? index) {
    if (_hoveredLineIndex == index) return;
    _hoveredLineIndex = index;
    _updateLineAnimTargets(snap: false);
    _scheduleFrame();
  }

  void _setContextMenuLine(int? index) {
    if (_contextMenuLineIndex == index) return;
    _contextMenuLineIndex = index;
    _updateLineAnimTargets(snap: false);
    _scheduleFrame();
  }

  void _updateLineAnimTargets({required bool snap}) {
    final nowMicros = _clock.elapsedMicroseconds;
    final cT = widget.currentTimeMilliseconds;

    for (var i = 0; i < widget.lyrics.length; i++) {
      final line = widget.lyrics[i];
      final isActive = widget.activeLinesSet.contains(i);
      final isPassed = line.endTime <= cT;
      final isEmphasized = _hoveredLineIndex == i || _contextMenuLineIndex == i;
      final sT = line.sections.isEmpty ? 0 : line.sections.first.startTime;
      final eT = line.sections.isEmpty ? sT : line.sections.last.endTime;

      final targetBlur = isEmphasized
          ? 0.0
          : LyricLine.calculateTargetBlur(
              isActive: isActive,
              isPassed: isPassed,
              startTime: sT,
              endTime: eT,
              currentTimeMilliseconds: cT,
            );
      final targetGlow = isActive ? 5.0 : 0.0;
      final targetOpacity = isEmphasized ? 0.9 : 1.0;

      final existing = _lineAnims[i];
      if (existing == null || snap) {
        _lineAnims[i] = _LineAnimState(
          initialBlur: targetBlur,
          initialGlow: targetGlow,
          initialOpacity: targetOpacity,
        );
      } else {
        existing.blur.setTarget(targetBlur, nowMicros);
        existing.glow.setTarget(targetGlow, nowMicros);
        existing.opacity.setTarget(targetOpacity, nowMicros);
      }
    }
    _dirty = true;
  }

  String _fullTextForLine(int lineIndex) {
    final cached = _cachedFullText[lineIndex];
    if (cached != null) return cached;
    final text = widget.lyrics[lineIndex].sections
        .map((s) => s.content)
        .join();
    _cachedFullText[lineIndex] = text;
    return text;
  }

  String _lineKey(int lineIndex, double maxWidth, double fontSize, double dpr) {
    final cached = _cachedLineKeys[lineIndex];
    if (cached != null) return cached;
    final sig = _fullTextForLine(lineIndex);
    final key =
        '$lineIndex|$sig|${fontSize.toStringAsFixed(1)}|${maxWidth.toStringAsFixed(1)}|${dpr.toStringAsFixed(2)}';
    _cachedLineKeys[lineIndex] = key;
    return key;
  }

  double _estimateLineHeight(int lineIndex) {
    final measured = _measuredHeights[lineIndex];
    if (measured != null) return measured;
    return widget.sectionFontSize * 1.35 + _kLinePaddingVertical * 2;
  }

  void _scheduleVisibleRasterization() {
    if (_disposed || widget.lyrics.isEmpty) return;
    final dpr = _lastDpr > 0 ? _lastDpr : 1.0;
    final maxWidth = _lastMaxWidth > 0 ? _lastMaxWidth : widget.viewportWidth;
    if (maxWidth <= 0) return;

    final positions = widget.itemPositionsListener.itemPositions.value;
    int minLine;
    int maxLine;
    if (positions.isEmpty) {
      minLine = (widget.initialScrollIndex - 1 - _kPrefetchBufferLines).clamp(
        0,
        widget.lyrics.length - 1,
      );
      maxLine = (widget.initialScrollIndex - 1 + _kPrefetchBufferLines).clamp(
        0,
        widget.lyrics.length - 1,
      );
    } else {
      var lo = widget.lyrics.length - 1;
      var hi = 0;
      for (final p in positions) {
        final lineIdx = p.index - 1;
        if (lineIdx < 0 || lineIdx >= widget.lyrics.length) continue;
        if (lineIdx < lo) lo = lineIdx;
        if (lineIdx > hi) hi = lineIdx;
      }
      if (lo > hi) return;
      minLine = (lo - _kPrefetchBufferLines).clamp(0, widget.lyrics.length - 1);
      maxLine = (hi + _kPrefetchBufferLines).clamp(0, widget.lyrics.length - 1);
    }

    final textDirection = Directionality.of(context);
    for (var i = minLine; i <= maxLine; i++) {
      final key = _lineKey(i, maxWidth, widget.sectionFontSize, dpr);
      final cached = _uploadedLines[i];
      if (cached != null && cached.key == key) {
        // Touch LRU entry.
        _uploadedLines.remove(i);
        _uploadedLines[i] = cached;
        continue;
      }
      if (_rasterizingLines.contains(i)) continue;
      _rasterizingLines.add(i);
      unawaited(
        _rasterizeAndUploadLine(
          epoch: _rasterEpoch,
          lineIndex: i,
          key: key,
          maxWidth: maxWidth,
          fontSize: widget.sectionFontSize,
          dpr: dpr,
          textDirection: textDirection,
        ),
      );
    }
  }

  _LineLayoutMetrics _layoutLine(
    LyricContentLine line,
    String key,
    double maxWidth,
    double fontSize,
    double dpr,
    TextDirection textDirection,
  ) {
    final contentMaxWidth = (maxWidth - _kLinePaddingHorizontal * 2).clamp(
      1.0,
      double.infinity,
    );
    final style = TextStyle(
      fontSize: fontSize,
      fontWeight: lyric_section.fontWeight,
      color: Colors.white,
    );

    final painters = <TextPainter>[];
    final offsets = <Offset>[];
    final wordBoxesPhys = <_WordLayoutBox>[];

    double runX = 0.0;
    double runY = 0.0;
    double runHeight = 0.0;
    double maxRunWidth = 0.0;

    for (final section in line.sections) {
      final tp = TextPainter(
        text: TextSpan(text: section.content, style: style),
        textDirection: textDirection,
      )..layout(maxWidth: contentMaxWidth);

      if (runX > 0.0 && runX + tp.width > contentMaxWidth) {
        if (runX > maxRunWidth) {
          maxRunWidth = runX;
        }
        runY += runHeight;
        runX = 0.0;
        runHeight = 0.0;
      }

      final offset = Offset(
        _kLinePaddingHorizontal + runX,
        _kLinePaddingVertical + runY,
      );
      painters.add(tp);
      offsets.add(offset);
      wordBoxesPhys.add(
        _WordLayoutBox(
          offset.dx * dpr,
          offset.dy * dpr,
          tp.width * dpr,
          tp.height * dpr,
        ),
      );

      runX += tp.width;
      if (runX > maxRunWidth) {
        maxRunWidth = runX;
      }
      if (tp.height > runHeight) {
        runHeight = tp.height;
      }
    }

    final totalContentHeight = runY + runHeight;
    final logicalHeight = totalContentHeight + _kLinePaddingVertical * 2;
    final physW = computeTightLyricLinePhysWidth(
      maxRunWidth: maxRunWidth,
      maxWidth: maxWidth,
      dpr: dpr,
    );
    final physH = (logicalHeight * dpr).round().clamp(2, 8192);

    return _LineLayoutMetrics(
      key: key,
      logicalHeight: logicalHeight,
      physW: physW,
      physH: physH,
      wordBoxesPhys: wordBoxesPhys,
      painters: painters,
      painterOffsets: offsets,
    );
  }

  Future<void> _rasterizeAndUploadLine({
    required int epoch,
    required int lineIndex,
    required String key,
    required double maxWidth,
    required double fontSize,
    required double dpr,
    required TextDirection textDirection,
  }) async {
    _LineLayoutMetrics? metrics;
    ui.Image? image;
    try {
      if (_disposed || epoch != _rasterEpoch) return;
      final line = widget.lyrics[lineIndex];
      metrics = _layoutLine(line, key, maxWidth, fontSize, dpr, textDirection);

      final recorder = ui.PictureRecorder();
      final canvas = Canvas(
        recorder,
        Rect.fromLTWH(0, 0, metrics.physW.toDouble(), metrics.physH.toDouble()),
      );
      canvas.scale(dpr, dpr);
      for (var i = 0; i < metrics.painters.length; i++) {
        metrics.painters[i].paint(canvas, metrics.painterOffsets[i]);
      }

      final picture = recorder.endRecording();
      try {
        image = await picture.toImage(metrics.physW, metrics.physH);
      } finally {
        picture.dispose();
      }
      if (_disposed || epoch != _rasterEpoch) return;

      final byteData = await image.toByteData(
        format: ui.ImageByteFormat.rawRgba,
      );
      if (byteData == null || _disposed || epoch != _rasterEpoch) return;

      final rgba = byteData.buffer.asUint8List(
        byteData.offsetInBytes,
        byteData.lengthInBytes,
      );
      final ok = await widget.controller.uploadLyricLine(
        lineId: lineIndex,
        width: metrics.physW,
        height: metrics.physH,
        rgba: rgba,
      );
      if (!ok || _disposed || epoch != _rasterEpoch) return;

      final prevHeight = _measuredHeights[lineIndex];
      _measuredHeights[lineIndex] = metrics.logicalHeight;

      // LRU insert/update.
      _uploadedLines.remove(lineIndex);
      _uploadedLines[lineIndex] = _UploadedLineEntry(
        key: key,
        physW: metrics.physW,
        physH: metrics.physH,
        logicalHeight: metrics.logicalHeight,
        wordBoxesPhys: metrics.wordBoxesPhys,
      );
      while (_uploadedLines.length > kLyricGlMaxCachedLines) {
        final oldestId = _uploadedLines.keys.first;
        _uploadedLines.remove(oldestId);
        unawaited(widget.controller.removeLyricLine(oldestId));
      }

      // Trigger one layout pass only if the exact measured height differs
      // noticeably from the initial estimate.
      if (prevHeight == null ||
          (prevHeight - metrics.logicalHeight).abs() > 0.5) {
        if (mounted) {
          setState(() {});
        }
      }

      _dirty = true;
      _scheduleFrame();
    } finally {
      image?.dispose();
      metrics?.disposePainters();
      if (epoch == _rasterEpoch) {
        _rasterizingLines.remove(lineIndex);
      }
    }
  }

  void _onTick(Duration _) {
    if (_disposed) {
      _ticker.stop();
      return;
    }

    final nowMicros = _clock.elapsedMicroseconds;
    final dpr = _lastDpr > 0 ? _lastDpr : 1.0;
    final viewportHeight = widget.viewportHeight;
    final externalOffset = widget.usesExternalController
        ? _computeExternalOffset()
        : Offset.zero;
    final offsetXPhys = externalOffset.dx * dpr;
    final offsetYPhys = externalOffset.dy * dpr;
    final cT = widget.currentTimeMilliseconds;
    final interpT = widget.interpolatedTime.value;
    final positions = widget.itemPositionsListener.itemPositions.value;

    var anyAnimating = false;
    var wordCount = 0;
    final visibleLineIndices = _visibleLineIndices..clear();
    final visibleLeadingEdges = _visibleLeadingEdges..clear();

    for (final pos in positions) {
      final lineIndex = pos.index - 1;
      if (lineIndex < 0 || lineIndex >= widget.lyrics.length) continue;

      final uploaded = _uploadedLines[lineIndex];
      if (uploaded == null) continue;

      final anim = _lineAnims[lineIndex];
      if (anim != null && anim.advance(nowMicros)) {
        anyAnimating = true;
      }

      visibleLineIndices.add(lineIndex);
      visibleLeadingEdges.add(pos.itemLeadingEdge);
      final line = widget.lyrics[lineIndex];
      if (isWordTimedLyricGlLine(line)) {
        wordCount += math.min(
          line.sections.length,
          uploaded.wordBoxesPhys.length,
        );
      }
    }

    final lineCount = visibleLineIndices.length;
    final totalBytes =
        kLyricGlHeaderBytes +
        lineCount * kLyricGlLineBytes +
        wordCount * kLyricGlWordBytes;

    final ffiBridge = _ffi;
    final ffiHandle = _ffiHandle;
    final useFfi =
        ffiBridge != null &&
        ffiHandle != null &&
        !widget.controller.isDisposed;
    final targetBuf = useFfi
        ? (_ensureFfiBuffer(totalBytes) ?? _ensureEncodeBuffer(totalBytes))
        : _ensureEncodeBuffer(totalBytes);
    final usingFfiBuf = useFfi && identical(targetBuf, _ffiBufView);

    final data = usingFfiBuf ? _ffiByteData! : _encodeByteData;
    data.setUint32(0, kLyricGlFrameVersion, Endian.little);
    data.setFloat32(4, dpr, Endian.little);
    data.setFloat32(8, kLyricGlDefaultFadeFraction, Endian.little);
    data.setUint32(12, lineCount, Endian.little);
    data.setUint32(16, wordCount, Endian.little);

    var lineOff = kLyricGlHeaderBytes;
    var wordOff = kLyricGlHeaderBytes + lineCount * kLyricGlLineBytes;
    var wordIndex = 0;

    for (var i = 0; i < lineCount; i++) {
      final lineIndex = visibleLineIndices[i];
      final leadingEdge = visibleLeadingEdges[i];
      final uploaded = _uploadedLines[lineIndex]!;

      final line = widget.lyrics[lineIndex];
      final anim = _lineAnims[lineIndex];
      final isActive = widget.activeLinesSet.contains(lineIndex);
      final isPassed = line.endTime <= cT;
      final wholeLine = !isWordTimedLyricGlLine(line);

      final blurSigma = anim?.blur.current ?? 0.0;
      final glowStrength = anim?.glow.current ?? (isActive ? 5.0 : 0.0);
      final opacity = anim?.opacity.current ?? 1.0;

      final double baseAlpha;
      final double highlightAlpha;
      if (isPassed) {
        baseAlpha = 1.0;
        highlightAlpha = 1.0;
      } else if (isActive) {
        baseAlpha = 160.0 / 255.0;
        highlightAlpha = 1.0;
      } else {
        baseAlpha = 160.0 / 255.0;
        highlightAlpha = 160.0 / 255.0;
      }

      final yPhys = offsetYPhys + leadingEdge * viewportHeight * dpr;
      final lineWordOffset = wordIndex;
      var lineWordCount = 0;

      if (!wholeLine) {
        final maxWords = math.min(
          line.sections.length,
          uploaded.wordBoxesPhys.length,
        );
        for (var w = 0; w < maxWords; w++) {
          final section = line.sections[w];
          final box = uploaded.wordBoxesPhys[w];
          final double progress;
          if (isPassed) {
            progress = 1.0;
          } else if (!isActive) {
            progress = 0.0;
          } else {
            final duration = section.endTime - section.startTime;
            if (duration <= 0) {
              progress = interpT >= section.startTime ? 1.0 : 0.0;
            } else {
              progress = ((interpT - section.startTime) / duration).clamp(
                0.0,
                1.0,
              );
            }
          }
          data.setFloat32(wordOff, box.x, Endian.little);
          data.setFloat32(wordOff + 4, box.y, Endian.little);
          data.setFloat32(wordOff + 8, box.w, Endian.little);
          data.setFloat32(wordOff + 12, box.h, Endian.little);
          data.setFloat32(wordOff + 16, progress, Endian.little);
          wordOff += kLyricGlWordBytes;
          wordIndex++;
          lineWordCount++;
        }
      }

      data.setUint32(lineOff, lineIndex, Endian.little);
      data.setFloat32(lineOff + 4, offsetXPhys, Endian.little);
      data.setFloat32(lineOff + 8, yPhys, Endian.little);
      data.setFloat32(lineOff + 12, uploaded.physW.toDouble(), Endian.little);
      data.setFloat32(lineOff + 16, uploaded.physH.toDouble(), Endian.little);
      data.setFloat32(lineOff + 20, blurSigma, Endian.little);
      data.setFloat32(lineOff + 24, glowStrength, Endian.little);
      data.setFloat32(lineOff + 28, opacity, Endian.little);
      data.setFloat32(lineOff + 32, baseAlpha, Endian.little);
      data.setFloat32(lineOff + 36, highlightAlpha, Endian.little);
      data.setUint32(
        lineOff + 40,
        wholeLine ? kLyricGlFlagWholeLine : 0,
        Endian.little,
      );
      data.setUint32(lineOff + 44, lineWordOffset, Endian.little);
      data.setUint32(lineOff + 48, lineWordCount, Endian.little);
      lineOff += kLyricGlLineBytes;
    }

    if (!_packetMatchesLast(targetBuf, totalBytes)) {
      if (usingFfiBuf) {
        final ok = ffiBridge.setFrame(
          ffiHandle,
          ffi.Pointer<ffi.Uint8>.fromAddress(_ffiBufAddr),
          totalBytes,
        );
        if (ok) {
          _storeLastPacket(targetBuf, totalBytes);
        }
      } else if (!_frameInFlight) {
        _storeLastPacket(targetBuf, totalBytes);
        final packetCopy = Uint8List.fromList(
          Uint8List.sublistView(targetBuf, 0, totalBytes),
        );
        _frameInFlight = true;
        unawaited(
          widget.controller
              .setLyricFrame(packetCopy)
              .whenComplete(() {
                _frameInFlight = false;
              }),
        );
      }
    }

    _dirty = false;
    if (!anyAnimating) {
      _ticker.stop();
    }
  }

  @override
  Widget build(BuildContext context) {
    final overlayList = ScrollConfiguration(
      behavior: ScrollConfiguration.of(context).copyWith(scrollbars: false),
      child: ScrollablePositionedList.builder(
        physics: widget.plain ? null : const NeverScrollableScrollPhysics(),
        itemScrollController: widget.itemScrollController,
        itemPositionsListener: widget.itemPositionsListener,
        scrollOffsetController: widget.scrollOffsetController,
        initialScrollIndex: widget.initialScrollIndex,
        initialAlignment: widget.initialAlignment,
        itemCount: widget.lyrics.length + 2,
        itemBuilder: (context, index) {
          if (index == 0 || index == widget.lyrics.length + 1) {
            return SizedBox(height: widget.paddingSize);
          }

          final actualIndex = index - 1;
          final line = widget.lyrics[actualIndex];
          final isActive = widget.activeLinesSet.contains(actualIndex);
          final height = _estimateLineHeight(actualIndex);

          return _TransparentLyricOverlayItem(
            key: ValueKey(actualIndex),
            lineIndex: actualIndex,
            line: line,
            fullText: _fullTextForLine(actualIndex),
            height: height,
            isActive: isActive,
            seekCapability: widget.seekCapability,
            onHoverChanged: (hovered) =>
                _setHoveredLine(hovered ? actualIndex : null),
            onContextMenuChanged: (open) =>
                _setContextMenuLine(open ? actualIndex : null),
          );
        },
      ),
    );

    final wrappedList = widget.plain
        ? CallbackShortcuts(
            bindings: {
              const SingleActivator(LogicalKeyboardKey.end): () =>
                  widget.itemScrollController.jumpTo(
                    index: widget.lyrics.length,
                    alignment: 0.5,
                  ),
            },
            child: Actions(
              actions: {
                ScrollIntent: CallbackAction<ScrollIntent>(
                  onInvoke: (intent) {
                    final scrollContext = widget
                        .itemScrollController
                        .scrollController
                        ?.position
                        .context
                        .notificationContext;
                    if (scrollContext != null) {
                      ScrollAction().invoke(intent, scrollContext);
                    }
                    return null;
                  },
                ),
              },
              child: Focus(child: overlayList),
            ),
          )
        : overlayList;

    if (widget.usesExternalController) {
      return wrappedList;
    }

    return Stack(
      children: [
        Positioned.fill(
          child: IgnorePointer(
            child: Texture(textureId: widget.textureId),
          ),
        ),
        Positioned.fill(child: wrappedList),
      ],
    );
  }
}

class _TransparentLyricOverlayItem extends StatefulWidget {
  final int lineIndex;
  final LyricContentLine line;
  final String fullText;
  final double height;
  final bool isActive;
  final RequestCapability seekCapability;
  final ValueChanged<bool> onHoverChanged;
  final ValueChanged<bool> onContextMenuChanged;

  const _TransparentLyricOverlayItem({
    super.key,
    required this.lineIndex,
    required this.line,
    required this.fullText,
    required this.height,
    required this.isActive,
    required this.seekCapability,
    required this.onHoverChanged,
    required this.onContextMenuChanged,
  });

  @override
  State<_TransparentLyricOverlayItem> createState() =>
      _TransparentLyricOverlayItemState();
}

class _TransparentLyricOverlayItemState
    extends State<_TransparentLyricOverlayItem> {
  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    _contextController.controller.addListener(_handleMenuChange);
  }

  void _handleMenuChange() {
    widget.onContextMenuChanged(_contextController.isOpen);
  }

  @override
  void dispose() {
    _contextController.controller.removeListener(_handleMenuChange);
    _contextController.dispose();
    super.dispose();
  }

  void _openContextMenu(Offset localPosition) {
    if (!context.mounted) return;
    final targetContext = _contextAttachKey.currentContext;
    if (targetContext == null) return;
    final box = targetContext.findRenderObject() as RenderBox;
    final position = box.localToGlobal(
      localPosition,
      ancestor: Navigator.of(context).context.findRenderObject(),
    );
    final s = S.of(context);
    final text = widget.fullText;

    _contextController.showFlyout(
      position: position,
      builder: (_) {
        return StaticMenuFlyout(
          items: [
            MenuFlyoutItem(
              leading: const Icon(Symbols.content_copy),
              text: Text(s.copy),
              onPressed: () {
                FlutterClipboard.copy(text);
              },
            ),
          ],
        );
      },
    );
  }

  void _handleSeek() {
    if (widget.line.sections.isEmpty) return;
    final startTime = widget.line.sections.first.startTime;
    seekAbsolute(
      startTime / 1000,
      context.read<PlaybackStatusProvider?>()?.playbackStatus,
    );
  }

  void _handleSemanticLongPress() {
    if (!context.mounted) return;
    final targetContext = _contextAttachKey.currentContext;
    if (targetContext == null) return;
    final box = targetContext.findRenderObject() as RenderBox;
    _openContextMenu(Offset(box.size.width / 2, box.size.height / 2));
  }

  void _handleHoverEnter(PointerEnterEvent _) => widget.onHoverChanged(true);

  void _handleHoverExit(PointerExitEvent _) => widget.onHoverChanged(false);

  void _handleMiddleClick(Offset _) {}

  @override
  Widget build(BuildContext context) {
    final fullText = widget.fullText;
    final canSeek = widget.seekCapability is RequestCapabilityAvailable;
    final disabledCapability =
        widget.seekCapability is RequestCapabilityDisabled
        ? widget.seekCapability as RequestCapabilityDisabled
        : null;
    final disabledTooltip = disabledCapability != null
        ? capabilityReasonText(context, disabledCapability.reason)
        : null;

    final interactiveChild = MouseRegion(
      onEnter: _handleHoverEnter,
      onExit: _handleHoverExit,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: canSeek ? _handleSeek : null,
        child: ContextMenuWrapper(
          onContextMenu: _openContextMenu,
          onMiddleClick: _handleMiddleClick,
          contextAttachKey: _contextAttachKey,
          contextController: _contextController,
          child: SizedBox(
            width: double.infinity,
            height: widget.height,
          ),
        ),
      ),
    );

    return Semantics(
      container: true,
      excludeSemantics: true,
      label: fullText,
      tooltip: disabledTooltip,
      selected: widget.isActive,
      button: canSeek,
      onTap: canSeek ? _handleSeek : null,
      onLongPress: isDesktop ? null : _handleSemanticLongPress,
      child: disabledTooltip != null
          ? Tooltip(
              message: disabledTooltip,
              excludeFromSemantics: true,
              child: interactiveChild,
            )
          : interactiveChild,
    );
  }
}
