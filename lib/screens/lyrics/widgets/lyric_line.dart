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

class LyricLine extends StatefulWidget {
  final List<LyricContentLineSection> sections;
  final int currentTimeMilliseconds;
  final ValueListenable<double> interpolatedTime;
  final bool isActive;
  final bool isPassed;
  final bool isStatic;

  const LyricLine({
    super.key,
    required this.sections,
    required this.currentTimeMilliseconds,
    required this.interpolatedTime,
    required this.isActive,
    required this.isPassed,
    required this.isStatic,
  });

  @override
  State<LyricLine> createState() => _LyricLineState();
}

class _LyricLineState extends State<LyricLine>
    with SingleTickerProviderStateMixin {
  static final Map<double, ImageFilter> _blurFilterCache = {};
  static const int _maxBlurFilterCacheEntries = 32;

  static ImageFilter _cachedBlurFilter(double blur) {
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
  bool _isHovered = false;
  bool _contextMenuIsOpen = false;

  double get _currentBlur => _blurAnimation?.value ?? _targetBlur;
  double get _currentOpacity => _opacityAnimation?.value ?? _targetOpacity;

  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();
  // Keeps the section state when the blur/opacity wrappers come and go.
  final _contentKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    _targetBlur = _currentTargetBlur();
    _targetOpacity = _currentTargetOpacity();

    _contextController.controller.addListener(_handleContextControllerUpdate);
  }

  AnimationController _ensureAnimationController() {
    final existing = _animationController;
    if (existing != null) return existing;
    final controller = AnimationController(
      duration: const Duration(milliseconds: 500),
      vsync: this,
    );
    _animationController = controller;
    _curvedAnimation = CurvedAnimation(
      parent: controller,
      curve: Curves.easeInOut,
    );
    return controller;
  }

  @override
  void didUpdateWidget(LyricLine oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.currentTimeMilliseconds != widget.currentTimeMilliseconds ||
        oldWidget.isActive != widget.isActive ||
        oldWidget.isPassed != widget.isPassed) {
      _updateAnimations();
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
    if (widget.isActive) return 0.0;

    final startTime = _startTime;
    final endTime = _endTime;

    final timeDiff = widget.isPassed
        ? widget.currentTimeMilliseconds - endTime
        : startTime - widget.currentTimeMilliseconds;

    const maxTimeDiff = 5000.0;
    if (timeDiff <= 0) return 0.0;
    if (timeDiff >= maxTimeDiff) return 3.0;
    final blur = (timeDiff / maxTimeDiff) * 3.0;

    // Quantized so a slowly growing blur does not restart the animation on
    // every position update.
    return (blur * 4).round() / 4;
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
        return MenuFlyout(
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
    final seekCapability = capabilityForRequest(
      context,
      (capabilities) => capabilities.seekRequest,
    );
    final responsive = widget.isStatic
        ? null
        : Provider.of<ResponsiveProvider?>(context);
    final sectionFontSize = responsive == null
        ? null
        : (responsive.smallerOrEqualTo(DeviceType.zune, false) ? 24.0 : 32.0);

    Widget content = Container(
      key: _contentKey,
      padding: const EdgeInsets.symmetric(vertical: 10.0, horizontal: 16.0),
      child: widget.isStatic
          ? Wrap(
              children: widget.sections.indexed.map((section) {
                return SimpleLyricSection(
                  key: ValueKey(section.$1),
                  section: section.$2,
                  isPassed: widget.isPassed,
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
                  wholeLine: widget.sections.length == 1,
                );
              }).toList(),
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
            child: RepaintBoundary(child: content),
          ),
        ),
      ),
    );
  }
}
