import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/logger.dart';
import './flip_animation_manager.dart';
import './utils/text_style_sheet.dart';

class FlipText extends StatefulWidget {
  final String flipKey;
  final String text;
  final double scale;
  final double? alpha;
  final double? fontWeight;
  final bool hidden;
  final Color? color;
  final Color glowColor;
  final double glowRadius;

  /// Limits the lines before the flight transform is applied.
  final int? maxLines;

  const FlipText({
    super.key,
    required this.flipKey,
    required this.text,
    this.hidden = false,
    this.scale = 1,
    this.alpha,
    this.fontWeight,
    this.color,
    this.glowColor = Colors.transparent,
    this.glowRadius = 0,
    this.maxLines,
  });

  @override
  FlipTextState createState() => FlipTextState();
}

class FlipTextState extends State<FlipText> {
  final GlobalKey _globalKey = GlobalKey();
  FlipAnimationManagerState? _flipAnimation;
  bool _hasRegistered = false;
  bool _visible = true;

  void registerKey() {
    if (_flipAnimation == null) {
      logger.w("Flip context not found for ${widget.flipKey}");
      return;
    }
    _flipAnimation!.registerKey(widget.flipKey, _globalKey);
  }

  void setVisibility(bool visible) {
    if (!mounted) return;
    setState(() {
      _visible = visible;
    });
  }

  Color? _resolveColor(FluentThemeData theme) {
    final baseColor = widget.color ?? theme.typography.body?.color;
    if (baseColor == null) return null;
    if (widget.alpha == null) return baseColor;
    return baseColor.withAlpha(widget.alpha!.round().clamp(0, 255));
  }

  List<Shadow>? _resolveShadows() {
    if (widget.glowRadius <= 0) return null;
    return [
      Shadow(
        color: widget.glowColor,
        blurRadius: widget.glowRadius,
      ),
    ];
  }

  TextStyle _resolveTextStyle(BuildContext context, FluentThemeData theme) {
    final resolvedColor = _resolveColor(theme);
    final resolvedShadows = _resolveShadows();
    return DefaultTextStyle.of(context).style.copyWith(
      fontSize: 17,
      fontVariations: <FontVariation>[
        FontVariation('wght', widget.fontWeight ?? 400),
      ],
      color: resolvedColor,
      shadows: resolvedShadows ?? const <Shadow>[],
    );
  }

  void updateStyle() {
    final theme = FluentTheme.of(context);
    final resolvedColor = _resolveColor(theme);
    final resolvedShadows = _resolveShadows();
    final textStyle = _resolveTextStyle(context, theme);

    _flipAnimation?.registerStyle(
      widget.flipKey,
      FlipTextStyles(
        text: widget.text,
        scale: widget.scale,
        fontWeight: widget.fontWeight ?? 400,
        color: resolvedColor,
        shadows: resolvedShadows,
        textStyle: textStyle,
      ),
      _globalKey,
    );
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final nextManager = FlipAnimationManager.of(context);
    if (!_hasRegistered || !identical(nextManager, _flipAnimation)) {
      if (_hasRegistered) {
        _flipAnimation?.unregisterKey(widget.flipKey, _globalKey);
      }
      _flipAnimation = nextManager;
      _hasRegistered = true;
      registerKey();
    }

    updateStyle();
  }

  @override
  void didUpdateWidget(covariant FlipText oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (oldWidget.flipKey != widget.flipKey) {
      _flipAnimation?.unregisterKey(oldWidget.flipKey, _globalKey);
      registerKey();
      _visible = true;
    }

    updateStyle();
  }

  @override
  void dispose() {
    _flipAnimation?.unregisterKey(widget.flipKey, _globalKey);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final isHiddenByManager =
        _flipAnimation?.isKeyHidden(widget.flipKey) ?? false;
    final textStyle = _resolveTextStyle(context, theme);

    return Visibility(
      maintainSize: true,
      maintainAnimation: true,
      maintainState: true,
      visible: _visible && !widget.hidden && !isHiddenByManager,
      child: AnimatedDefaultTextStyle(
        duration: theme.fastAnimationDuration,
        curve: Curves.easeOutCubic,
        style: textStyle,
        child: Transform.scale(
          key: _globalKey,
          scale: widget.scale,
          alignment: Alignment.topLeft,
          child: Text(widget.text, maxLines: widget.maxLines),
        ),
      ),
    );
  }
}
