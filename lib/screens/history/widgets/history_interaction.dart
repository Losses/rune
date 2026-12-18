import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';

import '../../../widgets/ax_pressure.dart';
import 'history_metro.dart';

/// Minimum tap area of an action where the enclosing Rune slot permits it.
const double historyActionExtent = 48;

/// Foreground accent with the same contrast target as the charts.
Color historyAccent(BuildContext context) => HistoryMetro.of(context).accent;

/// Highest contrast foreground for an opaque tile.
Color historyOnColor(Color color) =>
    color.computeLuminance() > .179 ? Colors.black : Colors.white;

/// Rune's short stagger, applied to a pane or to content arriving after data
/// loads. Layout, semantics and the expensive subtree stay still while painting.
class HistoryEntrance extends StatelessWidget {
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
  Widget build(BuildContext context) {
    if (MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      return child;
    }
    final delay = index.clamp(0, 9) * 60;
    final duration = delay + 600;
    final rtl = Directionality.of(context) == TextDirection.rtl;
    return TweenAnimationBuilder<double>(
      duration: Duration(milliseconds: duration),
      tween: Tween(begin: 0, end: 1),
      curve: Interval(delay / duration, 1, curve: HistoryMetro.ease),
      child: child,
      builder: (context, t, child) {
        return Transform.translate(
          offset:
              (horizontal ? Offset(rtl ? -40 : 40, 0) : const Offset(0, 24)) *
              (1 - t),
          child: IgnorePointer(
            ignoring: t == 0,
            child: Opacity(
              opacity: t,
              alwaysIncludeSemantics: true,
              child: child,
            ),
          ),
        );
      },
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
    this.showHoverDecoration = true,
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
    Widget child = DecoratedBox(
      position: DecorationPosition.foreground,
      decoration: BoxDecoration(
        color: hover ? theme.resources.subtleFillColorSecondary : null,
        border: focus
            ? Border.all(color: theme.resources.textFillColorPrimary, width: 2)
            : hover
            ? Border.all(color: theme.accentColor, width: 1)
            : null,
      ),
      child: ConstrainedBox(
        constraints: const BoxConstraints(
          minWidth: historyActionExtent,
          minHeight: historyActionExtent,
        ),
        child: widget.child,
      ),
    );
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
      shortcuts: const {
        SingleActivator(LogicalKeyboardKey.enter, includeRepeats: false):
            ActivateIntent(),
        SingleActivator(LogicalKeyboardKey.numpadEnter, includeRepeats: false):
            ActivateIntent(),
        SingleActivator(LogicalKeyboardKey.space, includeRepeats: false):
            ActivateIntent(),
        SingleActivator(LogicalKeyboardKey.select, includeRepeats: false):
            ActivateIntent(),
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
              label.toLowerCase(),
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
