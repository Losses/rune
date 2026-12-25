import 'dart:ui';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:fluent_ui/fluent_ui.dart';
import 'package:clipboard/clipboard.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../utils/l10n.dart';
import '../../../utils/api/seek_absolute.dart';
import '../../../providers/request_capabilities.dart';
import '../../../providers/responsive_providers.dart';
import '../../../providers/status.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/context_menu_wrapper.dart';
import '../../../bindings/bindings.dart';
import '../../../widgets/capability_gate.dart';

import 'lyric_section.dart';
import 'simple_lyric_section.dart';
import '../../../widgets/playback_controller/static_menu_flyout.dart';

class LyricLine extends StatefulWidget {
  final List<LyricContentLineSection> sections;
  final int currentTimeMilliseconds;
  final ValueListenable<double> interpolatedTime;
  final bool isActive;
  final bool isPassed;
  final bool isStatic;

  /// Optional seek capability hoisted from [LyricsDisplay] to avoid querying
  /// providers on every line build.
  final RequestCapability? seekCapability;

  /// Optional precomputed section font size hoisted from [LyricsDisplay].
  final double? sectionFontSize;

  /// Optional precomputed target blur hoisted from [LyricsDisplay] so
  /// unrelated lines do not re-evaluate animations when another line crosses
  /// a blur bucket.
  final double? targetBlur;

  const LyricLine({
    super.key,
    required this.sections,
    required this.currentTimeMilliseconds,
    required this.interpolatedTime,
    required this.isActive,
    required this.isPassed,
    required this.isStatic,
    this.seekCapability,
    this.sectionFontSize,
    this.targetBlur,
  });

  /// Computes the quantized target blur for a lyric line.
  static double calculateTargetBlur({
    required bool isActive,
    required bool isPassed,
    required int startTime,
    required int endTime,
    required int currentTimeMilliseconds,
  }) {
    if (isActive) return 0.0;

    final timeDiff = isPassed
        ? currentTimeMilliseconds - endTime
        : startTime - currentTimeMilliseconds;

    const maxTimeDiff = 5000.0;
    if (timeDiff <= 0) return 0.0;
    if (timeDiff >= maxTimeDiff) return 3.0;
    final blur = (timeDiff / maxTimeDiff) * 3.0;

    // Quantized so a slowly growing blur does not restart the animation on
    // every position update.
    return (blur * 4).round() / 4;
  }

  @override
  State<LyricLine> createState() => _LyricLineState();
}

class _LyricLineState extends State<LyricLine> with TickerProviderStateMixin {
  static final Map<double, ImageFilter> _blurFilterCache = {};
  static const int _maxBlurFilterCacheEntries = 32;
  static const AlwaysStoppedAnimation<double> _zeroGlowAnimation =
      AlwaysStoppedAnimation<double>(0.0);
  static const AlwaysStoppedAnimation<double> _activeGlowAnimation =
      AlwaysStoppedAnimation<double>(5.0);

  static ImageFilter _cachedBlurFilter(double blur) {
    if (blur * 4.0 != (blur * 4.0).roundToDouble()) {
      return ImageFilter.blur(sigmaX: blur, sigmaY: blur);
    }
    final cached = _blurFilterCache.remove(blur);
    if (cached != null) {
      _blurFilterCache[blur] = cached;
      return cached;
    }
    if (_blurFilterCache.length >= _maxBlurFilterCacheEntries) {
      _blurFilterCache.remove(_blurFilterCache.keys.first);
    }
    final filter = ImageFilter.blur(sigmaX: blur, sigmaY: blur);
    _blurFilterCache[blur] = filter;
    return filter;
  }

  AnimationController? _animationController;
  CurvedAnimation? _curvedAnimation;
  Animation<double>? _blurAnimation;
  Animation<double>? _opacityAnimation;
  double _targetBlur = 0.0;
  double _targetOpacity = 1.0;

  AnimationController? _glowAnimationController;
  Animation<double>? _glowAnimation;
  double _targetGlow = 0.0;

  bool _isHovered = false;
  bool _contextMenuIsOpen = false;

  double get _currentBlur => _blurAnimation?.value ?? _targetBlur;
  double get _currentOpacity => _opacityAnimation?.value ?? _targetOpacity;
  double get _currentGlow => _glowAnimation?.value ?? _targetGlow;

  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();
  // Keeps the section state when the blur/opacity wrappers come and go.
  final _contentKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    _targetBlur = _currentTargetBlur();
    _targetOpacity = _currentTargetOpacity();
    if (!widget.isStatic && widget.isActive) {
      _updateGlowAnimation(5.0);
    }

    _contextController.controller.addListener(_handleContextControllerUpdate);
  }

  AnimationController _ensureAnimationController() {
    final existing = _animationController;
    if (existing != null) return existing;
    final controller = AnimationController(
      duration: const Duration(milliseconds: 500),
      vsync: this,
    );
    controller.addStatusListener(_handleAnimationStatus);
    _animationController = controller;
    _curvedAnimation = CurvedAnimation(
      parent: controller,
      curve: Curves.easeInOut,
    );
    return controller;
  }

  void _handleAnimationStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed &&
        (_blurAnimation != null ||
            (_opacityAnimation != null && _targetOpacity == 1.0))) {
      if (!mounted) return;
      setState(() {
        _blurAnimation = null;
        if (_targetOpacity == 1.0) {
          _opacityAnimation = null;
        }
      });
    }
  }

  AnimationController _ensureGlowAnimationController() {
    final existing = _glowAnimationController;
    if (existing != null) return existing;
    final controller = AnimationController(
      duration: const Duration(milliseconds: 500),
      vsync: this,
    );
    controller.addStatusListener(_handleGlowAnimationStatus);
    _glowAnimationController = controller;
    return controller;
  }

  void _handleGlowAnimationStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed && _glowAnimation != null) {
      if (!mounted) return;
      setState(() {
        _glowAnimation = null;
      });
    }
  }

  void _updateGlowAnimation(double targetGlow) {
    if (targetGlow == _targetGlow) return;
    final startGlow = _currentGlow;
    if (targetGlow == startGlow) {
      _targetGlow = targetGlow;
      _glowAnimation = null;
      return;
    }

    _targetGlow = targetGlow;
    final controller = _ensureGlowAnimationController();
    _glowAnimation = Tween<double>(
      begin: startGlow,
      end: _targetGlow,
    ).animate(controller);
    controller.forward(from: 0.0);
  }

  @override
  void didUpdateWidget(LyricLine oldWidget) {
    super.didUpdateWidget(oldWidget);
    final blurInputChanged =
        widget.targetBlur != null || oldWidget.targetBlur != null
        ? oldWidget.targetBlur != widget.targetBlur
        : oldWidget.currentTimeMilliseconds != widget.currentTimeMilliseconds;
    if (blurInputChanged ||
        oldWidget.isActive != widget.isActive ||
        oldWidget.isPassed != widget.isPassed) {
      _updateAnimations();
    }
    if (oldWidget.isActive != widget.isActive ||
        (oldWidget.isStatic && !widget.isStatic && widget.isActive)) {
      _updateGlowAnimation(widget.isActive ? 5.0 : 0.0);
    }
  }

  void _handleContextControllerUpdate() {
    _contextMenuIsOpen = _contextController.isOpen;
    if (_updateAnimations() && mounted) {
      setState(() {});
    }
  }

  double _currentTargetBlur() =>
      _isHovered || _contextMenuIsOpen ? 0 : _calculateTargetBlur();

  double _currentTargetOpacity() =>
      _isHovered || _contextMenuIsOpen ? 0.9 : 1.0;

  bool _updateAnimations() {
    final targetBlur = _currentTargetBlur();
    final targetOpacity = _currentTargetOpacity();

    // Restarting the animation on every position update would keep it stuck
    // at its eased start.
    if (targetBlur == _targetBlur && targetOpacity == _targetOpacity) {
      return false;
    }

    final startBlur = _currentBlur;
    final startOpacity = _currentOpacity;
    _targetBlur = targetBlur;
    _targetOpacity = targetOpacity;

    final controller = _ensureAnimationController();
    final curved = _curvedAnimation!;

    _blurAnimation = Tween<double>(
      begin: startBlur,
      end: _targetBlur,
    ).animate(curved);

    _opacityAnimation = Tween<double>(
      begin: startOpacity,
      end: _targetOpacity,
    ).animate(curved);

    controller.forward(from: 0.0);
    return true;
  }

  int get _startTime =>
      widget.sections.isEmpty ? 0 : widget.sections.first.startTime;

  int get _endTime =>
      widget.sections.isEmpty ? _startTime : widget.sections.last.endTime;

  double _calculateTargetBlur() {
    final precomputed = widget.targetBlur;
    if (precomputed != null) return precomputed;
    return LyricLine.calculateTargetBlur(
      isActive: widget.isActive,
      isPassed: widget.isPassed,
      startTime: _startTime,
      endTime: _endTime,
      currentTimeMilliseconds: widget.currentTimeMilliseconds,
    );
  }

  void _openLyricContextMenu(Offset localPosition) async {
    if (!context.mounted) return;
    final targetContext = _contextAttachKey.currentContext;

    if (targetContext == null) return;
    final box = targetContext.findRenderObject() as RenderBox;
    final position = box.localToGlobal(
      localPosition,
      ancestor: Navigator.of(context).context.findRenderObject(),
    );

    final s = S.of(context);

    _contextController.showFlyout(
      position: position,
      builder: (_) {
        return StaticMenuFlyout(
          items: [
            MenuFlyoutItem(
              leading: const Icon(Symbols.content_copy),
              text: Text(s.copy),
              onPressed: () {
                FlutterClipboard.copy(
                  widget.sections.map((s) => s.content).join(''),
                );
              },
            ),
          ],
        );
      },
    );
  }

  @override
  void dispose() {
    _glowAnimationController?.removeStatusListener(_handleGlowAnimationStatus);
    _glowAnimationController?.dispose();
    _animationController?.removeStatusListener(_handleAnimationStatus);
    _curvedAnimation?.dispose();
    _animationController?.dispose();
    _contextController.controller.removeListener(
      _handleContextControllerUpdate,
    );
    _contextController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final seekCapability =
        widget.seekCapability ??
        capabilityForRequest(
          context,
          (capabilities) => capabilities.seekRequest,
        );
    final double? sectionFontSize;
    if (widget.sectionFontSize != null) {
      sectionFontSize = widget.sectionFontSize;
    } else {
      final responsive = Provider.of<ResponsiveProvider?>(context);
      sectionFontSize = responsive == null
          ? null
          : (responsive.smallerOrEqualTo(DeviceType.zune, false) ? 24.0 : 32.0);
    }

    final glowAnimation =
        _glowAnimation ??
        (_targetGlow == 5.0
            ? _activeGlowAnimation
            : (_targetGlow == 0.0
                  ? _zeroGlowAnimation
                  : AlwaysStoppedAnimation<double>(_targetGlow)));

    Widget content = RepaintBoundary(
      child: Container(
        key: _contentKey,
        padding: const EdgeInsets.symmetric(vertical: 10.0, horizontal: 16.0),
        child: widget.isStatic
            ? Wrap(
                children: widget.sections.indexed.map((section) {
                  return SimpleLyricSection(
                    key: ValueKey(section.$1),
                    section: section.$2,
                    isPassed: widget.isPassed,
                    fontSize: sectionFontSize,
                  );
                }).toList(),
              )
            : Wrap(
                children: widget.sections.indexed.map((section) {
                  return LyricSection(
                    key: ValueKey(section.$1),
                    section: section.$2,
                    interpolatedTime: widget.interpolatedTime,
                    isActive: widget.isActive,
                    isPassed: widget.isPassed,
                    fontSize: sectionFontSize,
                    glowAnimation: glowAnimation,
                    wholeLine: widget.sections.length == 1,
                  );
                }).toList(),
              ),
      ),
    );

    final opacityAnimation = _opacityAnimation;
    final needsFade =
        opacityAnimation != null &&
        (_targetOpacity != 1.0 || opacityAnimation.value != 1.0);
    if (needsFade) {
      content = FadeTransition(opacity: opacityAnimation, child: content);
    }

    final blurAnimation = _blurAnimation;
    if (blurAnimation == null) {
      if (_targetBlur > 0.001) {
        content = ImageFiltered(
          imageFilter: _cachedBlurFilter(_targetBlur),
          child: content,
        );
      }
    } else {
      content = AnimatedBuilder(
        animation: blurAnimation,
        builder: (context, child) {
          final blur = blurAnimation.value;
          if (blur > 0.001) {
            return ImageFiltered(
              imageFilter: _cachedBlurFilter(blur),
              child: child,
            );
          }
          return child!;
        },
        child: content,
      );
    }

    return Tooltip(
      message: seekCapability is RequestCapabilityDisabled
          ? capabilityReasonText(context, seekCapability.reason)
          : '',
      child: MouseRegion(
        onEnter: (_) {
          if (mounted) {
            setState(() {
              _isHovered = true;
              _updateAnimations();
            });
          }
        },
        onExit: (_) {
          if (mounted) {
            setState(() {
              _isHovered = false;
              _updateAnimations();
            });
          }
        },
        child: GestureDetector(
          onTap: seekCapability is RequestCapabilityAvailable
              ? () {
                  if (widget.sections.isEmpty) return;
                  seekAbsolute(
                    _startTime / 1000,
                    context.read<PlaybackStatusProvider?>()?.playbackStatus,
                  );
                }
              : null,
          child: ContextMenuWrapper(
            onContextMenu: _openLyricContextMenu,
            onMiddleClick: (_) => {},
            contextAttachKey: _contextAttachKey,
            contextController: _contextController,
            child: content,
          ),
        ),
      ),
    );
  }
}
