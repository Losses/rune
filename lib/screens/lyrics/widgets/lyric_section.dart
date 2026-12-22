import 'package:flutter/foundation.dart' show ValueListenable, visibleForTesting;
import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/responsive_providers.dart';

const fontWeight = FontWeight.w600;

class LyricSection extends StatefulWidget {
  final LyricContentLineSection section;
  final ValueListenable<double> interpolatedTime;
  final bool isActive;
  final bool isPassed;

  /// Optional precomputed font size hoisted from the parent [LyricLine] to
  /// avoid querying [ResponsiveProvider] for every word/section.
  final double? fontSize;

  /// Optional shared glow animation hoisted from the parent [LyricLine] to
  /// avoid allocating one [AnimationController] per word/section.
  final Animation<double>? glowAnimation;

  /// The section is the whole line: the lyrics are timed by line, not by word,
  /// so the line lights up at once instead of being swept, which would also
  /// sweep every wrapped row at the same time.
  final bool wholeLine;

  const LyricSection({
    super.key,
    required this.section,
    required this.interpolatedTime,
    required this.isActive,
    required this.isPassed,
    this.fontSize,
    this.glowAnimation,
    this.wholeLine = false,
  });

  /// Returns a cached unmodifiable glow shadow list for [blur], keeping the
  /// full `blurRadius: blur * 2.0` (`maxBlurRadius = 10.0`).
  @visibleForTesting
  static List<Shadow>? cachedShadowsForBlur(double blur) {
    final glowAlpha = (blur / 5.0).clamp(0.0, 1.0);
    if (glowAlpha <= 0.0) return null;
    if (blur * 4.0 != (blur * 4.0).roundToDouble()) {
      if (_LyricSectionState._lastTransientBlur == blur &&
          _LyricSectionState._lastTransientShadows != null) {
        return _LyricSectionState._lastTransientShadows;
      }
      final shadows = List<Shadow>.unmodifiable([
        Shadow(
          color: Colors.white.withValues(alpha: glowAlpha * 0.65),
          blurRadius: blur * 2.0,
        ),
      ]);
      _LyricSectionState._lastTransientBlur = blur;
      _LyricSectionState._lastTransientShadows = shadows;
      return shadows;
    }
    final cached = _LyricSectionState._shadowCache.remove(blur);
    if (cached != null) {
      _LyricSectionState._shadowCache[blur] = cached;
      return cached;
    }
    if (_LyricSectionState._shadowCache.length >=
        _LyricSectionState._maxShadowCacheEntries) {
      _LyricSectionState._shadowCache.remove(
        _LyricSectionState._shadowCache.keys.first,
      );
    }
    final shadows = List<Shadow>.unmodifiable([
      Shadow(
        color: Colors.white.withValues(alpha: glowAlpha * 0.65),
        blurRadius: blur * 2.0,
      ),
    ]);
    _LyricSectionState._shadowCache[blur] = shadows;
    return shadows;
  }

  @override
  State<LyricSection> createState() => _LyricSectionState();
}

enum _SectionSweepState { unstarted, partial, finished }

class _LyricSectionState extends State<LyricSection>
    with TickerProviderStateMixin {
  static final Map<double, List<Shadow>> _shadowCache = {};
  static const int _maxShadowCacheEntries = 32;
  static double? _lastTransientBlur;
  static List<Shadow>? _lastTransientShadows;

  static _SectionSweepState _sweepStateFor(double progress) {
    if (progress <= 0.0) return _SectionSweepState.unstarted;
    if (progress >= 1.0) return _SectionSweepState.finished;
    return _SectionSweepState.partial;
  }

  AnimationController? _blurAnimationController;
  Animation<double>? _blurAnimation;
  double _targetBlurValue = 0.0;

  // Holds the clamped 0.0..1.0 sweep progress so words before start (0.0) or
  // after finish (1.0) never notify or repaint when interpolatedTime ticks.
  late final ValueNotifier<double> _progressNotifier;
  late final _ProgressClipper _progressClipper = _ProgressClipper(
    _progressNotifier,
  );
  // Transitions at most twice per word lifetime (unstarted -> partial ->
  // finished) so idle/finished words avoid ClipRect + RepaintBoundary layers.
  late final ValueNotifier<_SectionSweepState> _sweepStateNotifier;
  ValueListenable<double>? _listeningToTime;

  double get _currentBlur => _blurAnimation?.value ?? 0.0;

  @override
  void initState() {
    super.initState();
    final initialProgress = calculateProgress(widget.interpolatedTime.value);
    _progressNotifier = ValueNotifier<double>(initialProgress);
    _sweepStateNotifier = ValueNotifier<_SectionSweepState>(
      _sweepStateFor(initialProgress),
    );
    _syncTimeListener();
  }

  @override
  didChangeDependencies() {
    super.didChangeDependencies();
    if (widget.glowAnimation == null && widget.isActive) {
      _updateActiveBlur(5.0);
    }
  }

  void _setProgress(double nextProgress) {
    _progressNotifier.value = nextProgress;
    final nextState = _sweepStateFor(nextProgress);
    if (_sweepStateNotifier.value != nextState) {
      _sweepStateNotifier.value = nextState;
    }
  }

  void _onInterpolatedTimeChanged() {
    _setProgress(calculateProgress(widget.interpolatedTime.value));
  }

  void _syncTimeListener() {
    final shouldListen = widget.isActive && !widget.wholeLine;
    final desired = shouldListen ? widget.interpolatedTime : null;
    if (_listeningToTime == desired) return;
    _listeningToTime?.removeListener(_onInterpolatedTimeChanged);
    _listeningToTime = desired;
    _listeningToTime?.addListener(_onInterpolatedTimeChanged);
  }

  void _syncProgress() {
    _setProgress(calculateProgress(widget.interpolatedTime.value));
  }

  AnimationController _ensureBlurAnimationController() {
    final existing = _blurAnimationController;
    if (existing != null) return existing;
    final controller = AnimationController(
      duration: const Duration(milliseconds: 500),
      vsync: this,
    );
    controller.addStatusListener(_handleBlurAnimationStatus);
    _blurAnimationController = controller;
    return controller;
  }

  void _handleBlurAnimationStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed &&
        !widget.isActive &&
        _targetBlurValue == 0.0 &&
        _blurAnimation != null) {
      if (!mounted) return;
      setState(() {
        _blurAnimation = null;
      });
    }
  }

  void _updateActiveBlur(double targetBlur) {
    if (targetBlur == _targetBlurValue) {
      return;
    }
    final currentBlur = _currentBlur;
    if (targetBlur == currentBlur) {
      // Avoid unnecessary animation updates
      return;
    }

    _targetBlurValue = targetBlur;
    final controller = _ensureBlurAnimationController();

    _blurAnimation = Tween<double>(
      begin: currentBlur,
      end: targetBlur,
    ).animate(controller);

    // Reset the animation controller to its initial state
    controller.reset();
    controller.forward(from: 0);
  }

  @override
  void didUpdateWidget(LyricSection oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (widget.glowAnimation == null && widget.isActive != oldWidget.isActive) {
      if (!widget.isActive) {
        _updateActiveBlur(0.0);
      } else {
        _updateActiveBlur(5.0);
      }
    }
    _syncTimeListener();
    _syncProgress();
  }

  @override
  void dispose() {
    _listeningToTime?.removeListener(_onInterpolatedTimeChanged);
    _listeningToTime = null;
    _progressNotifier.dispose();
    _sweepStateNotifier.dispose();
    _blurAnimationController?.removeStatusListener(_handleBlurAnimationStatus);
    _blurAnimationController?.dispose();
    super.dispose();
  }

  double calculateProgress(double currentTime) {
    if (widget.isPassed) return 1.0;
    if (!widget.isActive) return 0.0;
    if (widget.wholeLine) return 1.0;

    final section = widget.section;
    final duration = section.endTime - section.startTime;

    // A section without duration is fully lit as soon as it starts.
    if (duration <= 0) return currentTime >= section.startTime ? 1.0 : 0.0;

    return ((currentTime - section.startTime) / duration).clamp(0.0, 1.0);
  }

  Widget _buildSweepContent({
    required Widget baseText,
    required double fontSize,
    required double blur,
  }) {
    final showHighlight = widget.isActive || blur > 0.0;
    if (!showHighlight) {
      return baseText;
    }

    final shadows = LyricSection.cachedShadowsForBlur(blur);
    if (widget.wholeLine) {
      return Stack(
        children: [
          baseText,
          _ProgressHighlight(
            content: widget.section.content,
            clipper: _progressClipper,
            fontSize: fontSize,
            shadows: shadows,
          ),
        ],
      );
    }

    return ValueListenableBuilder<_SectionSweepState>(
      valueListenable: _sweepStateNotifier,
      child: baseText,
      builder: (context, sweepState, child) {
        return switch (sweepState) {
          _SectionSweepState.unstarted => child!,
          _SectionSweepState.partial => Stack(
            children: [
              child!,
              _ProgressHighlight(
                content: widget.section.content,
                clipper: _progressClipper,
                fontSize: fontSize,
                shadows: shadows,
              ),
            ],
          ),
          // Keep baseText beneath highlightText to preserve bit-identical
          // anti-aliased glyph edges (maxChannelDiff == 0 vs 25/255 without),
          // while still eliminating ClipRect and the per-word RepaintBoundary.
          _SectionSweepState.finished => Stack(
            children: [
              child!,
              _LyricText(
                content: widget.section.content,
                fontSize: fontSize,
                alpha: 255,
                shadows: shadows,
              ),
            ],
          ),
        };
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final fontSize =
        widget.fontSize ??
        (Provider.of<ResponsiveProvider>(context).smallerOrEqualTo(
              DeviceType.zune,
              false,
            )
            ? 24.0
            : 32.0);

    final baseText = _LyricText(
      content: widget.section.content,
      fontSize: fontSize,
      alpha: widget.isPassed ? 255 : 160,
    );

    final blurAnimation = widget.glowAnimation ?? _blurAnimation;
    if (blurAnimation == null ||
        blurAnimation is AlwaysStoppedAnimation<double>) {
      final blur = blurAnimation?.value ?? _currentBlur;
      return _buildSweepContent(
        baseText: baseText,
        fontSize: fontSize,
        blur: blur,
      );
    }

    // Hoist the static base text as `child` so blur animation ticks never
    // rebuild it, and drive sweep clipping via `_progressNotifier` so
    // `interpolatedTime` ticks never rebuild widgets at all.
    return AnimatedBuilder(
      animation: blurAnimation,
      child: baseText,
      builder: (context, child) {
        return _buildSweepContent(
          baseText: child!,
          fontSize: fontSize,
          blur: blurAnimation.value,
        );
      },
    );
  }
}

class _LyricText extends StatelessWidget {
  static final Map<(double, int), TextStyle> _staticStyleCache = {};
  static const int _maxStaticStyleCacheEntries = 16;

  static TextStyle _styleFor(
    double fontSize,
    int alpha,
    List<Shadow>? shadows,
  ) {
    if (shadows != null) {
      return TextStyle(
        fontSize: fontSize,
        fontWeight: fontWeight,
        color: Colors.white.withAlpha(alpha),
        shadows: shadows,
      );
    }
    final key = (fontSize, alpha);
    final cached = _staticStyleCache.remove(key);
    if (cached != null) {
      _staticStyleCache[key] = cached;
      return cached;
    }
    if (_staticStyleCache.length >= _maxStaticStyleCacheEntries) {
      _staticStyleCache.remove(_staticStyleCache.keys.first);
    }
    final style = TextStyle(
      fontSize: fontSize,
      fontWeight: fontWeight,
      color: Colors.white.withAlpha(alpha),
    );
    _staticStyleCache[key] = style;
    return style;
  }

  final String content;
  final double fontSize;
  final int alpha;
  final List<Shadow>? shadows;

  const _LyricText({
    required this.content,
    required this.fontSize,
    required this.alpha,
    this.shadows,
  });

  @override
  Widget build(BuildContext context) {
    return Text(
      content,
      style: _styleFor(fontSize, alpha, shadows),
    );
  }
}

class _ProgressClipper extends CustomClipper<Rect> {
  final ValueListenable<double> progress;

  _ProgressClipper(this.progress) : super(reclip: progress);

  @override
  Rect getClip(Size size) {
    return Rect.fromLTWH(0.0, 0.0, size.width * progress.value, size.height);
  }

  @override
  bool shouldReclip(_ProgressClipper oldClipper) {
    return oldClipper.progress != progress;
  }
}

class _ProgressHighlight extends StatelessWidget {
  final String content;
  final _ProgressClipper clipper;
  final double fontSize;
  final List<Shadow>? shadows;

  const _ProgressHighlight({
    required this.content,
    required this.clipper,
    required this.fontSize,
    this.shadows,
  });

  @override
  Widget build(BuildContext context) {
    return ClipRect(
      clipper: clipper,
      child: RepaintBoundary(
        child: _LyricText(
          content: content,
          fontSize: fontSize,
          alpha: 255,
          shadows: shadows,
        ),
      ),
    );
  }
}
