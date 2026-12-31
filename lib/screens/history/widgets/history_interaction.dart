import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/color_contrast.dart';
import '../../../widgets/ax_pressure.dart';
import '../../../widgets/ax_reveal/ax_reveal.dart';
import '../../../widgets/ax_reveal/widgets/reveal_effect_context.dart';
import '../../../widgets/tile/tile.dart';
import 'history_metro.dart';

/// Minimum tap area of an action where the enclosing Rune slot permits it.
const double historyActionExtent = 48;

/// Foreground accent with the same contrast target as the charts.
Color historyAccent(BuildContext context) => HistoryMetro.of(context).accent;

/// Highest contrast foreground for an opaque tile.
Color historyOnColor(Color color) => contrastColorFor(color);

/// Route-scoped guard that lets [HistoryEntrance] animate only once on initial
/// stage mount and skip re-animating across window resizes or layout switches.
class HistoryEntranceGuard extends InheritedWidget {
  const HistoryEntranceGuard({
    super.key,
    required this.skipAnimation,
    required super.child,
  });

  final bool skipAnimation;

  static bool shouldSkip(BuildContext context) {
    return context
            .dependOnInheritedWidgetOfExactType<HistoryEntranceGuard>()
            ?.skipAnimation ??
        false;
  }

  @override
  bool updateShouldNotify(HistoryEntranceGuard oldWidget) =>
      skipAnimation != oldWidget.skipAnimation;
}

/// Rune's short stagger, applied to a pane or to content arriving after data
/// loads. Uses a lightweight GPU fade that unwraps itself once completed so
/// no permanent opacity layer remains, and never masks directional route slides.
class HistoryEntrance extends StatefulWidget {
  const HistoryEntrance({
    super.key,
    required this.child,
    this.index = 0,
    this.horizontal = false,
  });

  final Widget child;
  final int index;
  final bool horizontal;

  @override
  State<HistoryEntrance> createState() => _HistoryEntranceState();
}

class _HistoryEntranceState extends State<HistoryEntrance>
    with SingleTickerProviderStateMixin {
  static const _fadeDurationMs = 300;
  static const _staggerStepMs = 28;

  final GlobalKey _childKey = GlobalKey();
  AnimationController? _controller;
  Animation<double>? _opacity;
  bool _finished = false;
  bool _reduced = false;
  bool _started = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    _reduced = reduced;
    if (reduced) {
      _controller?.stop();
      return;
    }
    if (!_started && !_finished) {
      if (HistoryEntranceGuard.shouldSkip(context)) {
        _finished = true;
        return;
      }
      _started = true;
      final delayMs = widget.index.clamp(0, 7) * _staggerStepMs;
      final totalMs = delayMs + _fadeDurationMs;
      final controller = AnimationController(
        vsync: this,
        duration: Duration(milliseconds: totalMs),
      )..addStatusListener(_handleStatus);
      _controller = controller;
      _opacity = controller.drive(
        CurveTween(
          curve: Interval(
            delayMs / totalMs,
            1.0,
            curve: Curves.easeOutCubic,
          ),
        ),
      );
      controller.forward();
    }
  }

  void _handleStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed && !_finished && mounted) {
      setState(() => _finished = true);
    }
  }

  @override
  void dispose() {
    _controller?.removeStatusListener(_handleStatus);
    _controller?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final content = KeyedSubtree(key: _childKey, child: widget.child);
    if (_reduced || _finished || _opacity == null) {
      return content;
    }
    return FadeTransition(
      opacity: _opacity!,
      alwaysIncludeSemantics: true,
      child: content,
    );
  }
}

/// A square-cornered, focusable action. Text and artwork contribute a single
/// spoken label, including the full title when the visual one is truncated.
class HistoryAction extends StatefulWidget {
  const HistoryAction({
    super.key,
    required this.label,
    required this.onPressed,
    required this.child,
    this.selected,
    this.expanded,
    this.tooltip,
    this.header = false,
    this.includeChildSemantics = false,
    this.showHoverDecoration = false,
    this.reveal = false,
    this.pressure = true,
    this.focusNode,
    this.onFocusChange,
    this.onHover,
    this.hint,
  });

  final String label;
  final VoidCallback onPressed;
  final Widget child;
  final bool? selected;
  final bool? expanded;
  final String? tooltip;
  final bool header;
  final bool includeChildSemantics;
  final bool showHoverDecoration;
  final bool reveal;
  final bool pressure;
  final FocusNode? focusNode;
  final ValueChanged<bool>? onFocusChange;
  final ValueChanged<bool>? onHover;
  final String? hint;

  @override
  State<HistoryAction> createState() => _HistoryActionState();
}

class _HistoryActionState extends State<HistoryAction> {
  bool _hovered = false;
  bool _focused = false;
  bool _showFocus = false;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    final focus =
        _showFocus || (_focused && MediaQuery.accessibleNavigationOf(context));
    final hover = _hovered && widget.showHoverDecoration;
    final subtleHover =
        _hovered && !widget.reveal && !widget.showHoverDecoration;
    Widget content = ConstrainedBox(
      constraints: const BoxConstraints(
        minWidth: historyActionExtent,
        minHeight: historyActionExtent,
      ),
      child: widget.child,
    );
    Widget child;
    if (widget.reveal) {
      child = TileFrame(
        focused: focus,
        hovered: _hovered,
        expand: false,
        child: content,
      );
    } else {
      if (hover) {
        content = DecoratedBox(
          position: DecorationPosition.background,
          decoration: BoxDecoration(
            color: theme.resources.subtleFillColorSecondary,
            borderRadius: BorderRadius.circular(Tile.defaultRadius),
          ),
          child: content,
        );
      }
      content = AnimatedOpacity(
        duration: reduced ? Duration.zero : theme.fastAnimationDuration,
        opacity: subtleHover && !reduced ? 0.78 : 1.0,
        child: content,
      );
      child = FocusBorder(
        focused: focus,
        renderOutside: true,
        style: FocusThemeData(
          borderRadius: BorderRadius.circular(Tile.defaultRadius),
        ),
        child: content,
      );
    }
    if (widget.reveal && RevealEffectContext.maybeOf(context) != null) {
      child = AxReveal0(child: child);
    }
    // Fluent inserts a MouseRegion into Tooltip when a mouse connects.
    // Keep the focus node and pending tap outside that changing subtree.
    if (widget.tooltip case final text?) {
      child = Tooltip(message: text, child: child);
    }
    final action = FocusableActionDetector(
      focusNode: widget.focusNode,
      includeFocusSemantics: false,
      mouseCursor: SystemMouseCursors.click,
      onShowFocusHighlight: (v) => setState(() => _showFocus = v),
      onShowHoverHighlight: (v) {
        setState(() => _hovered = v);
        widget.onHover?.call(v);
      },
      onFocusChange: (v) {
        setState(() => _focused = v);
        widget.onFocusChange?.call(v);
      },
      actions: <Type, Action<Intent>>{
        ActivateIntent: CallbackAction<ActivateIntent>(
          onInvoke: (_) {
            widget.onPressed();
            return null;
          },
        ),
      },
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        excludeFromSemantics: true,
        onTap: widget.onPressed,
        child: reduced || !widget.pressure
            ? child
            : AxPressure(tiltFactor: 6, zoomFactor: 8, child: child),
      ),
    );
    return Semantics(
      container: true,
      button: true,
      header: widget.header,
      selected: widget.selected,
      expanded: widget.expanded,
      label: widget.label,
      hint: widget.hint,
      focusable: true,
      focused: _focused,
      onTap: widget.onPressed,
      excludeSemantics: !widget.includeChildSemantics,
      child: action,
    );
  }
}

/// A tabular display figure with a spoken unit and optional comparison.
class HistoryFigure extends StatelessWidget {
  const HistoryFigure({
    super.key,
    required this.value,
    required this.label,
    this.spokenValue,
    this.detail,
    this.denominator,
    this.size = 42,
  });

  final String value;
  final String label;

  /// Full wording of an abbreviated value for screen readers.
  final String? spokenValue;

  final String? detail;
  final String? denominator;
  final double size;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final large = size >= 50;
    final reading = spokenValue ?? value;
    return Semantics(
      label: [
        label,
        denominator == null ? reading : '$reading / $denominator',
        ?detail,
      ].join(', '),
      excludeSemantics: true,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          FittedBox(
            fit: BoxFit.scaleDown,
            alignment: AlignmentDirectional.centerStart,
            child: Text.rich(
              TextSpan(
                text: value,
                children: [
                  if (denominator != null)
                    TextSpan(
                      text: '/$denominator',
                      style: m.type(
                        20,
                        weight: FontWeight.w300,
                        color: m.muted,
                        height: 1,
                        tabular: true,
                      ),
                    ),
                ],
              ),
              maxLines: 1,
              style: m.type(
                size,
                weight: large ? FontWeight.w200 : FontWeight.w300,
                height: 1,
                tracking: large ? -.03 : -.02,
                tabular: true,
              ),
            ),
          ),
          if (label.isNotEmpty) ...[
            const SizedBox(height: 5),
            Text(
              label,
              style: m.type(12, color: m.muted, height: 1.2),
            ),
          ],
          if (detail != null && detail!.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 5),
              child: Text(
                detail!,
                style: m.type(
                  large ? 15 : 12,
                  weight: FontWeight.w600,
                  tabular: true,
                  color: detail!.startsWith('−') || detail!.startsWith('-')
                      ? m.down
                      : detail!.startsWith('±')
                      ? m.secondary
                      : m.accent,
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// A 44×44 chevron stepper button used for paging, month/year, and hour
/// navigation across History views.
class HistoryChevronStepper extends StatelessWidget {
  const HistoryChevronStepper({
    super.key,
    required this.next,
    required this.label,
    required this.onPressed,
    this.tooltip,
    this.size = 44,
    this.iconSize = 22,
  });

  final bool next;
  final String label;
  final String? tooltip;
  final VoidCallback onPressed;
  final double size;
  final double iconSize;

  @override
  Widget build(BuildContext context) {
    return HistoryAction(
      label: label,
      tooltip: tooltip ?? label,
      onPressed: onPressed,
      child: SizedBox.square(
        dimension: size,
        child: Icon(
          next ? Symbols.chevron_right : Symbols.chevron_left,
          size: iconSize,
        ),
      ),
    );
  }
}

/// A circular bordered icon button supporting hover/active styling, optional
/// disabled semantics, and a caller-supplied icon and layout slot.
class HistoryCircleButton extends StatefulWidget {
  const HistoryCircleButton({
    super.key,
    required this.label,
    required this.onPressed,
    required this.iconBuilder,
    this.tooltip,
    this.diameter = 36,
    this.active = false,
    this.foreground,
    this.borderColor,
    this.borderWidth,
    this.fillColor,
    this.hoverFillColor,
    this.focusNode,
    this.expanded,
    this.layoutBuilder,
  });

  final String label;
  final String? tooltip;
  final VoidCallback? onPressed;
  final Widget Function(BuildContext context, bool active, Color color)
  iconBuilder;
  final double diameter;
  final bool active;
  final Color? foreground;
  final Color Function(HistoryMetro m, bool active, bool disabled, Color color)?
  borderColor;
  final double? borderWidth;
  final Color? fillColor;
  final Color Function(HistoryMetro m, Color color)? hoverFillColor;
  final FocusNode? focusNode;
  final bool? expanded;
  final Widget Function(
    BuildContext context,
    Widget circle,
    bool active,
    Color color,
  )?
  layoutBuilder;

  @override
  State<HistoryCircleButton> createState() => _HistoryCircleButtonState();
}

class _HistoryCircleButtonState extends State<HistoryCircleButton> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final disabled = widget.onPressed == null;
    final active =
        !disabled && (_hover || widget.active || widget.expanded == true);
    final color = disabled
        ? m.faint
        : widget.foreground ?? (active ? m.accent : m.ink);
    final effectiveFill = active
        ? (widget.hoverFillColor?.call(m, color) ??
              m.accent.withValues(alpha: .16))
        : widget.fillColor;
    final resolvedFill = effectiveFill == null
        ? null
        : (m.highContrast
              ? Color.alphaBlend(effectiveFill, m.plate.withValues(alpha: 1))
              : effectiveFill);
    final circle = Container(
      width: widget.diameter,
      height: widget.diameter,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: resolvedFill,
        border: Border.all(
          color:
              widget.borderColor?.call(m, active, disabled, color) ??
              (active
                  ? m.accent
                  : disabled
                  ? m.faint
                  : m.secondary),
          width: widget.borderWidth ?? (m.highContrast ? 2 : 1.5),
        ),
      ),
      child: widget.iconBuilder(context, active, color),
    );
    final child =
        widget.layoutBuilder?.call(context, circle, active, color) ??
        Center(widthFactor: 1, heightFactor: 1, child: circle);
    if (disabled) {
      return Semantics(
        button: true,
        enabled: false,
        label: widget.label,
        excludeSemantics: true,
        child: child,
      );
    }
    return HistoryAction(
      label: widget.label,
      tooltip: widget.tooltip ?? widget.label,
      expanded: widget.expanded,
      focusNode: widget.focusNode,
      showHoverDecoration: false,
      onHover: (hover) => setState(() => _hover = hover),
      onPressed: widget.onPressed!,
      child: child,
    );
  }
}
