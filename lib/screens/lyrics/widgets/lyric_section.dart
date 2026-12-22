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
    this.wholeLine = false,
  });

  /// Returns a cached unmodifiable glow shadow list for [blur], keeping the
  /// full `blurRadius: blur * 2.0` (`maxBlurRadius = 10.0`).
  @visibleForTesting
  static List<Shadow>? cachedShadowsForBlur(double blur) {
    final glowAlpha = (blur / 5.0).clamp(0.0, 1.0);
    if (glowAlpha <= 0.0) return null;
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

class _LyricSectionState extends State<LyricSection>
    with TickerProviderStateMixin {
  static final Map<double, List<Shadow>> _shadowCache = {};
  static const int _maxShadowCacheEntries = 32;

  AnimationController? _blurAnimationController;
  Animation<double>? _blurAnimation;
  double _targetBlurValue = 0.0;

  Listenable? _mergedListenable;
  Animation<double>? _cachedBlurAnimation;
  bool? _cachedIsActive;
  bool? _cachedWholeLine;
  ValueListenable<double>? _cachedInterpolatedTime;

  Listenable? _getMergedListenable() {
    final includeTime = widget.isActive && !widget.wholeLine;
    final expectedTime = includeTime ? widget.interpolatedTime : null;
    if (_cachedBlurAnimation == _blurAnimation &&
        _cachedIsActive == widget.isActive &&
        _cachedWholeLine == widget.wholeLine &&
        _cachedInterpolatedTime == expectedTime) {
      return _mergedListenable;
    }
    _cachedBlurAnimation = _blurAnimation;
    _cachedIsActive = widget.isActive;
    _cachedWholeLine = widget.wholeLine;
    _cachedInterpolatedTime = expectedTime;

    final blurAnimation = _blurAnimation;
    if (blurAnimation != null && expectedTime != null) {
      _mergedListenable = Listenable.merge([blurAnimation, expectedTime]);
    } else {
      _mergedListenable = blurAnimation ?? expectedTime;
    }
    return _mergedListenable;
  }

  double get _currentBlur => _blurAnimation?.value ?? 0.0;

  @override
  didChangeDependencies() {
    super.didChangeDependencies();
    if (widget.isActive) {
      _updateActiveBlur(5.0);
    }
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

    if (widget.isActive != oldWidget.isActive) {
      if (!widget.isActive) {
        _updateActiveBlur(0.0);
      } else {
        _updateActiveBlur(5.0);
      }
    }
  }

  @override
  void dispose() {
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

    // Only the active section follows the interpolated time; the others
    // never repaint with it.
    final animation = _getMergedListenable();
    if (animation == null) {
      return _LyricContent(
        section: widget.section,
        progress: calculateProgress(widget.interpolatedTime.value),
        isActive: widget.isActive,
        isPassed: widget.isPassed,
        blur: _currentBlur,
        fontSize: fontSize,
      );
    }

    return AnimatedBuilder(
      animation: animation,
      builder: (context, child) {
        return _LyricContent(
          section: widget.section,
          progress: calculateProgress(widget.interpolatedTime.value),
          isActive: widget.isActive,
          isPassed: widget.isPassed,
          blur: _currentBlur,
          fontSize: fontSize,
        );
      },
    );
  }
}

class _LyricContent extends StatelessWidget {
  final LyricContentLineSection section;
  final double progress;
  final bool isActive;
  final bool isPassed;
  final double blur;
  final double fontSize;

  const _LyricContent({
    required this.section,
    required this.progress,
    required this.isActive,
    required this.isPassed,
    required this.blur,
    required this.fontSize,
  });

  @override
  Widget build(BuildContext context) {
    final shadows = (isActive || blur > 0.0)
        ? LyricSection.cachedShadowsForBlur(blur)
        : null;

    return Stack(
      children: [
        _LyricText(
          content: section.content,
          fontSize: fontSize,
          alpha: isPassed ? 255 : 160,
        ),
        if (isActive || blur > 0.0)
          _ProgressHighlight(
            content: section.content,
            progress: progress,
            fontSize: fontSize,
            shadows: shadows,
          ),
      ],
    );
  }
}

class _LyricText extends StatelessWidget {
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
      style: TextStyle(
        fontSize: fontSize,
        fontWeight: fontWeight,
        color: Colors.white.withAlpha(alpha),
        shadows: shadows,
      ),
    );
  }
}

class _ProgressHighlight extends StatelessWidget {
  final String content;
  final double progress;
  final double fontSize;
  final List<Shadow>? shadows;

  const _ProgressHighlight({
    required this.content,
    required this.progress,
    required this.fontSize,
    this.shadows,
  });

  @override
  Widget build(BuildContext context) {
    return ClipRect(
      child: Align(
        alignment: Alignment.centerLeft,
        widthFactor: progress,
        child: RepaintBoundary(
          child: _LyricText(
            content: content,
            fontSize: fontSize,
            alpha: 255,
            shadows: shadows,
          ),
        ),
      ),
    );
  }
}
